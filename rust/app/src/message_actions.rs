use crate::i18n::t;
use std::collections::{BTreeMap, HashMap};

use eframe::egui::{self, Frame, Label, Margin, RichText, Ui};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{
    App, ChatKind, MESSAGE_LIMIT, Update,
    api::{Api, ApiError, ChatMessage, Session, User, read_json},
    direct::DirectMessage,
    socket,
    ui::{ACCENT, DANGER, SECONDARY, display_name},
    ui_style,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MessageKind {
    #[default]
    User,
    System,
    #[serde(other)]
    Other,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct ReplyPreview {
    user: Option<User>,
    content: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Reaction {
    pub(crate) user_id: String,
    pub(crate) emoji: String,
}

pub(crate) struct ReactionChange {
    pub(crate) message_id: String,
    pub(crate) reaction: Reaction,
    pub(crate) remove: bool,
}

impl ReactionChange {
    fn apply(self, message: &mut ChatMessage) {
        if self.remove {
            message.reactions.retain(|entry| entry != &self.reaction);
        } else if !message.reactions.contains(&self.reaction) {
            message.reactions.push(self.reaction);
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Outgoing<'a> {
    pub(crate) content: &'a str,
    pub(crate) attachments: &'a [String],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) reply_to_id: Option<&'a str>,
}

#[cfg(test)]
impl<'a> Outgoing<'a> {
    pub(crate) fn plain(content: &'a str) -> Self {
        Self {
            content,
            attachments: &[],
            reply_to_id: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Address {
    chat: (ChatKind, String),
    id: String,
}

struct ReplyDraft {
    id: String,
    author: String,
    preview: String,
}

enum Mutation {
    Edit(String),
    Delete,
}

struct Dialog {
    address: Address,
    mutation: Mutation,
    error: Option<String>,
}

enum Outcome {
    Edited(Box<ChatMessage>),
    Deleted,
}

pub(crate) struct MutationResult {
    address: Address,
    result: Result<Outcome, ApiError>,
}

#[derive(Default)]
pub(crate) struct State {
    replies: HashMap<(ChatKind, String), ReplyDraft>,
    focus_composer: bool,
    dialog: Option<Dialog>,
    mutating: bool,
    pending_reactions: Vec<ReactionChange>,
    pending_embeds: HashMap<String, Vec<crate::chat_embeds::Embed>>,
}

impl State {
    pub(crate) fn switched_chat(&mut self) {
        self.focus_composer = false;
        self.dialog = None;
        self.pending_reactions.clear();
        self.pending_embeds.clear();
    }

    pub(crate) fn take_pending_embeds(
        &mut self,
        id: &str,
    ) -> Option<Vec<crate::chat_embeds::Embed>> {
        self.pending_embeds.remove(id)
    }

    pub(crate) fn reply_to(&self, kind: ChatKind, channel: &str) -> Option<&str> {
        self.replies
            .get(&(kind, channel.to_owned()))
            .map(|draft| draft.id.as_str())
    }

    pub(crate) fn clear_reply(&mut self, kind: ChatKind, channel: &str, id: &str) {
        let key = (kind, channel.to_owned());
        if self.replies.get(&key).is_some_and(|draft| draft.id == id) {
            self.replies.remove(&key);
        }
    }
}

enum Action {
    Jump,
    Reply,
    Edit,
    Delete,
    React { emoji: String, remove: bool },
    ChooseReaction,
}

pub(crate) struct RowAction {
    id: String,
    action: Action,
}

impl Api {
    async fn mutate_message(
        &self,
        session: &Session,
        address: &Address,
        mutation: Mutation,
    ) -> Result<Outcome, ApiError> {
        let path: &[&str] = match address.chat.0 {
            ChatKind::Channel => &["api", "messages", &address.id],
            ChatKind::Direct => &["api", "dm", "messages", &address.id],
        };
        match mutation {
            Mutation::Edit(content) => {
                let request = self
                    .authorized(session, Method::PATCH, path.iter().copied())?
                    .json(&json!({"content": content}));
                let message = match address.chat.0 {
                    ChatKind::Channel => read_json(request).await?,
                    ChatKind::Direct => {
                        ChatMessage::from(read_json::<DirectMessage>(request).await?)
                    }
                };
                Ok(Outcome::Edited(Box::new(message)))
            }
            Mutation::Delete => {
                let request = self.authorized(session, Method::DELETE, path.iter().copied())?;
                let _: serde_json::Value = read_json(request).await?;
                Ok(Outcome::Deleted)
            }
        }
    }
}

impl App {
    pub(crate) fn apply_message_reaction(&mut self, change: ReactionChange) {
        if let Some(message) = self
            .messages
            .iter_mut()
            .find(|row| row.id == change.message_id)
        {
            change.apply(message);
        } else if self.loading_messages && self.message_actions.pending_reactions.len() < 256 {
            self.message_actions.pending_reactions.push(change);
        }
    }

    pub(crate) fn apply_pending_reactions(&mut self) {
        for change in std::mem::take(&mut self.message_actions.pending_reactions) {
            self.apply_message_reaction(change);
        }
        for message in &mut self.messages {
            if let Some(embeds) = self.message_actions.take_pending_embeds(&message.id) {
                message.embeds = embeds;
            }
        }
    }

    pub(crate) fn apply_chat_embeds(
        &mut self,
        kind: ChatKind,
        channel: &str,
        id: String,
        embeds: Vec<crate::chat_embeds::Embed>,
    ) {
        if self.chat_kind != kind || self.selected_channel.as_deref() != Some(channel) {
            return;
        }
        if let Some(message) = self.messages.iter_mut().find(|row| row.id == id) {
            message.embeds = embeds;
        } else if !self.deleted_messages.contains(&id)
            && self.message_actions.pending_embeds.len() < 128
        {
            self.message_actions.pending_embeds.insert(id, embeds);
        }
    }

    pub(crate) fn apply_row_action(&mut self, selected: RowAction) {
        let Some(message) = self.messages.iter().find(|row| row.id == selected.id) else {
            return;
        };
        let access = Access::new(self, message);
        match selected.action {
            Action::Jump => {
                if let Some(target) = message
                    .reply_to_id
                    .clone()
                    .filter(|id| !self.deleted_messages.contains(id))
                {
                    self.jump_to_message(target);
                }
            }
            Action::Reply if access.reply => {
                let author = message
                    .user
                    .as_ref()
                    .map_or(t("native.member"), display_name)
                    .to_owned();
                self.message_actions.replies.insert(
                    (self.chat_kind, message.channel_id.clone()),
                    ReplyDraft {
                        id: message.id.clone(),
                        author,
                        preview: preview(Some(&message.content)),
                    },
                );
                self.message_actions.focus_composer = true;
            }
            Action::Edit if access.edit => self
                .start_message_dialog(message.id.clone(), Mutation::Edit(message.content.clone())),
            Action::Delete if access.delete => {
                self.start_message_dialog(message.id.clone(), Mutation::Delete)
            }
            Action::ChooseReaction if access.react && self.chat_socket_ready() => {
                self.choose_message_reaction(selected.id);
            }
            Action::React { emoji, remove }
                if self.chat_socket_ready() && (access.react || remove) =>
            {
                if self.chat_socket().is_none_or(|sender| {
                    sender
                        .try_send(socket::ChatCommand::Reaction {
                            message_id: selected.id,
                            emoji,
                            remove,
                        })
                        .is_err()
                }) {
                    self.status = Some("Не удалось отправить реакцию. Повторите попытку.".into());
                }
            }
            _ => {}
        }
    }

    fn start_message_dialog(&mut self, id: String, mutation: Mutation) {
        if self.message_actions.mutating {
            return;
        }
        let Some(channel) = self.selected_channel.clone() else {
            return;
        };
        let address = Address {
            chat: (self.chat_kind, channel),
            id,
        };
        self.message_actions.dialog = Some(Dialog {
            address,
            mutation,
            error: None,
        });
    }

    pub(crate) fn react_from_picker(&mut self, id: String, emoji: String) {
        let (Some(message), Some(session)) = (
            self.messages.iter().find(|row| row.id == id),
            self.chat_session(),
        ) else {
            return;
        };
        let remove = message
            .reactions
            .iter()
            .any(|reaction| reaction.emoji == emoji && reaction.user_id == session.user.id);
        self.apply_row_action(RowAction {
            id,
            action: Action::React { emoji, remove },
        });
    }

    fn confirm_message_dialog(&mut self) {
        let session = self.chat_session().cloned();
        let Some(dialog) = &mut self.message_actions.dialog else {
            return;
        };
        if self.message_actions.mutating {
            return;
        }
        let Some(session) = session else {
            return;
        };
        let mutation = match &dialog.mutation {
            Mutation::Edit(text) => {
                if text.trim().is_empty() || text.encode_utf16().count() > MESSAGE_LIMIT {
                    dialog.error = Some(format!("Введите от 1 до {MESSAGE_LIMIT} символов."));
                    return;
                }
                Mutation::Edit(text.clone())
            }
            Mutation::Delete => Mutation::Delete,
        };
        dialog.error = None;
        self.message_actions.mutating = true;
        let address = dialog.address.clone();
        let api = self.api.clone();
        self.launch(async move {
            let result = api.mutate_message(&session, &address, mutation).await;
            Update::MessageMutation(MutationResult { address, result })
        });
    }

    pub(crate) fn apply_message_mutation(&mut self, update: MutationResult) {
        self.message_actions.mutating = false;
        let (kind, channel) = &update.address.chat;
        let active = self.chat_kind == *kind && self.selected_channel.as_deref() == Some(channel);
        let dialog = self
            .message_actions
            .dialog
            .as_mut()
            .filter(|dialog| dialog.address == update.address);
        let result = match update.result {
            Ok(result) => result,
            Err(error) => {
                if let Some(dialog) = dialog {
                    dialog.error = Some(error.to_string());
                } else if active {
                    self.report(error);
                }
                return;
            }
        };
        if dialog.is_some() {
            self.message_actions.dialog = None;
        }
        if *kind == ChatKind::Direct && !self.socket_ready {
            self.load_direct_channels();
        }
        if !active {
            return;
        }
        match result {
            Outcome::Edited(message) => {
                if let Some(current) = self.messages.iter_mut().find(|row| row.id == message.id)
                    && current.edited_at <= message.edited_at
                {
                    if current.content != message.content
                        || current.edited_at != message.edited_at
                        || !message.embeds.is_empty()
                    {
                        current.embeds = message.embeds;
                    }
                    current.content = message.content;
                    current.edited_at = message.edited_at;
                    current.mention_everyone = message.mention_everyone;
                    current.mention_role_ids = message.mention_role_ids;
                }
            }
            Outcome::Deleted => self.delete_message(channel, update.address.id),
        }
    }
}

fn preview(content: Option<&str>) -> String {
    content
        .and_then(|text| text.lines().find(|line| !line.trim().is_empty()))
        .map_or_else(
            || "Вложение".into(),
            |text| crate::message_text(text).chars().take(240).collect(),
        )
}

struct Access {
    reply: bool,
    edit: bool,
    delete: bool,
    react: bool,
}

impl Access {
    fn new(app: &App, message: &ChatMessage) -> Self {
        let own = app
            .chat_session()
            .is_some_and(|session| session.user.id == message.user_id);
        let direct = app.chat_kind == ChatKind::Direct;
        let permissions = app
            .channels
            .iter()
            .find(|item| item.id == message.channel_id)
            .and_then(|item| item.my_permissions.as_deref())
            .and_then(|value| value.parse::<u128>().ok());
        let allowed = |bit: u32| permissions.is_none_or(|bits| bits & (1 | (1_u128 << bit)) != 0);
        let can_manage = !direct
            && (permissions.is_some_and(|bits| bits & (1 | (1 << 11)) != 0)
                || app.space_details.as_ref().is_some_and(|details| {
                    app.space_session()
                        .is_some_and(|session| session.user.id == details.owner_id)
                }));
        let user_message = message.kind == MessageKind::User;
        Self {
            reply: user_message && (direct || allowed(10)),
            edit: user_message && own,
            delete: (user_message && own) || can_manage,
            react: user_message && app.chat_socket_ready() && (direct || allowed(14)),
        }
    }
}

pub(crate) fn reply_composer(ui: &mut Ui, app: &mut App) -> bool {
    let Some(channel) = &app.selected_channel else {
        return false;
    };
    let key = (app.chat_kind, channel.clone());
    if let Some(draft) = app.message_actions.replies.get(&key) {
        let clear = Frame::NONE
            .outer_margin(Margin::symmetric(12, 0))
            .inner_margin(Margin::symmetric(10, 4))
            .fill(ui_style::CARD)
            .corner_radius(6)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let cancel = ui
                        .small_button("×")
                        .on_hover_text(t("chat.composer.cancelReply"))
                        .clicked();
                    let text = format!("Ответ для {} · {}", draft.author, draft.preview);
                    ui.add(Label::new(RichText::new(text).color(SECONDARY)).truncate());
                    cancel
                })
                .inner
            })
            .inner;
        if clear {
            app.message_actions.replies.remove(&key);
        }
    }
    std::mem::take(&mut app.message_actions.focus_composer)
}

pub(crate) fn reply_quote(ui: &mut Ui, app: &App, message: &ChatMessage) -> Option<RowAction> {
    let id = message.reply_to_id.as_ref()?;
    let source = app.messages.iter().find(|row| &row.id == id);
    let detail = source
        .map(|row| (row.user.as_ref(), Some(row.content.as_str())))
        .or_else(|| {
            if app.deleted_messages.contains(id) {
                return None;
            }
            message
                .reply_to
                .as_ref()
                .map(|quote| (quote.user.as_ref(), quote.content.as_deref()))
        });
    let label = detail.map_or_else(
        || "Исходное сообщение недоступно".to_owned(),
        |(author, content)| {
            format!(
                "{} · {}",
                author.map_or(t("native.member"), display_name),
                preview(content),
            )
        },
    );
    let label = Label::new(RichText::new(label).size(12.0).color(SECONDARY)).truncate();
    if detail.is_none() {
        ui.add(label);
        return None;
    }
    ui.add(label.sense(egui::Sense::click()))
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("Перейти к сообщению")
        .clicked()
        .then(|| RowAction {
            id: message.id.clone(),
            action: Action::Jump,
        })
}

pub(crate) fn edited_indicator(ui: &mut Ui, message: &ChatMessage) {
    if message.edited_at.is_some() {
        ui.label(RichText::new("изменено").size(10.0).color(SECONDARY));
    }
}

pub(crate) fn reactions(ui: &mut Ui, app: &App, message: &ChatMessage) -> Option<RowAction> {
    if message.reactions.is_empty() {
        return None;
    }
    let access = Access::new(app, message);
    let viewer = app.chat_session().map(|session| session.user.id.as_str());
    let mut groups = BTreeMap::<&str, (usize, bool)>::new();
    for reaction in &message.reactions {
        let group = groups.entry(&reaction.emoji).or_default();
        group.0 += 1;
        group.1 |= viewer == Some(reaction.user_id.as_str());
    }
    let mut action = None;
    ui.horizontal_wrapped(|ui| {
        for (emoji, (count, mine)) in groups {
            let enabled = app.chat_socket_ready() && (access.react || mine);
            let sticker = crate::chat_media::sticker_url(emoji);
            let response = if let Some(url) = sticker {
                let button = egui::Button::new("")
                    .selected(mine)
                    .min_size(egui::vec2(48.0, 25.0));
                let response = ui.add_enabled(enabled, button);
                let icon = egui::Rect::from_center_size(
                    response.rect.left_center() + egui::vec2(13.0, 0.0),
                    egui::vec2(18.0, 18.0),
                );
                crate::ui_gifs::paint(ui, app, Some(&url), icon, false, response.hovered());
                ui.painter().text(
                    response.rect.right_center() - egui::vec2(6.0, 0.0),
                    egui::Align2::RIGHT_CENTER,
                    count.to_string(),
                    egui::FontId::proportional(12.0),
                    crate::ui::TEXT,
                );
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, "Реакция-стикер")
                });
                response
            } else {
                let button = egui::Button::new(format!("{emoji} {count}")).selected(mine);
                ui.add_enabled(enabled, button)
            };
            let response = response.on_hover_ui(|ui| {
                let mut people = Vec::new();
                for reaction in message
                    .reactions
                    .iter()
                    .filter(|entry| entry.emoji == emoji)
                    .take(10)
                {
                    let id = reaction.user_id.as_str();
                    let name = if Some(id) == viewer {
                        t("chat.message.reactions.you")
                    } else if app.chat_kind == ChatKind::Direct {
                        app.direct
                            .channels
                            .iter()
                            .find(|d| d.id == message.channel_id)
                            .and_then(|d| d.members.iter().find(|m| m.id == id))
                            .map_or(id, display_name)
                    } else {
                        app.space_details
                            .as_ref()
                            .and_then(|s| s.members.iter().find(|m| m.user_id == id))
                            .map_or(id, |m| m.name())
                    };
                    people.push(name);
                }
                ui.label(people.join(", "));
                if count > people.len() {
                    ui.weak(format!("И ещё {}", count - people.len()));
                }
            });
            if response.clicked() {
                action = Some(RowAction {
                    id: message.id.clone(),
                    action: Action::React {
                        emoji: emoji.into(),
                        remove: mine,
                    },
                });
            }
        }
    });
    action
}

const QUICK_REACTIONS: [&str; 8] = ["👍", "❤️", "😂", "🎉", "🔥", "👀", "😢", "👎"];

pub(crate) fn row_menu(
    ui: &mut Ui,
    app: &App,
    message: &ChatMessage,
    rect: egui::Rect,
) -> Option<RowAction> {
    let access = Access::new(app, message);
    let id = ui.make_persistent_id(("message-actions", &message.id));
    let mut action = None;
    let mut menu = |ui: &mut Ui| {
        if access.react {
            ui.horizontal(|ui| {
                for emoji in QUICK_REACTIONS {
                    let mine = app.chat_session().is_some_and(|session| {
                        message
                            .reactions
                            .iter()
                            .any(|entry| entry.user_id == session.user.id && entry.emoji == emoji)
                    });
                    if ui.add(egui::Button::new(emoji).selected(mine)).clicked() {
                        action = Some(Action::React {
                            emoji: emoji.into(),
                            remove: mine,
                        });
                    }
                }
            });
            if ui.button("Все эмодзи и стикеры…").clicked() {
                action = Some(Action::ChooseReaction);
            }
        }
        if !message.content.is_empty() && ui.button(t("chat.menu.copyText")).clicked() {
            ui.ctx().copy_text(message.content.clone());
            ui.close();
        }
        if ui.button("Копировать ID сообщения").clicked() {
            ui.ctx().copy_text(message.id.clone());
            ui.close();
        }
        if access.reply && ui.button(t("common.actions.reply")).clicked() {
            action = Some(Action::Reply);
        }
        if access.edit && ui.button("Редактировать").clicked() {
            action = Some(Action::Edit);
        }
        if access.delete
            && ui
                .button(RichText::new(t("chat.stickers.remove")).color(DANGER))
                .clicked()
        {
            action = Some(Action::Delete);
        }
        if action.is_some() {
            ui.close();
        }
    };
    let button = egui::Rect::from_min_size(
        rect.right_top() - egui::vec2(34.0, 0.0),
        egui::vec2(28.0, 22.0),
    );
    let mut quick = None;
    let affordance = ui.interact(button, id.with("more"), egui::Sense::click());
    let compact = rect.width() <= 479.0;
    if compact
        || ui.rect_contains_pointer(rect)
        || affordance.has_focus()
        || egui::Popup::menu(&affordance).is_open()
    {
        use crate::ui_style::Icon;
        let mut toolbar = button;
        if !compact {
            toolbar.min.x -= 28.0
                * (u8::from(access.reply) + u8::from(access.react) + u8::from(access.edit)) as f32;
        }
        ui.painter()
            .rect_filled(toolbar.expand(3.0), 7, ui_style::ELEVATED);
        ui_style::paint_icon(
            ui,
            button.center(),
            Icon::More,
            if affordance.hovered() {
                crate::ui::TEXT
            } else {
                SECONDARY
            },
        );
        let mut target = button;
        for (allowed, icon, label, command) in [
            (access.edit, Icon::Edit, "Редактировать", Action::Edit),
            (
                access.reply,
                Icon::Reply,
                t("common.actions.reply"),
                Action::Reply,
            ),
            (
                access.react,
                Icon::Smile,
                t("common.actions.addReaction"),
                Action::ChooseReaction,
            ),
        ] {
            if compact || !allowed {
                continue;
            }
            target = target.translate(egui::vec2(-28.0, 0.0));
            let hit = ui
                .interact(target, id.with(label), egui::Sense::click())
                .on_hover_text(label);
            if hit.hovered() {
                ui.painter().rect_filled(target, 4, ui_style::BORDER);
            }
            ui_style::paint_icon(
                ui,
                target.center(),
                icon,
                if hit.hovered() {
                    crate::ui::TEXT
                } else {
                    SECONDARY
                },
            );
            if hit.clicked() {
                quick = Some(command);
            }
        }
        affordance.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                true,
                t("chat.message.actions.openMenu"),
            )
        });
    }
    let secondary = ui.rect_contains_pointer(rect)
        && ui.input(|input| input.pointer.button_clicked(egui::PointerButton::Secondary));
    let open = if secondary {
        Some(egui::SetOpenCommand::Bool(true))
    } else {
        affordance.clicked().then_some(egui::SetOpenCommand::Toggle)
    };
    egui::Popup::menu(&affordance)
        .open_memory(open)
        .show(&mut menu);
    action.or(quick).map(|action| RowAction {
        id: message.id.clone(),
        action,
    })
}

