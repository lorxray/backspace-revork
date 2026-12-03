use std::ops::Range;

use eframe::egui::{
    self, Context, Id, Key, Modifiers, TextEdit, Ui,
    text::{CCursor, CCursorRange},
    text_edit::TextEditState,
};
use pulldown_cmark::{Event, Parser, Tag};

use crate::{
    App, ChatKind,
    chat_text::{resolve_name, wire_mention},
    ui::display_name,
};

struct Mention {
    wire: Range<usize>,
    display: Range<usize>,
}

struct DraftView {
    text: String,
    mentions: Vec<Mention>,
}

impl DraftView {
    fn new(wire: &str, name: impl Fn(&str, bool) -> Option<String>) -> Self {
        let code: Vec<_> = Parser::new(wire)
            .into_offset_iter()
            .filter_map(|(event, range)| {
                matches!(event, Event::Code(_) | Event::Start(Tag::CodeBlock(_))).then_some(range)
            })
            .collect();
        let mut text = String::new();
        let mut mentions = Vec::new();
        let mut pending = 0;
        for (start, _) in wire.match_indices("<@") {
            if start < pending || code.iter().any(|range| range.contains(&start)) {
                continue;
            }
            if let Some((length, id, role)) = wire_mention(&wire[start..])
                && let Some(label) = name(id, role)
            {
                text.push_str(&wire[pending..start]);
                let display_start = text.len();
                text.push_str(&label);
                pending = start + length;
                mentions.push(Mention {
                    wire: start..pending,
                    display: display_start..text.len(),
                });
            }
        }
        text.push_str(&wire[pending..]);
        Self { text, mentions }
    }

    fn from_chat(app: &App) -> Self {
        Self::new(&app.draft, |id, role| resolve_name(app, id, role))
    }

    fn to_wire(&self, displayed: usize, range_end: bool) -> usize {
        let mut wire = 0;
        let mut display = 0;
        for mention in &self.mentions {
            if displayed <= mention.display.start {
                break;
            }
            if displayed < mention.display.end {
                return if range_end {
                    mention.wire.end
                } else {
                    mention.wire.start
                };
            }
            wire = mention.wire.end;
            display = mention.display.end;
        }
        wire + displayed - display
    }

    fn to_display(&self, position: usize) -> usize {
        let mut wire = 0;
        let mut display = 0;
        for mention in &self.mentions {
            if position <= mention.wire.start {
                break;
            }
            if position < mention.wire.end {
                return mention.display.start;
            }
            wire = mention.wire.end;
            display = mention.display.end;
        }
        display + position - wire
    }

    fn update(&self, wire: &mut String, next: &str, cursor: usize) -> usize {
        let mut start = 0;
        for (before, after) in self.text.chars().zip(next.chars()) {
            if before != after || start >= cursor {
                break;
            }
            start += before.len_utf8();
        }
        let mut old_end = self.text.len();
        let mut new_end = next.len();
        for (before, after) in self.text[start..]
            .chars()
            .rev()
            .zip(next[start..].chars().rev())
        {
            if before != after {
                break;
            }
            old_end -= before.len_utf8();
            new_end -= before.len_utf8();
        }
        self.replace(wire, start..old_end, &next[start..new_end])
    }

    fn replace(&self, wire: &mut String, display: Range<usize>, text: &str) -> usize {
        let start = self.to_wire(display.start, false);
        let end = self.to_wire(display.end, true);
        wire.replace_range(start..end, text);
        start + text.len()
    }
}

fn byte_index(text: &str, index: usize) -> usize {
    text.char_indices()
        .nth(index)
        .map_or(text.len(), |(offset, _)| offset)
}

fn restore_cursor(app: &App, ctx: &Context, id: Id, cursor: usize, mut state: TextEditState) {
    let view = DraftView::from_chat(app);
    let at = view.to_display(cursor).min(view.text.len());
    state
        .cursor
        .set_char_range(Some(CCursorRange::one(CCursor::new(
            view.text[..at].chars().count(),
        ))));
    state.store(ctx, id);
    ctx.memory_mut(|memory| memory.request_focus(id));
}

