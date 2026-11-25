//! The Rust port of `src/autoLaunch.ts`.

#![forbid(unsafe_code)]

/// Port of `deriveStartMinimizedFromArgs` (`src/autoLaunch.ts:1`).
pub fn derive_start_minimized_from_args(args: Option<Vec<String>>) -> Result<bool, String> {
    Ok(args.is_some_and(|args| args.iter().any(|arg| arg == "--hidden")))
}

/// Port of `parseExecPathFromDesktopFile` (`src/autoLaunch.ts:15`).
pub fn parse_exec_path_from_desktop_file(content: String) -> Result<Option<String>, String> {
    for raw in content.split('\n') {
        // JavaScript trims the BOM and preserves NEL. Rust's default trim does the reverse.
        let line =
            raw.trim_matches(|c: char| (c.is_whitespace() && c != '\u{0085}') || c == '\u{feff}');
        let Some(value) = line.strip_prefix("Exec=").filter(|value| !value.is_empty()) else {
            continue;
        };
        if let Some(quoted) = value.strip_prefix('"') {
            return Ok(quoted
                .split_once('"')
                .map(|(path, _)| path)
                .filter(|path| !path.is_empty())
                .map(str::to_owned));
        }
        return Ok(Some(
            value
                .split_once(' ')
                .map_or(value, |(path, _)| path)
                .to_owned(),
        ));
    }
    Ok(None)
}

/// Port of `shouldReapplyAppImage` (`src/autoLaunch.ts:45`).
pub fn should_reapply_app_image(
    current_app_image_path: Option<String>,
    recorded_exec_path: Option<String>,
) -> Result<bool, String> {
    Ok(matches!(
        (current_app_image_path.as_deref(), recorded_exec_path.as_deref()),
        (Some(current), Some(recorded)) if !current.is_empty() && !recorded.is_empty() && current != recorded
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_only_the_exact_hidden_argument() {
        let args = vec!["--hidden=true".into(), "--Hidden".into()];
        assert_eq!(derive_start_minimized_from_args(Some(args)), Ok(false));
        assert_eq!(
            derive_start_minimized_from_args(Some(vec!["--hidden".into()])),
            Ok(true)
        );
        assert_eq!(derive_start_minimized_from_args(None), Ok(false));
    }

    #[test]
    fn reads_a_quoted_executable_after_an_empty_entry() {
        let file = "Exec=\r\n\u{feff}Exec=\"/папка/🚀 тест.AppImage\" --hidden\r\n";
        assert_eq!(
            parse_exec_path_from_desktop_file(file.into()),
            Ok(Some("/папка/🚀 тест.AppImage".into()))
        );
    }

    #[test]
    fn an_empty_recorded_path_preserves_disabled_autostart() {
        assert_eq!(
            should_reapply_app_image(Some("/new.AppImage".into()), Some(String::new())),
            Ok(false)
        );
    }
}
