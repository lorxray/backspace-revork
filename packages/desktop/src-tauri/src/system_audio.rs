#[path = "../../rust/systemaudiocapability-rs/src/port.rs"]
mod capability;

/// WebView2 decides whether to honor the request for the actual capture.
pub(crate) fn windows_own_playback_exclusion_is_possible() -> bool {
    let version = windows_version::OsVersion::current();
    let version = format!("{}.{}.{}", version.major, version.minor, version.build);
    !matches!(
        capability::own_audio_in_system_audio("win32".into(), version).as_deref(),
        Ok("included")
    )
}