pub(crate) fn insert(app: &mut App, ctx: &Context, id: Id, text: &str) {
    let view = DraftView::from_chat(app);
    let state = TextEditState::load(ctx, id).unwrap_or_default();
    let range = state.cursor.char_range().map_or_else(
        || view.text.len()..view.text.len(),
        |range| {
            let sorted = range.as_sorted_char_range();
            byte_index(&view.text, sorted.start)..byte_index(&view.text, sorted.end)
        },
    );
    let cursor = view.replace(&mut app.draft, range, text);
    restore_cursor(app, ctx, id, cursor, state);
}

pub(crate) fn edit(
    ui: &mut Ui,
    app: &mut App,
    id: Id,
    builder: impl FnOnce(TextEdit<'_>) -> TextEdit<'_>,
) -> bool {
    let view = DraftView::from_chat(app);
    let mut shown = view.text.clone();
    let output = builder(TextEdit::multiline(&mut shown).id(id)).show(ui);
    let changed = output.response.changed();
    output
        .response
        .on_hover_text("Enter — отправить, Shift+Enter — новая строка");
    if changed && shown != view.text {
        let index = output.cursor_range.map_or(shown.len(), |cursor| {
            byte_index(&shown, cursor.primary.index)
        });
        let cursor = view.update(&mut app.draft, &shown, index);
        if DraftView::from_chat(app).text != shown {
            restore_cursor(app, ui.ctx(), id, cursor, output.state);
        }
    }
    changed
}

#[derive(Clone, PartialEq, Eq)]
struct Trigger {
    range: Range<usize>,
    search: String,
}

fn trigger(draft: &str, position: usize) -> Option<Trigger> {
    let text = &draft[..position];
    let start = text.rfind('@')?;
    if text[..start]
        .chars()
        .next_back()
        .is_some_and(|c| !c.is_whitespace())
        || text[start + 1..]
            .chars()
            .any(|c| c.is_whitespace() || c == '<')
        || Parser::new(draft).into_offset_iter().any(|(event, range)| {
            range.contains(&start)
                && matches!(event, Event::Code(_) | Event::Start(Tag::CodeBlock(_)))
        })
    {
        return None;
    }
    Some(Trigger {
        range: start..position,
        search: text[start + 1..].to_lowercase(),
    })
}

struct Candidate {
    user_id: String,
    label: String,
    username: String,
}

fn candidates(app: &App, search: &str) -> Vec<Candidate> {
    let matches = |name: &str, username: &str| {
        name.to_lowercase().contains(search) || username.to_lowercase().contains(search)
    };
    let mut candidates: Vec<_> = match app.chat_kind {
        ChatKind::Channel => app
            .space_details
            .iter()
            .flat_map(|details| &details.members)
            .filter(|member| matches(member.name(), &member.user.account.username))
            .map(|member| Candidate {
                user_id: member.user_id.clone(),
                label: member.name().to_owned(),
                username: member.user.account.username.clone(),
            })
            .collect(),
        ChatKind::Direct => app
            .direct
            .channels
            .iter()
            .find(|channel| app.selected_channel.as_deref() == Some(&channel.id))
            .into_iter()
            .flat_map(|channel| &channel.members)
            .map(|user| app.current_profile(user))
            .filter(|user| matches(display_name(user), &user.username))
            .map(|user| Candidate {
                user_id: user.id.clone(),
                label: display_name(user).to_owned(),
                username: user.username.clone(),
            })
            .collect(),
    };
    candidates.sort_by_cached_key(|candidate| {
        (
            !candidate.label.to_lowercase().starts_with(search),
            candidate.label.to_lowercase(),
        )
    });
    candidates.truncate(6);
    candidates
}

#[derive(Clone)]
struct Navigation {
    trigger: Trigger,
    selected: usize,
    dismissed: bool,
}

pub(crate) fn complete(ui: &mut Ui, app: &mut App, edit_id: Id) -> bool {
    let state_id = edit_id.with("mention-completion");
    if !ui.memory(|memory| memory.has_focus(edit_id)) || app.sending {
        ui.data_mut(|data| data.remove::<Navigation>(state_id));
        return false;
    }
    let Some(state) = TextEditState::load(ui.ctx(), edit_id) else {
        return false;
    };
    let view = DraftView::from_chat(app);
    let pending = state.cursor.char_range().and_then(|cursor| {
        cursor
            .is_empty()
            .then_some(byte_index(&view.text, cursor.primary.index))
    });
    let Some(trigger) = pending.and_then(|at| trigger(&app.draft, view.to_wire(at, false))) else {
        ui.data_mut(|data| data.remove::<Navigation>(state_id));
        return false;
    };
    let mut navigation = ui
        .data(|data| data.get_temp::<Navigation>(state_id))
        .filter(|old| old.trigger == trigger)
        .unwrap_or(Navigation {
            trigger,
            selected: 0,
            dismissed: false,
        });
    if navigation.dismissed {
        return false;
    }
    let candidates = candidates(app, &navigation.trigger.search);
    if candidates.is_empty() {
        return false;
    }
    navigation.selected = navigation.selected.min(candidates.len() - 1);
    let mut choose = None;
    ui.input_mut(|input| {
        if input
            .events
            .iter()
            .any(|event| matches!(event, egui::Event::Ime(_)))
        {
            return;
        }
        if input.consume_key(Modifiers::NONE, Key::Escape) {
            navigation.dismissed = true;
        } else if input.consume_key(Modifiers::NONE, Key::ArrowUp) {
            navigation.selected = navigation.selected.saturating_sub(1);
        } else if input.consume_key(Modifiers::NONE, Key::ArrowDown) {
            navigation.selected = (navigation.selected + 1).min(candidates.len() - 1);
        } else if input.consume_key(Modifiers::NONE, Key::Enter)
            || input.consume_key(Modifiers::NONE, Key::Tab)
        {
            choose = Some(navigation.selected);
        }
    });
    if !navigation.dismissed && choose.is_none() {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.label("Упомянуть участника");
            for (index, candidate) in candidates.iter().enumerate() {
                let text = format!("{} · @{}", candidate.label, candidate.username);
                if ui
                    .selectable_label(index == navigation.selected, text)
                    .clicked()
                {
                    choose = Some(index);
                }
            }
        });
    }
    if let Some(index) = choose {
        let insertion = format!("<@{}> ", candidates[index].user_id);
        let range = navigation.trigger.range;
        let cursor = range.start + insertion.len();
        app.draft.replace_range(range, &insertion);
        restore_cursor(app, ui.ctx(), edit_id, cursor, state);
        app.announce_typing();
        ui.data_mut(|data| data.remove::<Navigation>(state_id));
        return true;
    }
    ui.data_mut(|data| data.insert_temp(state_id, navigation));
    false
}

