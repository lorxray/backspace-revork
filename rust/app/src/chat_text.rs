use std::ops::Range;

use eframe::egui::{
    Color32, CursorIcon, FontId, Label, Sense, Stroke, Ui,
    text::{LayoutJob, TextFormat},
};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd, TextMergeStream};
use url::Url;

use crate::{
    App, ChatKind,
    chat_embeds::safe_url,
    ui::{ACCENT, ELEVATED, SECONDARY, display_name, semibold},
};

pub(crate) fn show(ui: &mut Ui, app: &App, text: &str, color: Color32) {
    let document = format_text(text, color, |id, role| resolve_name(app, id, role));
    if document.links.is_empty() {
        ui.add(Label::new(document.job).wrap().selectable(true));
    } else {
        let mut job = document.job;
        job.wrap.max_width = ui.available_width();
        let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
        let response = ui.add(
            Label::new(galley.clone())
                .selectable(true)
                .sense(Sense::click()),
        );
        let link = response.hover_pos().and_then(|pointer| {
            let position = pointer - response.rect.min;
            let index = galley.cursor_from_pos(position).index;
            document
                .links
                .iter()
                .find(|link| link.characters.contains(&index))
        });
        if let Some(link) = link {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            if response.clicked() {
                ui.ctx()
                    .open_url(eframe::egui::OpenUrl::new_tab(link.url.to_string()));
            } else {
                response.clone().on_hover_text(link.url.as_str());
            }
        }
        response.context_menu(|ui| {
            for link in &document.links {
                ui.hyperlink_to(link.url.as_str(), link.url.as_str());
            }
        });
    }
    for image in &document.images {
        crate::ui_gifs::chat_picture(ui, app, image);
    }
}

pub(crate) fn resolve_name(app: &App, id: &str, role: bool) -> Option<String> {
    if role {
        return (app.chat_kind == ChatKind::Channel)
            .then_some(app.space_details.as_ref())?
            .and_then(|details| details.roles.iter().find(|role| role.id == id))
            .map(|role| format!("@{}", role.name.trim_start_matches('@')));
    }
    let name = match app.chat_kind {
        ChatKind::Channel => app
            .space_details
            .as_ref()
            .and_then(|details| details.members.iter().find(|member| member.user_id == id))
            .map(|member| member.name()),
        ChatKind::Direct => app
            .direct
            .channels
            .iter()
            .find(|channel| app.selected_channel.as_deref() == Some(&channel.id))
            .and_then(|channel| channel.members.iter().find(|user| user.id == id))
            .map(|user| display_name(app.current_profile(user))),
    };
    name.or_else(|| {
        app.chat_session()
            .filter(|session| session.user.id == id)
            .map(|session| display_name(&session.user))
    })
    .map(|name| format!("@{name}"))
}

#[derive(Default)]
struct Document {
    job: LayoutJob,
    links: Vec<Link>,
    images: Vec<Url>,
    characters: usize,
}

struct Link {
    characters: Range<usize>,
    url: Url,
}

impl Document {
    fn append(&mut self, text: &str, format: &TextFormat) {
        self.job.append(text, 0.0, format.clone());
        self.characters += text.chars().count();
    }

    fn line_end(&mut self, format: &TextFormat) {
        if !self.job.text.is_empty() && !self.job.text.ends_with('\n') {
            self.append("\n", format);
        }
    }
}

