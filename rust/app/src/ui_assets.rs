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
        let url = origin.join(reference).ok()?;
        if origin.origin() != url.origin()
            || !url.path().starts_with("/api/uploads/")
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return None;
        }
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
    let [from, to] = colors;
    let id = egui::Id::new(("avatar-gradient", from, to));
    if let Some(texture) = context.data(|data| data.get_temp::<TextureHandle>(id)) {
        return texture;
    }
    let middle = Color32::from_rgb(
        from.r().midpoint(to.r()),
        from.g().midpoint(to.g()),
        from.b().midpoint(to.b()),
    );
    let image = ColorImage::new([2, 2], vec![from, middle, middle, to]);
    let texture = context.load_texture("avatar gradient", image, TextureOptions::LINEAR);
    context.data_mut(|data| data.insert_temp(id, texture.clone()));
    texture
}
