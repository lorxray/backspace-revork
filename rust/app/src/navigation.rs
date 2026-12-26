//! Back/forward navigation stays inside the signed-in session.
use crate::{App, ChatKind, social::Tab};
use eframe::egui::{Context, Key, Modifiers, PointerButton};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Home {
    #[default]
    Friends,
    Explore,
    Project,
}

#[derive(Clone, PartialEq, Eq)]
enum Destination {
    Channel { space: String, channel: String },
    Direct(String),
    Friends(Tab),
    Explore,
    Project,
}

#[derive(Default)]
pub(crate) struct History {
    entries: Vec<Destination>,
    index: usize,
    requested: Option<(String, String)>,
}

impl History {
    fn record(&mut self, location: Destination) {
        if self.entries.get(self.index) == Some(&location) {
            return;
        }
        self.entries.truncate(self.index + 1);
        if self.entries.len() >= 128 {
            self.entries.remove(0);
        }
        self.entries.push(location);
        self.index = self.entries.len() - 1;
    }

    pub(crate) fn take_channel(&mut self, space: &str) -> Option<String> {
        self.requested
            .take()
            .filter(|(id, _)| id == space)
            .map(|(_, channel)| channel)
    }
}

impl App {
    fn location(&self) -> Option<Destination> {
        if self.session.is_none() || self.viewing_voice {
            return None;
        }
        match self.home {
            Home::Explore => return Some(Destination::Explore),
            Home::Project => return Some(Destination::Project),
            Home::Friends => {}
        }
        match self.chat_kind {
            ChatKind::Direct => Some(self.selected_channel.clone().map_or_else(
                || Destination::Friends(self.direct.social.tab),
                Destination::Direct,
            )),
            ChatKind::Channel if !self.loading_channels => Some(Destination::Channel {
                space: self.selected_space.clone()?,
                channel: self.selected_channel.clone()?,
            }),
            _ => None,
        }
    }

    fn history_target(&self, delta: isize) -> Option<(usize, &Destination)> {
        if self.session.is_none()
            || self.loading_channels
            || self.settings_page.is_some()
            || !matches!(delta, -1 | 1)
        {
            return None;
        }
        let mut position = self.navigation.index;
        loop {
            position = position.checked_add_signed(delta)?;
            let dest = self.navigation.entries.get(position)?;
            let valid = match dest {
                Destination::Direct(id) => self.direct.channels.iter().any(|d| d.id == *id),
                Destination::Channel { space, channel } => {
                    self.spaces.iter().any(|s| s.id == *space)
                        && (self.selected_space.as_ref() != Some(space)
                            || self.channels.iter().any(|c| c.id == *channel))
                }
                _ => true,
            };
            if valid {
                return Some((position, dest));
            }
        }
    }

    pub(crate) fn can_navigate(&self, delta: isize) -> bool {
        self.history_target(delta).is_some()
    }

    pub(crate) fn navigate(&mut self, delta: isize) {
        let Some((index, dest)) = self.history_target(delta) else {
            return;
        };
        match dest.clone() {
            Destination::Explore => self.show_explore(),
            Destination::Project => self.show_project(),
            Destination::Friends(tab) => {
                self.show_friends();
                self.direct.social.tab = tab;
            }
            Destination::Direct(id) => {
                self.show_direct();
                self.select_direct(id);
            }
            Destination::Channel { space, channel } => {
                if self.selected_space.as_ref() == Some(&space) {
                    self.show_text_view();
                    self.select_channel(channel);
                } else {
                    self.select_space(space.clone());
                    self.navigation.requested = Some((space, channel));
                }
            }
        }
        self.navigation.index = index;
    }

    pub(crate) fn navigation_shortcuts(&mut self, ctx: &Context) {
        if let Some(location) = self.location() {
            self.navigation.record(location);
        }
        if self.session.is_none()
            || self.settings_page.is_some()
            || self.loading_channels
            || self.stream_viewer.fullscreen
            || ctx.memory(|m| m.top_modal_layer().is_some())
        {
            return;
        }
        let delta = ctx.input_mut(|input| {
            for (key, button, direction) in [
                (Key::ArrowLeft, PointerButton::Extra1, -1),
                (Key::ArrowRight, PointerButton::Extra2, 1),
            ] {
                if input.pointer.button_pressed(button)
                    || (input.modifiers == Modifiers::ALT
                        && input.events.iter().any(|ev| {
                            matches!(ev, eframe::egui::Event::Key {
                            key: k, repeat: false, pressed: true, ..
                        } if *k == key)
                        })
                        && input.consume_key(Modifiers::ALT, key))
                {
                    return Some(direction);
                }
            }
            None
        });
        if let Some(delta) = delta {
            self.navigate(delta);
        }
    }
}

#[cfg(test)]
#[test]
fn history_deduplicates_and_truncates_forward_branch() {
    let mut history = History::default();
    history.record(Destination::Explore);
    history.record(Destination::Explore);
    history.record(Destination::Direct("dm".into()));
    assert_eq!(history.entries.len(), 2);
    history.index = 0;
    history.record(Destination::Friends(Tab::Pending));
    assert!(matches!(
        history.entries.as_slice(),
        [Destination::Explore, Destination::Friends(Tab::Pending)]
    ));
    history.requested = Some(("space".into(), "channel".into()));
    assert!(history.take_channel("other").is_none());
    assert!(history.take_channel("space").is_none());
}