fn format_text(
    text: &str,
    color: Color32,
    mention_name: impl Fn(&str, bool) -> Option<String>,
) -> Document {
    let plain = TextFormat::simple(FontId::proportional(15.0), color);
    let mut document = Document::default();
    let mut format = plain.clone();
    let mut formats = Vec::new();
    let mut lists = Vec::new();
    let mut link = None;
    let mut in_code = false;
    let mut in_link = false;
    let mut first_cell = true;
    let options = Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TABLES
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_GFM;
    for event in TextMergeStream::new(Parser::new_ext(text, options)) {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                document.line_end(&plain);
                formats.push(format.clone());
                format.font_id = semibold(26.0 - (level as u8 as f32 * 2.0));
            }
            Event::Start(Tag::Strong) => {
                formats.push(format.clone());
                format.font_id = semibold(format.font_id.size);
            }
            Event::Start(Tag::Emphasis) => {
                formats.push(format.clone());
                format.italics = true;
            }
            Event::Start(Tag::Strikethrough) => {
                formats.push(format.clone());
                format.strikethrough = Stroke::new(1.0_f32, format.color);
            }
            Event::Start(Tag::CodeBlock(_)) => {
                document.line_end(&plain);
                formats.push(format.clone());
                format = code_format(&format);
                in_code = true;
            }
            Event::Start(Tag::BlockQuote(kind)) => {
                document.line_end(&plain);
                formats.push(format.clone());
                format.color = SECONDARY;
                let prefix = kind.map_or("│ ".into(), |kind| format!("│ {kind:?}\n│ "));
                document.append(&prefix, &format);
            }
            Event::Start(Tag::List(number)) => {
                document.line_end(&plain);
                lists.push(number);
            }
            Event::Start(Tag::Item) => {
                document.line_end(&plain);
                let mut marker = "    ".repeat(lists.len().saturating_sub(1));
                if let Some(Some(number)) = lists.last_mut() {
                    marker.push_str(&format!("{number}. "));
                    *number = number.saturating_add(1);
                } else {
                    marker.push_str("• ");
                }
                document.append(&marker, &plain);
            }
            Event::Start(Tag::Link { dest_url, .. }) => {
                in_link = true;
                formats.push(format.clone());
                if let Some(url) = safe_url(&dest_url) {
                    link = Some((document.characters, url));
                    format = link_format(&format);
                }
            }
            Event::Start(Tag::Image { dest_url, .. }) => {
                if let Some(image) = safe_url(&dest_url) {
                    document.images.push(image);
                }
            }
            Event::Start(Tag::TableHead) => {
                document.line_end(&plain);
                formats.push(format.clone());
                format.font_id = semibold(format.font_id.size);
                first_cell = true;
            }
            Event::Start(Tag::TableRow) => first_cell = true,
            Event::Start(Tag::TableCell) => {
                if !std::mem::replace(&mut first_cell, false) {
                    document.append("   │   ", &plain);
                }
            }
            Event::Start(Tag::FootnoteDefinition(name)) => {
                document.line_end(&plain);
                document.append(&format!("[{name}] "), &plain);
            }
            Event::End(TagEnd::Link) => {
                if let Some((start, url)) = link.take() {
                    document.links.push(Link {
                        characters: start..document.characters,
                        url,
                    });
                }
                in_link = false;
                format = formats.pop().unwrap_or_else(|| plain.clone());
            }
            Event::End(
                TagEnd::CodeBlock | TagEnd::BlockQuote(_) | TagEnd::Heading(_) | TagEnd::TableHead,
            ) => {
                in_code = false;
                document.line_end(&format);
                format = formats.pop().unwrap_or_else(|| plain.clone());
            }
            Event::End(TagEnd::Strong | TagEnd::Emphasis | TagEnd::Strikethrough) => {
                format = formats.pop().unwrap_or_else(|| plain.clone());
            }
            Event::End(TagEnd::List(_)) => {
                lists.pop();
                document.line_end(&plain);
            }
            Event::End(
                TagEnd::Paragraph
                | TagEnd::Item
                | TagEnd::TableRow
                | TagEnd::Table
                | TagEnd::FootnoteDefinition
                | TagEnd::HtmlBlock,
            ) => document.line_end(&plain),
            Event::Text(text) if !in_code && !in_link => {
                append_inline(&mut document, &text, &format, &mention_name)
            }
            Event::Text(text) | Event::Html(text) | Event::InlineHtml(text) => {
                document.append(&text, &format);
            }
            Event::Code(code) => document.append(&code, &code_format(&format)),
            Event::SoftBreak | Event::HardBreak => document.append("\n", &format),
            Event::Rule => {
                document.line_end(&plain);
                document.append("────────────────────\n", &plain);
            }
            Event::TaskListMarker(checked) => {
                document.append(if checked { "[✓] " } else { "[ ] " }, &format);
            }
            Event::FootnoteReference(label) => {
                document.append(&format!("[{label}]"), &format);
            }
            _ => {}
        }
    }
    let end = document.job.text.trim_end_matches('\n').len();
    document.job.text.truncate(end);
    document
        .job
        .sections
        .retain(|section| section.byte_range.start < end);
    if let Some(section) = document.job.sections.last_mut() {
        section.byte_range.end = end;
    }
    document
}

