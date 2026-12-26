use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use windows::{
    Win32::{
        Foundation::{HLOCAL, LocalFree},
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    },
    core::PCWSTR,
};
use zeroize::{Zeroize, Zeroizing};

use crate::{api::Session, audio_devices::Selection};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Preferences {
    pub(crate) zoom: u16,
    pub(crate) language: crate::i18n::Language,
    pub(crate) seen_versions: std::collections::BTreeMap<String, String>,
    pub(crate) sidebar_width: u16,
    pub(crate) collapsed_categories: std::collections::BTreeSet<String>,
    pub(crate) compact: bool,
    pub(crate) members: bool,
    pub(crate) animate: bool,
    pub(crate) remember: bool,
    pub(crate) audio: Selection,
    pub(crate) sound_effects: u16,
    pub(crate) all_message_sounds: bool,
    pub(crate) start_minimized: bool,
    pub(crate) desktop: crate::desktop::Preferences,
    pub(crate) recent_voice_gifs: Vec<String>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            zoom: 100,
            language: Default::default(),
            seen_versions: Default::default(),
            sidebar_width: 312,
            collapsed_categories: Default::default(),
            compact: false,
            members: true,
            animate: true,
            remember: true,
            audio: Selection::default(),
            sound_effects: 100,
            all_message_sounds: false,
            start_minimized: false,
            desktop: crate::desktop::Preferences::default(),
            recent_voice_gifs: Vec::new(),
        }
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct SavedSession {
    pub(crate) origin: String,
    pub(crate) token: String,
}

impl Drop for SavedSession {
    fn drop(&mut self) {
        self.token.zeroize();
    }
}

pub(crate) struct Profile(Option<PathBuf>);

impl Profile {
    #[cfg(test)]
    pub(crate) fn fixture(root: &Path) -> Self {
        Self(Some(root.to_path_buf()))
    }

    pub(crate) fn current() -> Self {
        Self(if cfg!(test) {
            None
        } else {
            std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .map(|path| path.join("BackspaceNative"))
        })
    }

    fn path(&self, name: &str) -> Option<PathBuf> {
        self.0.as_ref().map(|root| root.join(name))
    }

    pub(crate) fn address(&self) -> String {
        self.path("server-url")
            .and_then(|path| fs::read_to_string(path).ok())
            .unwrap_or_default()
    }

    pub(crate) fn save_address(&self, address: &str) -> io::Result<()> {
        self.write("server-url", address.as_bytes())
    }

    pub(crate) fn preferences(&self) -> Preferences {
        let mut preferences: Preferences = self
            .path("settings.json")
            .and_then(|path| fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        preferences.sidebar_width = preferences.sidebar_width.clamp(280, 520);
        preferences.zoom = preferences.zoom.clamp(50, 250);
        preferences.sound_effects = preferences.sound_effects.min(200);
        preferences.audio.input_volume = preferences.audio.input_volume.min(200);
        preferences.recent_voice_gifs.truncate(9);
        preferences
    }

    pub(crate) fn save_preferences(&self, preferences: &Preferences) -> io::Result<()> {
        self.write("settings.json", &serde_json::to_vec(preferences)?)
    }

    pub(crate) fn session(&self) -> io::Result<Option<SavedSession>> {
        let Some(path) = self.path("session.dpapi") else {
            return Ok(None);
        };
        let protected = match fs::read(path) {
            Ok(bytes) if bytes.len() <= 32_768 => bytes,
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid session size",
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let bytes = crypt(&protected, false)?;
        Ok(Some(serde_json::from_slice(&bytes)?))
    }

    pub(crate) fn save_session(&self, session: &Session) -> io::Result<()> {
        if self.0.is_none() {
            return Ok(());
        }
        let saved = SavedSession {
            origin: session.origin.as_str().to_owned(),
            token: session.token.clone(),
        };
        let bytes = Zeroizing::new(serde_json::to_vec(&saved)?);
        self.write("session.dpapi", &crypt(&bytes, true)?)
    }

    pub(crate) fn forget_session(&self) -> io::Result<()> {
        if let Some(path) = self.path("session.dpapi")
            && let Err(error) = fs::remove_file(path)
            && error.kind() != io::ErrorKind::NotFound
        {
            return Err(error);
        }
        Ok(())
    }

    pub(crate) fn federation(&self) -> io::Result<Option<crate::federation::Cache>> {
        let Some(path) = self.path("federation.dpapi") else {
            return Ok(None);
        };
        let data = match fs::read(path) {
            Ok(data) if data.len() <= 256 * 1024 => data,
            Ok(_) => return Err(io::Error::other("invalid federation cache size")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let data = crypt(&data, false)?;
        Ok(Some(serde_json::from_slice(&data)?))
    }

    pub(crate) fn save_federation(&self, cache: &crate::federation::Cache) -> io::Result<()> {
        if self.0.is_none() {
            return Ok(());
        }
        let bytes = Zeroizing::new(serde_json::to_vec(cache)?);
        self.write("federation.dpapi", &crypt(&bytes, true)?)
    }

    pub(crate) fn forget_federation(&self) -> io::Result<()> {
        if let Some(path) = self.path("federation.dpapi")
            && let Err(error) = fs::remove_file(path)
            && error.kind() != io::ErrorKind::NotFound
        {
            return Err(error);
        }
        Ok(())
    }

    fn write(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let Some(root) = self.0.as_ref() else {
            return Ok(());
        };
        fs::create_dir_all(root)?;
        write_atomic(root, &root.join(name), bytes)
    }
}

fn write_atomic(root: &Path, path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut pending = tempfile::NamedTempFile::new_in(root)?;
    pending.write_all(bytes)?;
    pending.as_file().sync_all()?;
    pending.persist(path)?;
    Ok(())
}

fn crypt(bytes: &[u8], protect: bool) -> io::Result<Zeroizing<Vec<u8>>> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(bytes.len()).map_err(io::Error::other)?,
        pbData: bytes.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: DPAPI reads the live input blob and allocates a LocalFree-owned output.
    unsafe {
        if protect {
            CryptProtectData(
                &input,
                PCWSTR::null(),
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    }
    .map_err(io::Error::other)?;
    if output.pbData.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "missing DPAPI output",
        ));
    }
    // SAFETY: DPAPI returned cbData initialized bytes in a mutable allocation.
    let bytes = unsafe {
        let output_bytes = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let bytes = Zeroizing::new(output_bytes.to_vec());
        output_bytes.zeroize();
        let _ = LocalFree(Some(HLOCAL(output.pbData.cast())));
        bytes
    };
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_is_protected_and_can_be_forgotten() {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile(Some(directory.path().to_path_buf()));
        let session = Session {
            origin: url::Url::parse("https://backspace.example").unwrap(),
            token: "fixture-session-token".into(),
            user: serde_json::from_str(r#"{"id":"1","username":"test"}"#).unwrap(),
        };
        profile.save_session(&session).unwrap();
        let raw = fs::read(directory.path().join("session.dpapi")).unwrap();
        assert!(
            !raw.windows(session.token.len())
                .any(|bytes| bytes == session.token.as_bytes())
        );
        let restored = profile.session().unwrap().unwrap();
        assert_eq!(restored.origin, session.origin.as_str());
        assert_eq!(restored.token, session.token);
        profile.forget_session().unwrap();
        assert!(profile.session().unwrap().is_none());
    }
}