pub(crate) fn show_dialog(ctx: &egui::Context, app: &mut App) {
    let Some(dialog) = &mut app.message_actions.dialog else {
        return;
    };
    let busy = app.message_actions.mutating;
    let response = egui::Modal::new(egui::Id::new("message-confirm-dialog"))
        .frame(ui_style::modal_frame(ctx))
        .show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 70.0).clamp(200.0, 480.0));
            let label = match &mut dialog.mutation {
                Mutation::Edit(text) => {
                    ui.heading("Редактировать сообщение");
                    ui.add_enabled(
                        !busy,
                        egui::TextEdit::multiline(text)
                            .desired_width(f32::INFINITY)
                            .desired_rows(5),
                    );
                    t("common.actions.save")
                }
                Mutation::Delete => {
                    ui.heading("Удалить сообщение?");
                    ui.label("Сообщение исчезнет из истории чата.");
                    t("chat.stickers.remove")
                }
            };
            if let Some(error) = &dialog.error {
                ui.label(RichText::new(error).color(DANGER));
            }
            ui.horizontal(|ui| {
                let cancel = ui
                    .add_enabled(!busy, egui::Button::new(t("chat.stickers.cancel")))
                    .clicked();
                let color = if matches!(dialog.mutation, Mutation::Delete) {
                    DANGER
                } else {
                    ACCENT
                };
                let confirm = ui
                    .add_enabled(!busy, egui::Button::new(label).fill(color))
                    .clicked();
                (cancel, confirm)
            })
            .inner
        });
    let (cancel, confirm) = response.inner;
    if !busy && (cancel || response.should_close()) {
        app.message_actions.dialog = None;
    } else if confirm {
        app.confirm_message_dialog();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server_smoke::{required_env, wait_for};

    fn wait(app: &mut App, step: &str, complete: impl Fn(&App) -> bool) {
        wait_for(app, &mut Default::default(), step, |app, _| complete(app));
    }

    fn client(origin: &str, username: &str, password: &str, channel: &str) -> App {
        let mut app = App::new(&egui::Context::default()).unwrap();
        app.server = origin.into();
        app.username = required_env(username);
        app.password = required_env(password);
        app.login();
        wait(&mut app, "discover fixture channels", |app| {
            app.socket_ready && app.channels.iter().any(|item| item.id == channel)
        });
        app.select_channel(channel.to_owned());
        wait(&mut app, "open fixture channel", |app| {
            app.socket_ready
                && !app.loading_messages
                && app.selected_channel.as_deref() == Some(channel)
        });
        app
    }

    fn exercise_actions(author: &mut App, peer: &mut App, channel: &str, direct: bool) {
        let text = if direct {
            "DM message actions"
        } else {
            "Channel message actions"
        };
        author.draft = text.into();
        author.send_message();
        wait(author, "send source message", |app| {
            !app.sending && app.messages.iter().any(|row| row.content == text)
        });
        let target = author
            .messages
            .iter()
            .find(|row| row.content == text)
            .unwrap()
            .id
            .clone();
        if direct {
            wait(peer, "receive DM conversation", |app| {
                app.direct.channels.iter().any(|row| row.id == channel)
            });
            peer.select_direct(channel.to_owned());
        }
        wait(peer, "receive source message", |app| {
            app.messages.iter().any(|row| row.id == target)
        });

        peer.apply_row_action(RowAction {
            id: target.clone(),
            action: Action::Reply,
        });
        assert_eq!(
            peer.message_actions.reply_to(peer.chat_kind, channel),
            Some(target.as_str())
        );
        peer.draft = "Ответ на сообщение".into();
        peer.send_message();
        wait(peer, "send reply", |app| {
            !app.sending
                && app.messages.iter().any(|row| {
                    row.content == "Ответ на сообщение"
                        && row.reply_to_id.as_deref() == Some(&target)
                })
        });
        assert!(
            peer.message_actions
                .reply_to(peer.chat_kind, channel)
                .is_none()
        );
        wait(author, "receive hydrated reply", |app| {
            app.messages.iter().any(|row| {
                row.reply_to_id.as_deref() == Some(&target)
                    && row
                        .reply_to
                        .as_ref()
                        .and_then(|quote| quote.content.as_deref())
                        == Some(text)
            })
        });

        author.apply_row_action(RowAction {
            id: target.clone(),
            action: Action::Edit,
        });
        author.message_actions.dialog.as_mut().unwrap().mutation =
            Mutation::Edit("Изменено в Rust".into());
        author.confirm_message_dialog();
        for app in [&mut *author, &mut *peer] {
            wait(app, "edit message", |app| {
                app.messages.iter().any(|row| {
                    row.id == target && row.content == "Изменено в Rust" && row.edited_at.is_some()
                })
            });
        }

        for remove in [false, true] {
            peer.apply_row_action(RowAction {
                id: target.clone(),
                action: Action::React {
                    emoji: "👍".into(),
                    remove,
                },
            });
            let user = peer.session.as_ref().unwrap().user.id.clone();
            for app in [&mut *author, &mut *peer] {
                wait(app, "apply reaction", |app| {
                    app.messages.iter().any(|row| {
                        row.id == target
                            && row
                                .reactions
                                .iter()
                                .any(|entry| entry.user_id == user && entry.emoji == "👍")
                                != remove
                    })
                });
            }
        }

        author.apply_row_action(RowAction {
            id: target.clone(),
            action: Action::Delete,
        });
        author.confirm_message_dialog();
        for app in [author, peer] {
            wait(app, "delete message", |app| {
                app.deleted_messages.contains(&target)
            });
        }
    }

    #[test]
    #[ignore = "requires a separately started local Backspace fixture"]
    fn isolated_server_native_message_actions_round_trip() {
        let origin = required_env("BACKSPACE_NATIVE_TEST_ORIGIN");
        let url = url::Url::parse(&origin).unwrap();
        assert_eq!(url.scheme(), "http");
        assert_eq!(url.host_str(), Some("127.0.0.1"));
        let channel = required_env("BACKSPACE_NATIVE_TEST_ACTIONS_CHANNEL");
        let mut author = client(
            &origin,
            "BACKSPACE_NATIVE_TEST_USERNAME",
            "BACKSPACE_NATIVE_TEST_PASSWORD",
            &channel,
        );
        let mut peer = client(
            &origin,
            "BACKSPACE_NATIVE_TEST_PEER_USERNAME",
            "BACKSPACE_NATIVE_TEST_PEER_PASSWORD",
            &channel,
        );
        exercise_actions(&mut author, &mut peer, &channel, false);

        author.show_direct();
        peer.show_direct();
        let peer_id = peer.session.as_ref().unwrap().user.id.clone();
        author.open_direct_chat(peer_id);
        wait(&mut author, "open fixture DM", |app| {
            app.selected_channel.is_some() && !app.loading_messages
        });
        let direct = author.selected_channel.clone().unwrap();
        exercise_actions(&mut author, &mut peer, &direct, true);
    }
}
