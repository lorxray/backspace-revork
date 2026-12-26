use std::{
    collections::HashMap,
    io::Cursor,
    sync::{Arc, Mutex},
};

use eframe::egui::{self, Color32, ColorImage, TextureHandle, TextureOptions};
use image::{ImageReader, Limits};
use tokio::{runtime::Handle, sync::Semaphore};
use url::Url;

use crate::api::Api;

enum ImageEntry {
    Loading,
    Ready(TextureHandle),
    Unavailable,
}

pub(crate) struct ProfileImages {
    entries: Arc<Mutex<HashMap<Url, ImageEntry>>>,
    requests: Arc<Semaphore>,
}

impl Default for ProfileImages {
    fn default() -> Self {
        Self {
            entries: Arc::default(),
            requests: Arc::new(Semaphore::new(4)),
        }
    }
}

impl ProfileImages {
    pub(crate) fn get(
        &self,
        context: &egui::Context,
        runtime: &Handle,
        api: &Api,
        origin: &Url,
        reference: &str,
    ) -> Option<TextureHandle> {
        let url = upload_url(origin, reference)?;
        {
            let mut entries = self.entries.lock().ok()?;
            if let Some(entry) = entries.get(&url) {
                return match entry {
                    ImageEntry::Ready(texture) => Some(texture.clone()),
                    _ => None,
                };
            }
            if entries.len() >= 512 {
                return None;
            }
            entries.insert(url.clone(), ImageEntry::Loading);
        }

        let api = api.clone();
        let context = context.clone();
        let entries = Arc::clone(&self.entries);
        let requests = Arc::clone(&self.requests);
        runtime.spawn(async move {
            let Ok(_permit) = requests.acquire().await else {
                return;
            };
            let image = match api.profile_image(url.clone()).await {
                Ok(bytes) => tokio::task::spawn_blocking(move || decode(&bytes))
                    .await
                    .ok()
                    .flatten(),
                Err(_) => None,
            };
            let entry = if let Some(image) = image {
                ImageEntry::Ready(context.load_texture(
                    "profile image",
                    image,
                    TextureOptions::LINEAR,
                ))
            } else {
                ImageEntry::Unavailable
            };
            if let Ok(mut entries) = entries.lock() {
                entries.insert(url, entry);
            }
            context.request_repaint();
        });
        None
    }
}

pub(crate) fn upload_url(origin: &Url, reference: &str) -> Option<Url> {
    const UPLOADS: &str = "/api/uploads/";
    let reference = reference.trim();
    let url = if !reference.is_empty()
        && !matches!(reference, "." | "..")
        && !reference.contains(['/', '\\', ':', '?', '#'])
    {
        let mut url = origin.join(UPLOADS).ok()?;
        url.path_segments_mut().ok()?.pop_if_empty().push(reference);
        url
    } else {
        origin.join(reference).ok()?
    };
    if origin.origin() != url.origin()
        || url.path().strip_prefix(UPLOADS).is_none_or(str::is_empty)
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    Some(url)
}

fn decode(bytes: &[u8]) -> Option<ColorImage> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().ok()?.thumbnail(128, 128).into_rgba8();
    Some(ColorImage::from_rgba_unmultiplied(
        [image.width() as usize, image.height() as usize],
        image.as_raw(),
    ))
}

pub(crate) fn home_mark(context: &egui::Context) -> TextureHandle {
    let id = egui::Id::new("backspace-home-mark");
    if let Some(texture) = context.data(|data| data.get_temp::<TextureHandle>(id)) {
        return texture;
    }
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/logo-mark.png"))
        .expect("the bundled Backspace mark is PNG");
    let image =
        ColorImage::from_rgba_unmultiplied([icon.width as usize, icon.height as usize], &icon.rgba);
    let texture = context.load_texture("Backspace mark", image, TextureOptions::LINEAR);
    context.data_mut(|data| data.insert_temp(id, texture.clone()));
    texture
}

pub(crate) fn gradient(context: &egui::Context, colors: [Color32; 2]) -> TextureHandle {
    diagonal_gradient(context, colors, 1.0)
}

// For a 135° CSS gradient the color depends on x + y in screen units.
// Quantize the ratio so dragging a window edge cannot create unbounded textures.
pub(crate) fn diagonal_gradient(
    context: &egui::Context,
    colors: [Color32; 2],
    aspect: f32,
) -> TextureHandle {
    let horizontal = (64.0 * aspect / (1.0 + aspect)).round() as u8;
    let id = egui::Id::new(("avatar-gradient", colors, horizontal));
    if let Some(texture) = context.data(|data| data.get_temp::<TextureHandle>(id)) {
        return texture;
    }
    let image = gradient_pixels(colors, f32::from(horizontal) / 64.0);
    let texture = context.load_texture("avatar gradient", image, TextureOptions::LINEAR);
    context.data_mut(|data| data.insert_temp(id, texture.clone()));
    texture
}

fn gradient_pixels([from, to]: [Color32; 2], horizontal: f32) -> ColorImage {
    const SIZE: usize = 32;
    let pixels = (0..SIZE * SIZE)
        .map(|i| {
            let x = (i % SIZE) as f32;
            let y = (i / SIZE) as f32;
            let t = egui::lerp(y..=x, horizontal) / (SIZE - 1) as f32;
            from.lerp_to_gamma(to, t)
        })
        .collect();
    ColorImage::new([SIZE, SIZE], pixels)
}

#[cfg(test)]
mod tests {
    use super::upload_url;
    use url::Url;

    #[test]
    fn banner_gradient_preserves_opacity_and_uses_physical_aspect() {
        let from = super::Color32::from_rgba_premultiplied(120, 0, 0, 153);
        let to = super::Color32::from_rgba_premultiplied(0, 120, 0, 153);
        let image = super::gradient_pixels([from, to], 0.875);
        assert!(image.pixels.iter().all(|p| p.a() == 153));
        assert_eq!(image[(0, 0)], from);
        assert_eq!(image[(31, 31)], to);
        assert_eq!(image[(0, 31)].g(), 15);
        assert_eq!(image[(31, 0)].g(), 105);
    }

    #[test]
    fn profile_uploads_resolve_bare_names_and_existing_urls() {
        let origin = Url::parse("https://backspace.example").unwrap();
        for reference in [
            "avatar.webp",
            "/api/uploads/avatar.webp",
            "api/uploads/avatar.webp",
            "https://backspace.example/api/uploads/avatar.webp",
        ] {
            assert_eq!(
                upload_url(&origin, reference).unwrap().as_str(),
                "https://backspace.example/api/uploads/avatar.webp"
            );
        }
        for reference in [
            "",
            "..",
            "/api/uploads/",
            "/api/users/@me",
            "//other.example/api/uploads/avatar.webp",
        ] {
            assert!(upload_url(&origin, reference).is_none(), "{reference}");
        }
    }
}
