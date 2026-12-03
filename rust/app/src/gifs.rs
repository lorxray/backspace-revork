use std::{
    collections::HashMap,
    io::Cursor,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use futures_util::{StreamExt, stream};
use image::{
    AnimationDecoder, ImageFormat, ImageReader, Limits, RgbaImage,
    codecs::{gif::GifDecoder, webp::WebPDecoder},
};
use serde::{Deserialize, Serialize};
use tokio::{runtime::Handle, sync::Semaphore};
use url::{Host, Url};

use crate::{
    App, ChatKind, Update,
    api::{Api, ApiError, Channel},
};

const VIBE_PREFIX: &str = "backspace:voice-vibe:v1:";
const VIBE_TOPIC_LIMIT: usize = 1024;
const MAX_IMAGE_SIDE: u32 = 4096;
const MAX_STORED_PIXELS: usize = 3_000_000;

#[derive(Deserialize)]
pub(crate) struct Page {
    pub(crate) results: Vec<Gif>,
    pub(crate) next: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Gif {
    pub(crate) title: String,
    pub(crate) url: String,
    pub(crate) preview_url: String,
}

pub(crate) const CATEGORIES: [(&str, &str); 9] = [
    ("Зову в войс", "join us voice chat"),
    ("Отдых и учёба", "lofi studying"),
    ("Котики", "funny cats"),
    ("Аниме", "anime"),
    ("Реинкарнация безработного", "mushoku tensei"),
    ("Minecraft", "minecraft hop on"),
    ("Valorant", "valorant"),
    ("Скучно", "bored"),
    ("Радость", "happy"),
];

#[derive(Clone)]
pub(crate) enum Destination {
    Chat { kind: ChatKind, channel: String },
    Voice { space: String, channel: String },
}

#[derive(Default)]
pub(crate) struct Picker {
    pub(crate) enabled: bool,
    pub(crate) target: Option<Destination>,
    pub(crate) query: String,
    pub(crate) link: String,
    pub(crate) results: Vec<Gif>,
    pub(crate) next: String,
    pub(crate) busy: bool,
    pub(crate) saving: bool,
    pub(crate) error: Option<String>,
    pub(crate) link_tab: bool,
    pub(crate) query_due: Option<Instant>,
    pub(crate) category_previews: Option<Vec<Option<Gif>>>,
    pub(crate) loading_categories: bool,
    last_query: String,
    revision: u64,
}

impl Picker {
    pub(crate) fn clear_results(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.results.clear();
        self.next.clear();
        self.busy = false;
        self.error = None;
        self.query_due = None;
    }

    pub(crate) fn apply(&mut self, revision: u64, more: bool, result: Result<Page, ApiError>) {
        if revision != self.revision || self.target.is_none() {
            return;
        }
        self.busy = false;
        match result {
            Ok(page) => {
                self.next = page.next;
                if !more {
                    self.results.clear()
                }
                self.results.extend(page.results);
            }
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    pub(crate) fn complete_vibe(&mut self, channel: &str, error: Option<&ApiError>) {
        if !matches!(&self.target, Some(Destination::Voice { channel: id, .. }) if id == channel) {
            return;
        }
        self.saving = false;
        if let Some(error) = error {
            self.error = Some(error.to_string());
        } else {
            self.target = None;
        }
    }
}

#[derive(Deserialize, Serialize)]
struct Vibe {
    url: String,
    topic: Option<String>,
}

pub(crate) fn safe_https(value: &str) -> Option<Url> {
    let value = value.trim();
    if value.is_empty() || value.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let url = Url::parse(value).ok()?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.host().is_none()
    {
        return None;
    }
    Some(url)
}

pub(crate) fn chat_url(value: &str) -> Option<Url> {
    let url = safe_https(value)?;
    (matches!(url.host_str(), Some("static.klipy.com" | "media.tenor.com"))
        || url.path().to_ascii_lowercase().ends_with(".gif"))
    .then_some(url)
}

fn parse_vibe(value: &str) -> Option<Vibe> {
    let mut data: Vibe = serde_json::from_str(value.strip_prefix(VIBE_PREFIX)?).ok()?;
    data.url = safe_https(&data.url)?.to_string();
    Some(data)
}

pub(crate) fn vibe_url(value: &str) -> Option<Url> {
    safe_https(&parse_vibe(value)?.url)
}

fn new_vibe(topic: Option<&str>, image: Url) -> Option<String> {
    let topic = match topic.and_then(parse_vibe) {
        Some(previous) => previous.topic,
        None => topic.map(str::to_owned),
    };
    let value = VIBE_PREFIX.to_owned()
        + &serde_json::to_string(&Vibe {
            url: image.into(),
            topic,
        })
        .ok()?;
    (value.encode_utf16().count() <= VIBE_TOPIC_LIMIT).then_some(value)
}

impl App {
    pub(crate) fn open_gif_picker(&mut self, destination: Destination) {
        let enabled = self.gif_picker.enabled;
        let revision = self.gif_picker.revision.wrapping_add(1);
        let voice = matches!(destination, Destination::Voice { .. });
        let link = match &destination {
            Destination::Voice { channel, .. } => self
                .channels
                .iter()
                .find(|item| &item.id == channel)
                .and_then(|item| item.topic.as_deref().and_then(vibe_url))
                .map_or(String::new(), |url| url.to_string()),
            Destination::Chat { .. } => String::new(),
        };
        self.gif_picker = Picker {
            target: Some(destination),
            link,
            enabled,
            revision,
            link_tab: !enabled && voice,
            category_previews: self.gif_picker.category_previews.take(),
            loading_categories: self.gif_picker.loading_categories,
            ..Default::default()
        };
        if enabled && !voice {
            self.search_gifs(false)
        }
    }

    pub(crate) fn load_gif_categories(&mut self) {
        if !self.gif_picker.enabled
            || self.gif_picker.loading_categories
            || self.gif_picker.category_previews.is_some()
        {
            return;
        }
        let Some(session) = self.session.clone() else {
            return;
        };
        self.gif_picker.loading_categories = true;
        let api = self.api.clone();
        self.launch(async move {
            let previews = stream::iter(CATEGORIES.map(|(_, query)| query.to_owned()))
                .map(|query| {
                    let api = api.clone();
                    let session = session.clone();
                    async move {
                        api.gif_search(&session, &query, "", 1)
                            .await
                            .ok()
                            .and_then(|page| page.results.into_iter().next())
                    }
                })
                .buffered(3)
                .collect()
                .await;
            Update::GifCategories(previews)
        });
    }

    pub(crate) fn search_gifs(&mut self, more: bool) {
        let Some(session) = self.session.clone() else {
            return;
        };
        if !self.gif_picker.enabled || (more && self.gif_picker.busy) {
            return;
        }
        let query = if more {
            self.gif_picker.last_query.clone()
        } else {
            self.gif_picker.query.trim().chars().take(100).collect()
        };
        let position = if more {
            self.gif_picker.next.clone()
        } else {
            String::new()
        };
        self.gif_picker.last_query = query.clone();
        self.gif_picker.revision = self.gif_picker.revision.wrapping_add(1);
        let revision = self.gif_picker.revision;
        self.gif_picker.busy = true;
        self.gif_picker.error = None;
        self.gif_picker.query_due = None;
        let api = self.api.clone();
        self.launch(async move {
            Update::GifResults {
                revision,
                more,
                result: api.gif_search(&session, &query, &position, 24).await,
            }
        });
    }

    pub(crate) fn use_gif(&mut self, value: Option<&str>) {
        let Some(target) = self.gif_picker.target.clone() else {
            return;
        };
        match target {
            Destination::Chat { kind, channel } => {
                if self.chat_kind != kind
                    || self.selected_channel.as_deref() != Some(&channel)
                    || self.sending
                {
                    self.gif_picker.error =
                        Some("Выберите чат, в который хотите отправить GIF.".into());
                    return;
                }
                let Some(url) = value.and_then(chat_url) else {
                    self.gif_picker.error = Some("Укажите HTTPS-ссылку на GIF.".into());
                    return;
                };
                self.send_chat_text(url.into(), false);
                self.gif_picker.target = None;
            }
            Destination::Voice { space, channel } => {
                let Some(session) = self.session_for_space(&space).cloned() else {
                    return;
                };
                if self.selected_space.as_deref() != Some(&space)
                    || !self.can_manage_vibe(&channel)
                    || self.gif_picker.saving
                {
                    return;
                }
                let Some(current) = self
                    .channels
                    .iter()
                    .find(|item| item.id == channel && item.kind == "voice")
                else {
                    return;
                };
                let original = current.topic.as_deref();
                let mut saved_url = None;
                let topic = if let Some(value) = value {
                    let image = safe_https(value);
                    let Some((image, topic)) = image
                        .and_then(|url| new_vibe(original, url.clone()).map(|topic| (url, topic)))
                    else {
                        self.gif_picker.error = Some("Проверьте HTTPS-ссылку и её длину.".into());
                        return;
                    };
                    saved_url = Some(image.to_string());
                    Some(topic)
                } else {
                    let Some(vibe) = original.and_then(parse_vibe) else {
                        return;
                    };
                    vibe.topic
                };
                self.gif_picker.saving = true;
                self.gif_picker.error = None;
                let api = self.api.clone();
                self.launch(async move {
                    let result = api.update_topic(&session, &channel, topic.as_deref()).await;
                    Update::VoiceVibe {
                        space,
                        channel,
                        result,
                        saved_url,
                    }
                });
            }
        }
    }

    pub(crate) fn can_manage_vibe(&self, channel: &str) -> bool {
        let Some(details) = &self.space_details else {
            return false;
        };
        let permissions = self
            .channels
            .iter()
            .find(|item| item.id == channel)
            .and_then(|item| item.my_permissions.as_deref())
            .or_else(|| {
                details
                    .channels
                    .iter()
                    .find(|item| item.id == channel)
                    .and_then(|item| item.my_permissions.as_deref())
            });
        // ADMINISTRATOR and MANAGE_CHANNELS in Backspace's permission mask.
        permissions
            .and_then(|value| value.parse::<u128>().ok())
            .map_or_else(
                || {
                    self.space_session()
                        .is_some_and(|session| session.user.id == details.owner_id)
                },
                |bits| bits & 0b101 != 0,
            )
    }

    pub(crate) fn apply_channel_update(&mut self, space: &str, mut channel: Channel) {
        if self.selected_space.as_deref() != Some(space) {
            return;
        }
        if crate::federation::scoped_parts(space).is_some()
            && crate::federation::scoped_parts(&channel.id).is_none()
            && let Some(origin) = self.session_for_space(space).map(|session| &session.origin)
        {
            channel.id = crate::federation::scoped_id(origin, &channel.id);
        }
        if let Some(current) = self.channels.iter_mut().find(|item| item.id == channel.id) {
            let mut next = channel;
            if next.my_permissions.is_none() {
                next.my_permissions.clone_from(&current.my_permissions);
            }
            *current = next;
        }
    }

    pub(crate) fn gif_texture(&self, url: &Url, animate: bool) -> LoadImage {
        let Some(session) = self.chat_session() else {
            return LoadImage::Unavailable;
        };
        self.gif_assets.get(
            &self.repaint,
            self.runtime.handle(),
            &self.api,
            &session.origin,
            url,
            animate && self.preferences.animate,
        )
    }
}

pub(crate) enum LoadImage {
    Loading,
    Ready(TextureHandle),
    Unavailable,
}

struct Animation {
    frames: Vec<(ColorImage, Duration)>,
    total: Duration,
}

enum Entry {
    Loading,
    Ready {
        animation: Animation,
        texture: TextureHandle,
        index: usize,
        since: Instant,
    },
    Unavailable,
}

pub(crate) struct MediaCache {
    entries: Arc<Mutex<HashMap<Url, (Instant, Entry)>>>,
    requests: Arc<Semaphore>,
}

impl Default for MediaCache {
    fn default() -> Self {
        Self {
            entries: Arc::default(),
            requests: Arc::new(Semaphore::new(3)),
        }
    }
}

impl MediaCache {
    fn get(
        &self,
        ctx: &egui::Context,
        runtime: &Handle,
        api: &Api,
        origin: &Url,
        url: &Url,
        animate: bool,
    ) -> LoadImage {
        // The server's own connection is user-chosen. Remote pictures use
        // HTTPS without a bearer token, user info, redirects or IP literals.
        if url.origin() != origin.origin()
            && (url.scheme() != "https"
                || !matches!(url.host(), Some(Host::Domain(domain)) if domain.contains('.') && !domain.ends_with(".localhost")))
        {
            return LoadImage::Unavailable;
        }
        if !url.username().is_empty() || url.password().is_some() {
            return LoadImage::Unavailable;
        }
        let Ok(mut entries) = self.entries.lock() else {
            return LoadImage::Unavailable;
        };
        let now = Instant::now();
        if let Some((used, entry)) = entries.get_mut(url) {
            *used = now;
            return match entry {
                Entry::Loading => LoadImage::Loading,
                Entry::Unavailable => LoadImage::Unavailable,
                Entry::Ready {
                    animation,
                    texture,
                    index,
                    since,
                } => {
                    let mut next = 0;
                    if animate && animation.frames.len() > 1 {
                        let phase = now.duration_since(*since).as_secs_f64()
                            % animation.total.as_secs_f64();
                        let mut end = 0.0;
                        for (i, (_, delay)) in animation.frames.iter().enumerate() {
                            end += delay.as_secs_f64();
                            if end > phase {
                                next = i;
                                ctx.request_repaint_after(Duration::from_secs_f64(
                                    (end - phase).max(0.001),
                                ));
                                break;
                            }
                        }
                    }
                    if next != *index {
                        texture.set(animation.frames[next].0.clone(), TextureOptions::LINEAR);
                        *index = next;
                    }
                    LoadImage::Ready(texture.clone())
                }
            };
        }
        if entries.len() >= 32 {
            if let Some(key) = entries
                .iter()
                .filter(|(_, (used, entry))| {
                    !matches!(entry, Entry::Loading)
                        && now.duration_since(*used) > Duration::from_secs(1)
                })
                .min_by_key(|(_, (used, _))| *used)
                .map(|(url, _)| url.clone())
            {
                entries.remove(&key);
            } else {
                ctx.request_repaint_after(Duration::from_secs(1));
                return LoadImage::Loading;
            }
        }
        entries.insert(url.clone(), (now, Entry::Loading));
        drop(entries);
        let cache = Arc::clone(&self.entries);
        let permits = Arc::clone(&self.requests);
        let ctx = ctx.clone();
        let api = api.clone();
        let url = url.clone();
        runtime.spawn(async move {
            let Ok(_permit) = permits.acquire().await else {
                return;
            };
            let image = match api.media_bytes(url.clone()).await {
                Ok(bytes) => tokio::task::spawn_blocking(move || decode(&bytes))
                    .await
                    .ok()
                    .flatten(),
                Err(_) => None,
            };
            let entry = image.map_or(Entry::Unavailable, |animation| Entry::Ready {
                texture: ctx.load_texture(
                    "GIF",
                    animation.frames[0].0.clone(),
                    TextureOptions::LINEAR,
                ),
                animation,
                index: 0,
                since: Instant::now(),
            });
            if let Ok(mut cache) = cache.lock() {
                cache.insert(url, (Instant::now(), entry));
            }
            ctx.request_repaint();
        });
        LoadImage::Loading
    }
}

fn image_limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_SIDE);
    limits.max_image_height = Some(MAX_IMAGE_SIDE);
    limits.max_alloc = Some(80 * 1024 * 1024);
    limits
}

fn texture_image(image: RgbaImage, bound: u32) -> ColorImage {
    let small = image::DynamicImage::ImageRgba8(image)
        .thumbnail(bound, bound)
        .into_rgba8();
    ColorImage::from_rgba_unmultiplied(
        [small.width() as usize, small.height() as usize],
        small.as_raw(),
    )
}

fn decode(bytes: &[u8]) -> Option<Animation> {
    use image::ImageDecoder;
    let format = image::guess_format(bytes).ok()?;
    let frames = match format {
        ImageFormat::Gif => {
            let mut decoder = GifDecoder::new(Cursor::new(bytes)).ok()?;
            decoder.set_limits(image_limits()).ok()?;
            Some(decoder.into_frames())
        }
        ImageFormat::WebP => {
            let mut decoder = WebPDecoder::new(Cursor::new(bytes)).ok()?;
            decoder.set_limits(image_limits()).ok()?;
            decoder.has_animation().then(|| decoder.into_frames())
        }
        _ => None,
    };
    if let Some(frames) = frames {
        let mut ready = Vec::new();
        let mut stored_pixels = 0;
        let mut elapsed = Duration::ZERO;
        let mut carried = Duration::ZERO;
        for frame in frames.take(240) {
            let frame = frame.ok()?;
            let (n, d) = frame.delay().numer_denom_ms();
            let delay = Duration::from_secs_f64(
                (f64::from(n) / f64::from(d)).clamp(20.0, 2_000.0) / 1000.0,
            );
            let image = texture_image(frame.into_buffer(), 256);
            stored_pixels += image.pixels.len();
            if stored_pixels > MAX_STORED_PIXELS {
                if let Some((_, last_delay)) = ready.last_mut() {
                    *last_delay += delay;
                }
                elapsed += delay;
                carried += delay;
                if carried >= Duration::from_secs(2) {
                    break;
                }
            } else {
                elapsed += delay;
                ready.push((image, delay));
            }
        }
        return (!ready.is_empty()).then_some(Animation {
            frames: ready,
            total: elapsed,
        });
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(image_limits());
    let frame = texture_image(reader.decode().ok()?.into_rgba8(), 512);
    Some(Animation {
        frames: vec![(frame, Duration::from_secs(1))],
        total: Duration::from_secs(1),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Delay, Frame, Rgba};

    #[test]
    fn voice_vibe_keeps_the_web_clients_topic_format_and_original_text() {
        let expected = r#"backspace:voice-vibe:v1:{"url":"https://static.klipy.com/test.gif","topic":"Тема 🎵"}"#;
        let url = chat_url("https://static.klipy.com/test.gif").unwrap();
        assert_eq!(
            new_vibe(Some("Тема 🎵"), url.clone()).as_deref(),
            Some(expected)
        );
        assert_eq!(new_vibe(Some(expected), url).as_deref(), Some(expected));
        assert_eq!(
            parse_vibe(expected).unwrap().topic.as_deref(),
            Some("Тема 🎵")
        );
        assert!(chat_url("https://example.org/a.gif extra").is_none());
    }

    #[test]
    fn animated_gif_retains_frames_and_delays() {
        let mut bytes = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
            for (color, delay) in [([255, 0, 0, 255], 60), ([0, 255, 0, 255], 90)] {
                encoder
                    .encode_frame(Frame::from_parts(
                        RgbaImage::from_pixel(3, 2, Rgba(color)),
                        0,
                        0,
                        Delay::from_numer_denom_ms(delay, 1),
                    ))
                    .unwrap();
            }
        }
        let animation = decode(&bytes).unwrap();
        assert_eq!(animation.frames.len(), 2);
        assert_ne!(animation.frames[0].0.pixels, animation.frames[1].0.pixels);
        assert_eq!(animation.total, Duration::from_millis(150));
    }
}
