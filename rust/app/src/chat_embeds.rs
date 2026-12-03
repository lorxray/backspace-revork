use eframe::egui::{self, Frame, Margin, RichText, Ui};
use serde::Deserialize;
use url::Url;

use crate::{
    App,
    ui::{ELEVATED, SECONDARY},
};

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Embed {
    url: String,
    embed_type: String,
    title: Option<String>,
    description: Option<String>,
    image: Option<String>,
}

pub(crate) fn safe_url(address: &str) -> Option<Url> {
    let url = Url::parse(address).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

impl Embed {
    pub(crate) fn replaces_plain_url(&self, content: &str) -> bool {
        self.embed_type == "image" && self.url == content.trim() && safe_url(&self.url).is_some()
    }

    pub(crate) fn show(&self, ui: &mut Ui, app: &App) {
        let Some(target) = safe_url(&self.url) else {
            return;
        };
        let image = self.image.as_deref().and_then(safe_url);
        if self.embed_type == "image" {
            crate::ui_gifs::chat_picture_link(ui, app, image.as_ref().unwrap_or(&target), &target);
            return;
        }
        Frame::NONE
            .fill(ELEVATED)
            .corner_radius(6)
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                ui.set_max_width(360.0);
                let host = target.host_str().unwrap_or_default();
                ui.label(RichText::new(host).color(SECONDARY).size(12.0));
                let title = self
                    .title
                    .as_deref()
                    .filter(|title| !title.is_empty())
                    .unwrap_or(host);
                ui.add(egui::Hyperlink::from_label_and_url(title, target.as_str()));
                if let Some(description) = &self.description {
                    ui.label(RichText::new(description).size(13.0));
                }
                if let Some(image) = &image {
                    crate::ui_gifs::chat_picture_link(ui, app, image, &target);
                }
            });
    }
}

#[test]
fn embeds_only_open_http_urls_without_credentials() {
    assert!(safe_url("https://example.test/a").is_some());
    for rejected in [
        "/local/path",
        "backspace://join/server",
        "file:///tmp/document",
        "https://user:password@example.test/",
    ] {
        assert!(safe_url(rejected).is_none());
    }
}

#[test]
fn live_previews_survive_history_and_duplicate_message_delivery() {
    let mut app = App::new(&egui::Context::default()).unwrap();
    app.selected_channel = Some("text-1".into());
    let message: crate::api::ChatMessage = serde_json::from_value(serde_json::json!({
        "id": "message-1", "channelId": "text-1", "content": "https://example.test/",
        "userId": "author", "createdAt": 100,
    }))
    .unwrap();
    let embed: Embed = serde_json::from_value(serde_json::json!({
        "url": "https://example.test/", "embedType": "generic", "title": "Пример",
    }))
    .unwrap();
    app.apply_chat_embeds(
        crate::ChatKind::Direct,
        "text-1",
        message.id.clone(),
        vec![embed.clone()],
    );
    app.apply_chat_embeds(
        crate::ChatKind::Channel,
        "text-1",
        message.id.clone(),
        vec![embed],
    );
    app.merge_history(vec![message.clone()], false);
    app.apply_pending_reactions();
    app.upsert_message(message.clone());
    assert_eq!(app.messages[0].embeds.len(), 1);
    let mut edited = message;
    edited.content = "Новый текст".into();
    edited.edited_at = Some(200);
    app.upsert_message(edited);
    assert!(app.messages[0].embeds.is_empty());
}
