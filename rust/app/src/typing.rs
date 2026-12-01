use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use eframe::egui::{RichText, Ui};

use crate::{App, ChatKind, socket::ChatCommand, ui::SECONDARY};

#[derive(Default)]
pub(crate) struct Typing {
    last_sent: Option<Instant>,
    people: HashMap<String, (String, Instant)>,
}

impl App {
    pub(crate) fn announce_typing(&mut self) {
        let (Some(channel), Some(sender)) = (&self.selected_channel, &self.chat_commands) else {
            return;
        };
        let now = Instant::now();
        if self.draft.trim().is_empty()
            || self
                .typing
                .last_sent
                .is_some_and(|last| now - last < Duration::from_secs(3))
        {
            return;
        }
        let command = ChatCommand::Typing {
            channel: channel.clone(),
            direct: self.chat_kind == ChatKind::Direct,
        };
        if sender.try_send(command).is_ok() {
            self.typing.last_sent = Some(now);
        }
    }

    pub(crate) fn apply_typing(&mut self, channel: String, user: String, name: Option<String>) {
        if self.selected_channel.as_deref() != Some(&channel)
            || self
                .session
                .as_ref()
                .is_some_and(|session| session.user.id == user)
        {
            return;
        }
        if let Some(name) = name {
            self.typing
                .people
                .insert(user, (name, Instant::now() + Duration::from_secs(6)));
        } else {
            self.typing.people.remove(&user);
        }
    }

    pub(crate) fn show_typing(&mut self, ui: &mut Ui) {
        let now = Instant::now();
        self.typing.people.retain(|_, (_, expiry)| *expiry > now);
        let people = &self.typing.people;
        let Some(expiry) = people.values().map(|(_, expiry)| *expiry).min() else {
            return;
        };
        ui.ctx().request_repaint_after(expiry - now);
        let label = if people.len() > 3 {
            format!("Печатают: {} участников", people.len())
        } else {
            let mut names: Vec<_> = people.values().map(|(name, _)| name.as_str()).collect();
            names.sort_unstable();
            format!("{} печатает…", names.join(", "))
        };
        ui.add(
            eframe::egui::Label::new(RichText::new(label).size(12.0).color(SECONDARY)).truncate(),
        );
    }
}
