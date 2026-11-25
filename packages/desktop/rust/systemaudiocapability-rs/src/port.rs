//! The Rust port of `src/systemAudioCapability.ts`.

#![forbid(unsafe_code)]

fn parse_version(version: &str) -> Option<[f64; 3]> {
    // ECMAScript trims the BOM and preserves NEL. Only ASCII digits match \d.
    let mut text = version
        .trim_start_matches(|c: char| (c.is_whitespace() && c != '\u{0085}') || c == '\u{feff}');
    let mut version = [0.0; 3];
    for (index, component) in version.iter_mut().enumerate() {
        let digits = text.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return (index > 0).then_some(version);
        }
        *component = text[..digits].parse().ok()?;
        let Some(remaining) = text[digits..].strip_prefix('.') else {
            break;
        };
        text = remaining;
    }
    Some(version)
}

/// Port of `ownAudioInSystemAudio` (`src/systemAudioCapability.ts:31`).
pub fn own_audio_in_system_audio(
    platform: serde_json::Value,
    system_version: String,
) -> Result<String, String> {
    let platform = platform.as_str();
    if platform == Some("linux") {
        return Ok("included".into());
    }
    let Some([major, minor, build]) = parse_version(&system_version) else {
        return Ok("unknown".into());
    };
    let status = match platform {
        Some("win32") if build >= 22_000.0 => "excluded",
        Some("win32") if build != 0.0 => "included",
        Some("darwin") if major > 14.0 || (major == 14.0 && minor >= 2.0) => "excluded",
        Some("darwin") if major >= 13.0 => "included",
        Some("darwin") => "unavailable",
        _ => "unknown",
    };
    Ok(status.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_windows_build_and_allows_a_release_suffix() {
        let platform = serde_json::Value::from("win32");
        assert_eq!(
            own_audio_in_system_audio(platform.clone(), "\u{feff} 10.0.22000-beta".into()),
            Ok("excluded".into())
        );
        assert_eq!(
            own_audio_in_system_audio(platform.clone(), "10.0.21999".into()),
            Ok("included".into())
        );
        assert_eq!(
            own_audio_in_system_audio(platform, "10..22000".into()),
            Ok("unknown".into())
        );
    }
}