fn code_format(format: &TextFormat) -> TextFormat {
    TextFormat {
        font_id: FontId::monospace(14.0),
        background: ELEVATED,
        ..format.clone()
    }
}

fn link_format(format: &TextFormat) -> TextFormat {
    TextFormat {
        color: ACCENT,
        underline: Stroke::new(1.0_f32, ACCENT),
        ..format.clone()
    }
}

pub(crate) fn wire_mention(text: &str) -> Option<(usize, &str, bool)> {
    let (body, _) = text.strip_prefix("<@")?.split_once('>')?;
    let (id, role) = body
        .strip_prefix('&')
        .map_or((body, false), |id| (id, true));
    (!id.is_empty()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')))
    .then_some((body.len() + 3, id, role))
}

fn mention_format(format: &TextFormat) -> TextFormat {
    TextFormat {
        font_id: semibold(format.font_id.size),
        color: ACCENT,
        background: ACCENT.gamma_multiply(0.20),
        ..format.clone()
    }
}

fn append_inline(
    document: &mut Document,
    text: &str,
    format: &TextFormat,
    mention_name: &impl Fn(&str, bool) -> Option<String>,
) {
    let mut pending = 0;
    for (offset, marker) in text.char_indices() {
        if offset < pending {
            continue;
        }
        let tail = &text[offset..];
        if marker == '<'
            && let Some((length, id, role)) = wire_mention(tail)
            && let Some(name) = mention_name(id, role)
        {
            document.append(&text[pending..offset], format);
            document.append(&name, &mention_format(format));
            pending = offset + length;
        } else if marker == '@'
            && offset
                .checked_sub(1)
                .and_then(|n| text.as_bytes().get(n))
                .is_none_or(|b| !b.is_ascii_alphanumeric() && !matches!(b, b'_' | b'@'))
            && let Some(keyword) = ["@everyone", "@here"].into_iter().find(|word| {
                tail.strip_prefix(word).is_some_and(|rest| {
                    rest.as_bytes()
                        .first()
                        .is_none_or(|b| !b.is_ascii_alphanumeric() && !matches!(b, b'_' | b'-'))
                })
            })
        {
            document.append(&text[pending..offset], format);
            document.append(keyword, &mention_format(format));
            pending = offset + keyword.len();
        } else if marker == 'h' && (tail.starts_with("https://") || tail.starts_with("http://")) {
            let candidate = tail
                .split(|c: char| c.is_whitespace() || matches!(c, '<' | '>'))
                .next()
                .unwrap_or_default()
                .trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '"']);
            if let Some(url) = safe_url(candidate) {
                document.append(&text[pending..offset], format);
                let start = document.characters;
                document.append(candidate, &link_format(format));
                document.links.push(Link {
                    characters: start..document.characters,
                    url,
                });
                pending = offset + candidate.len();
            }
        }
    }
    document.append(&text[pending..], format);
}

#[test]
fn formats_markdown_and_resolves_only_known_mentions() {
    let text = "Привет **мир**, <@123>! _Курсив_ и `<@123>`. file_name_x ~~нет~~ \\* <@9>";
    let document = format_text(text, Color32::WHITE, |id, _| {
        (id == "123").then(|| "@Настя".into())
    });
    assert_eq!(
        document.job.text,
        "Привет мир, @Настя! Курсив и <@123>. file_name_x нет * <@9>"
    );
    assert!(
        document
            .job
            .sections
            .iter()
            .any(|section| section.format.italics)
    );
}

#[test]
fn renders_markdown_blocks_and_clickable_http_links_without_unsafe_schemes() {
    let text = "# Heading\n\n1. **Bold**\n2. [x] Done\n\n> Quote\n\n| A | B |\n| --- | --- |\n| 1 | 2 |\n\n[site](https://example.test/) https://example.test/next, [unsafe](file:///tmp/x)";
    let document = format_text(text, Color32::WHITE, |_, _| None);
    assert!(document.job.text.contains("1. Bold\n2. [✓] Done"));
    assert!(document.job.text.contains("│ Quote"));
    assert!(document.job.text.contains("A   │   B\n1   │   2"));
    assert_eq!(document.links.len(), 2);
    assert_eq!(document.links[1].url.as_str(), "https://example.test/next");
}
