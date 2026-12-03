use windows::{
    Win32::{
        Foundation::ERROR_FILE_NOT_FOUND,
        System::Registry::{
            HKEY, HKEY_CLASSES_ROOT, HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW,
        },
        UI::{
            Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify, ShellExecuteW},
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
    },
    core::{PCWSTR, w},
};

use super::{executable_command, reg_value};

const CAPABILITIES: PCWSTR = w!("Software\\BackspaceNative\\Capabilities");
const URL_ASSOC: PCWSTR = w!("Software\\BackspaceNative\\Capabilities\\URLAssociations");
const APPLICATION: PCWSTR = w!("Backspace Native");
const PROG_ID: PCWSTR = w!("Software\\Classes\\Backspace.Native.Url");
const APP_COMMAND: PCWSTR = w!("Software\\Classes\\Backspace.Native.Url\\shell\\open\\command");
const DEFAULT_COMMAND: PCWSTR = w!("Software\\Classes\\backspace\\shell\\open\\command");
const MERGED_COMMAND: PCWSTR = w!("backspace\\shell\\open\\command");
const REGISTERED_APPS: PCWSTR = w!("Software\\RegisteredApplications");

pub(super) fn registered() -> windows::core::Result<bool> {
    Ok(read(HKEY_CURRENT_USER, REGISTERED_APPS, APPLICATION)?
        .is_some_and(|value| value == wide("Software\\BackspaceNative\\Capabilities")))
}

fn read(root: HKEY, path: PCWSTR, name: PCWSTR) -> windows::core::Result<Option<Vec<u8>>> {
    let mut length = 0;
    // SAFETY: the output length pointer and NUL-terminated inputs are live.
    let result = unsafe {
        RegGetValueW(
            root,
            path,
            name,
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut length),
        )
    };
    if result == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    result.ok()?;
    if length > 128 * 1024 {
        return Ok(Some(Vec::new()));
    }
    let mut bytes = vec![0_u8; length as usize];
    // SAFETY: the output slice is at least the number of bytes reported to Windows in length.
    unsafe {
        RegGetValueW(
            root,
            path,
            name,
            RRF_RT_REG_SZ,
            None,
            Some(bytes.as_mut_ptr().cast()),
            Some(&mut length),
        )
    }
    .ok()?;
    bytes.truncate(length as usize);
    Ok(Some(bytes))
}

fn wide(value: &str) -> Vec<u8> {
    value
        .encode_utf16()
        .chain(std::iter::once(0))
        .flat_map(u16::to_le_bytes)
        .collect()
}

pub(super) fn set_enabled(enable: bool) -> Result<(), String> {
    let default = PCWSTR::null();
    let command = executable_command(" \"%1\"").map_err(|error| error.to_string())?;
    let old_command =
        read(HKEY_CURRENT_USER, APP_COMMAND, default).map_err(|error| error.to_string())?;
    let current_default =
        read(HKEY_CURRENT_USER, DEFAULT_COMMAND, default).map_err(|error| error.to_string())?;
    let owns_default = old_command
        .as_ref()
        .is_some_and(|old| current_default.as_ref() == Some(old));
    let active_default =
        read(HKEY_CLASSES_ROOT, MERGED_COMMAND, default).map_err(|error| error.to_string())?;
    if enable {
        for (path, name, value) in [
            (PROG_ID, default, wide("URL:Backspace Native")),
            (PROG_ID, w!("URL Protocol"), wide("")),
            (APP_COMMAND, default, command.clone()),
            (
                CAPABILITIES,
                w!("ApplicationName"),
                wide("Backspace Native"),
            ),
            (
                CAPABILITIES,
                w!("ApplicationDescription"),
                wide("Клиент Backspace на Rust"),
            ),
            (URL_ASSOC, w!("backspace"), wide("Backspace.Native.Url")),
            (
                REGISTERED_APPS,
                APPLICATION,
                wide("Software\\BackspaceNative\\Capabilities"),
            ),
        ] {
            reg_value(path, name, Some(&value))?;
        }
        // An installed Electron copy or another handler retains its default choice.
        if active_default.is_none() || owns_default {
            let handler = w!("Software\\Classes\\backspace");
            reg_value(handler, w!("URL Protocol"), Some(&wide("")))?;
            reg_value(DEFAULT_COMMAND, default, Some(&command))?;
        }
    } else {
        if owns_default {
            reg_value(DEFAULT_COMMAND, default, None)?;
        }
        if registered().map_err(|error| error.to_string())? {
            reg_value(REGISTERED_APPS, APPLICATION, None)?;
            reg_value(URL_ASSOC, w!("backspace"), None)?;
            reg_value(APP_COMMAND, default, None)?;
        }
    }
    // SAFETY: SHCNE_ASSOCCHANGED uses no item pointers and refreshes the shell's association cache.
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
    Ok(())
}

pub(super) fn open_settings() {
    // SAFETY: the operation opens a static Windows Settings URI with no input parameters.
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            w!("ms-settings:defaultapps?registeredAppUser=Backspace%20Native"),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}