#[test]
fn mention_labels_map_unicode_edits_back_to_wire() {
    let mut draft = "🙂 <@alice-1> и `<@alice-1>`".to_owned();
    let view = DraftView::new(&draft, |id, _| (id == "alice-1").then(|| "@Алиса".into()));
    assert_eq!(view.text, "🙂 @Алиса и `<@alice-1>`");
    let next = view.text.replace("@Алиса", "🫶");
    view.update(&mut draft, &next, "🙂 🫶".len());
    assert_eq!(draft, "🙂 🫶 и `<@alice-1>`");
    let draft = "🙂 @Али";
    assert_eq!(trigger(draft, draft.len()).unwrap().range, 5..draft.len());
    assert!(trigger("abc@Али", "abc@Али".len()).is_none());
    assert!(trigger("` @Али`", "` @Али".len()).is_none());

    let mut draft = "🙂 <@alice-1> <@&helpers>".to_owned();
    let view = DraftView::new(&draft, |id, role| match (id, role) {
        ("alice-1", false) => Some("@Алиса".into()),
        ("helpers", true) => Some("@Помощники".into()),
        _ => None,
    });
    let inside = view.text.find("л").unwrap();
    let cursor = view.replace(&mut draft, inside..inside + "л".len(), "");
    assert_eq!(draft, "🙂  <@&helpers>");
    assert_eq!(cursor, "🙂 ".len());
}
