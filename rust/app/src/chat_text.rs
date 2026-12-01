use eframe::egui::{
    Color32, FontId, Label, Stroke, Ui,
    text::{LayoutJob, TextFormat},
};

use crate::{
    App,
    ui::{ACCENT, display_name, semibold},
};

pub(crate) fn show(ui: &mut Ui, app: &App, text: &str, color: Color32) {
    let job = format_text(text, color, |id| {
        app.space_details
            .as_ref()
            .and_then(|details| details.members.iter().find(|member| member.user_id == id))
            .map(|member| format!("@{}", member.name()))
            .or_else(|| {
                app.session
                    .as_ref()
                    .map(|session| &session.user)
                    .into_iter()
                    .chain(
                        app.direct
                            .channels
                            .iter()
                            .filter(|channel| app.selected_channel.as_deref() == Some(&channel.id))
                            .flat_map(|channel| &channel.members),
                    )
                    .find(|user| user.id == id)
                    .map(|user| format!("@{}", display_name(app.current_profile(user))))
            })
    });
    ui.add(Label::new(job).wrap().selectable(true));
}

fn format_text(
    text: &str,
    color: Color32,
    mention_name: impl Fn(&str) -> Option<String>,
) -> LayoutJob {
    let plain = TextFormat::simple(FontId::proportional(15.0), color);
    let mut job = LayoutJob::default();
    let mut remaining = text;
    let mut prefix = 0;
    while let Some((offset, mark)) = remaining[prefix..]
        .char_indices()
        .find(|(_, ch)| matches!(ch, '<' | '\\' | '*' | '_' | '~' | '`'))
    {
        let start = prefix + offset;
        let tail = &remaining[start..];
        let previous = remaining[..start].chars().next_back();
        let segment = match mark {
            '\\' => tail[1..]
                .chars()
                .next()
                .filter(|ch| matches!(ch, '<' | '\\' | '*' | '_' | '~' | '`'))
                .map(|ch| {
                    (
                        1 + ch.len_utf8(),
                        &tail[1..1 + ch.len_utf8()],
                        plain.clone(),
                    )
                }),
            '<' => {
                if let Some((id, _)) = tail
                    .strip_prefix("<@")
                    .and_then(|mention| mention.split_once('>'))
                    && !id.is_empty()
                    && id.bytes().all(|byte| byte.is_ascii_digit())
                    && let Some(name) = mention_name(id)
                {
                    job.append(&remaining[..start], 0.0, plain.clone());
                    let mut style = plain.clone();
                    style.font_id = semibold(15.0);
                    style.color = ACCENT;
                    style.background = ACCENT.gamma_multiply(0.20);
                    job.append(&name, 0.0, style);
                    remaining = &tail[id.len() + 3..];
                    prefix = 0;
                    continue;
                }
                None
            }
            _ => markup(tail, previous, &plain),
        };
        if let Some((length, content, format)) = segment {
            job.append(&remaining[..start], 0.0, plain.clone());
            job.append(content, 0.0, format);
            remaining = &tail[length..];
            prefix = 0;
        } else {
            prefix = start + mark.len_utf8();
        }
    }
    job.append(remaining, 0.0, plain);
    job
}

fn markup<'a>(
    tail: &'a str,
    previous: Option<char>,
    plain: &TextFormat,
) -> Option<(usize, &'a str, TextFormat)> {
    let marker = ["```", "**", "__", "~~", "`", "*", "_"]
        .into_iter()
        .find(|marker| tail.starts_with(marker))?;
    let code = marker.starts_with('`');
    if marker.starts_with('_') && previous.is_some_and(char::is_alphanumeric) {
        return None;
    }
    let inner = &tail[marker.len()..];
    let (content, after) = inner.split_once(marker)?;
    if content.is_empty()
        || (marker != "```" && content.contains('\n'))
        || (!code && content.trim() != content)
        || (marker.starts_with('_') && after.chars().next().is_some_and(char::is_alphanumeric))
    {
        return None;
    }
    let mut format = plain.clone();
    match marker {
        "**" | "__" => format.font_id = semibold(15.0),
        "*" | "_" => format.italics = true,
        "~~" => format.strikethrough = Stroke::new(1.0_f32, format.color),
        _ => {
            format.font_id = FontId::monospace(14.0);
            format.background = crate::ui::ELEVATED;
        }
    }
    let displayed = if marker == "```" {
        content
            .split_once('\n')
            .map_or(content, |(_, lines)| lines.trim_end_matches('\n'))
    } else {
        content
    };
    Some((content.len() + 2 * marker.len(), displayed, format))
}

#[test]
fn formats_plain_text_and_resolves_only_known_mentions() {
    let text = "Привет **мир**, <@123>! _Курсив_ и `code`. file_name_x ~~нет~~ \\* <@9>";
    let job = format_text(text, Color32::WHITE, |id| {
        (id == "123").then(|| "@Настя".into())
    });
    assert_eq!(
        job.text,
        "Привет мир, @Настя! Курсив и code. file_name_x нет * <@9>"
    );
    assert!(job.sections.iter().any(|section| section.format.italics));
}
