use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, Read},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{self, Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
        Storage::FileSystem::{
            FILE_ATTRIBUTE_REPARSE_POINT, MOVE_FILE_FLAGS, MoveFileExW, REPLACE_FILE_FLAGS,
            ReplaceFileW,
        },
        System::Threading::{
            CREATE_NO_WINDOW, OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
            PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, WaitForSingleObject,
        },
        UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW},
    },
    core::{PCWSTR, PWSTR, w},
};

use super::update::{Downloaded, file_hash, parse_hash, verify_exe};

const HELPER_ARG: &str = "--backspace-native-apply-update";
const DIRECTORY_PREFIX: &str = ".backspace-native-update-";
const HELPER: &str = "helper.exe";
const PAYLOAD: &str = "payload.exe";
const BACKUP: &str = "backup.exe";
const MANIFEST: &str = "install.json";
const READY: &str = "ready";
const CANCEL: &str = "cancel";
const SIZE_LIMIT: u64 = 128 * 1024;

#[derive(Deserialize, Serialize)]
struct Manifest {
    parent: u32,
    target_name: OsString,
    expected: String,
    original: String,
}

struct ProcessHandle(HANDLE);

impl Drop for ProcessHandle {
    fn drop(&mut self) {
        // SAFETY: this wrapper owns the handle returned by OpenProcess.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn other(message: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::other(message)
}

fn executable() -> io::Result<PathBuf> {
    std::env::current_exe()?.canonicalize()
}

fn detached(executable: &Path) -> Command {
    let mut command = Command::new(executable);
    command
        .creation_flags(CREATE_NO_WINDOW.0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(directory) = executable.parent() {
        command.current_dir(directory);
    }
    command
}

pub(super) fn prepare(download: &Downloaded) -> io::Result<()> {
    let executable = executable()?;
    let directory = executable
        .parent()
        .ok_or_else(|| other("Недоступна папка Backspace"))?;
    let target_name = executable
        .file_name()
        .ok_or_else(|| other("Недоступен путь Backspace"))?;
    let stage = tempfile::Builder::new()
        .prefix(DIRECTORY_PREFIX)
        .rand_bytes(14)
        .tempdir_in(directory)?;
    let helper = stage.path().join(HELPER);
    let payload = stage.path().join(PAYLOAD);
    fs::copy(&executable, &helper)?;
    fs::copy(download.file.path(), &payload)?;
    let result = Manifest {
        parent: process::id(),
        target_name: target_name.to_owned(),
        expected: download.sha256.clone(),
        original: file_hash(&executable)?,
    };
    fs::write(stage.path().join(MANIFEST), serde_json::to_vec(&result)?)?;
    let ready = stage.path().join(READY);
    let cancel = stage.path().join(CANCEL);
    let mut child = detached(&helper).arg(HELPER_ARG).spawn()?;
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if let Some(status) = child.try_wait()? {
            return Err(other(format!("Не удалось запустить установщик ({status})")));
        }
        if ready.is_file() {
            let _ = stage.keep();
            return Ok(());
        }
        if Instant::now() >= deadline {
            let _ = fs::write(cancel, []);
            let _ = child.kill();
            let _ = child.wait();
            return Err(other("Установщик не подтвердил готовность"));
        }
        thread::sleep(Duration::from_millis(40));
    }
}

pub(super) fn run() -> Option<i32> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(OsStr::new(HELPER_ARG)) {
        return None;
    }
    let result = if args.next().is_none() {
        executable().and_then(|exe| install(&exe))
    } else {
        Err(other("Недопустимый запуск установщика"))
    };
    Some(match result {
        Ok(()) => 0,
        Err(error) => {
            let text: Vec<u16> = format!("Не удалось обновить Backspace.\n{error}")
                .encode_utf16()
                .chain([0])
                .collect();
            // SAFETY: text and caption are NUL-terminated through the dialog call.
            unsafe {
                MessageBoxW(
                    None,
                    PCWSTR(text.as_ptr()),
                    w!("Backspace"),
                    MB_OK | MB_ICONERROR,
                );
            }
            1
        }
    })
}

fn install(helper: &Path) -> io::Result<()> {
    let stage = helper
        .parent()
        .ok_or_else(|| other("Папка установки не найдена"))?;
    let dest_dir = stage
        .parent()
        .ok_or_else(|| other("Папка приложения не найдена"))?;
    if helper.file_name() != Some(OsStr::new(HELPER))
        || stage
            .file_name()
            .and_then(OsStr::to_str)
            .and_then(|name| name.strip_prefix(DIRECTORY_PREFIX))
            .is_none_or(|random| {
                random.len() != 14 || !random.bytes().all(|byte| byte.is_ascii_alphanumeric())
            })
        || fs::symlink_metadata(stage)?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
    {
        return Err(other("Недопустимый путь установщика"));
    }
    let bytes = read_manifest(&stage.join(MANIFEST))?;
    let manifest: Manifest = serde_json::from_slice(&bytes)?;
    if parse_hash(&manifest.expected).as_deref() != Some(&manifest.expected)
        || parse_hash(&manifest.original).as_deref() != Some(&manifest.original)
        || !valid_target_name(&manifest.target_name)
    {
        return Err(other("Недопустимые параметры обновления"));
    }

    let target = dest_dir.join(&manifest.target_name);
    let payload = stage.join(PAYLOAD);
    let backup = stage.join(BACKUP);
    if !regular(&target)? || !regular(&payload)? || fs::symlink_metadata(&backup).is_ok() {
        return Err(other("Ожидались обычные файлы программы и обновления"));
    }
    let process = open_parent(manifest.parent, &target)?;
    if file_hash(helper)? != manifest.original || file_hash(&target)? != manifest.original {
        return Err(other("Запущенный Backspace отличается от ожидаемой версии"));
    }
    verify_exe(&payload)?;
    if file_hash(&payload)? != manifest.expected {
        return Err(other("Изменился SHA-256 загруженного обновления"));
    }

    let cancel = stage.join(CANCEL);
    if cancel.exists() {
        return Err(other("Установка отменена"));
    }
    fs::write(stage.join(READY), [])?;
    wait_for_parent(&process, &cancel)?;
    if cancel.exists()
        || file_hash(&target)? != manifest.original
        || file_hash(&payload)? != manifest.expected
    {
        return Err(other("Установка отменена или файлы обновления изменились"));
    }
    let update = replace(&target, &payload, Some(&backup))
        .and_then(|()| launch_installed(&target, &manifest.expected));
    if let Err(error) = update {
        match restore_original(&target, &backup, &manifest) {
            Ok(()) => {
                let _ = detached(&target).spawn();
                return Err(error);
            }
            Err(rollback) => {
                return Err(other(format!(
                    "{error}\nВосстановление не удалось: {rollback}"
                )));
            }
        }
    }
    Ok(())
}

fn restore_original(target: &Path, backup: &Path, manifest: &Manifest) -> io::Result<()> {
    let current = match file_hash(target) {
        Ok(hash) if hash == manifest.original => return Ok(()),
        Ok(hash) if hash == manifest.expected => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error),
        Ok(_) => return Err(other("EXE уже заменён другим процессом")),
    };
    if !regular(backup)? || file_hash(backup)? != manifest.original {
        return Err(other("Не найден исходный EXE для восстановления"));
    }
    if current && let Err(error) = replace(target, backup, None) {
        // ReplaceFileW can move the running path before reporting a failure.
        // In that case the backup still has its original name.
        if target.try_exists()? {
            return Err(error);
        }
    }
    if !target.try_exists()? {
        let target = wide_path(target);
        let backup = wide_path(backup);
        // SAFETY: both paths live through MoveFileExW. Zero flags preserve any
        // target that appeared since the preceding existence check.
        unsafe {
            MoveFileExW(
                PCWSTR(backup.as_ptr()),
                PCWSTR(target.as_ptr()),
                MOVE_FILE_FLAGS::default(),
            )
        }
        .map_err(other)?;
    }
    if file_hash(target)? != manifest.original {
        return Err(other("Не удалось восстановить исходный EXE"));
    }
    Ok(())
}

fn read_manifest(path: &Path) -> io::Result<Vec<u8>> {
    if !regular(path)? {
        return Err(other("Недопустимый файл параметров обновления"));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(SIZE_LIMIT + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > SIZE_LIMIT {
        return Err(other("Недопустимый размер файла параметров обновления"));
    }
    Ok(bytes)
}

fn valid_target_name(name: &OsStr) -> bool {
    let path = Path::new(name);
    path.file_name() == Some(name)
        && path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        && !name.encode_wide().any(|ch| matches!(ch, 0 | 58))
}

fn regular(path: &Path) -> io::Result<bool> {
    let metadata = fs::symlink_metadata(path)?;
    Ok(metadata.is_file() && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0)
}

fn open_parent(pid: u32, target: &Path) -> io::Result<ProcessHandle> {
    // SAFETY: the PID is supplied in the manifest and the handle is noninheritable.
    let handle = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            false,
            pid,
        )
    }
    .map(ProcessHandle)
    .map_err(other)?;
    let mut name = vec![0_u16; 32_768];
    let mut length = name.len() as u32;
    // SAFETY: the buffer capacity matches length, the process handle remains open.
    unsafe {
        QueryFullProcessImageNameW(
            handle.0,
            PROCESS_NAME_FORMAT(0),
            PWSTR(name.as_mut_ptr()),
            &mut length,
        )
    }
    .map_err(other)?;
    let executable = PathBuf::from(OsString::from_wide(&name[..length as usize])).canonicalize()?;
    if executable != target.canonicalize()? {
        return Err(other(
            "Установщик должен быть запущен обновляемым приложением",
        ));
    }
    Ok(handle)
}

fn wait_for_parent(handle: &ProcessHandle, cancel: &Path) -> io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        // SAFETY: the valid handle is kept open by its owner throughout the wait.
        match unsafe { WaitForSingleObject(handle.0, 100) } {
            WAIT_OBJECT_0 => return Ok(()),
            WAIT_TIMEOUT if !cancel.exists() && Instant::now() < deadline => {}
            _ => return Err(other("Backspace не завершился для установки обновления")),
        }
    }
}

fn replace(destination: &Path, replacement: &Path, backup: Option<&Path>) -> io::Result<()> {
    let destination = wide_path(destination);
    let replacement = wide_path(replacement);
    let backup = backup.map(wide_path);
    // SAFETY: all filenames are NUL-terminated on the same volume and live through ReplaceFileW.
    unsafe {
        ReplaceFileW(
            PCWSTR(destination.as_ptr()),
            PCWSTR(replacement.as_ptr()),
            backup
                .as_ref()
                .map_or_else(PCWSTR::null, |name| PCWSTR(name.as_ptr())),
            REPLACE_FILE_FLAGS::default(),
            None,
            None,
        )
    }
    .map_err(other)
}

fn wide_path(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn launch_installed(executable: &Path, expected: &str) -> io::Result<()> {
    if file_hash(executable)? != expected {
        return Err(other(
            "SHA-256 установленного файла не совпадает с выпуском",
        ));
    }
    let mut app = detached(executable).spawn()?;
    check_started(&mut app)
}

fn check_started(app: &mut Child) -> io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if let Some(status) = app.try_wait()? {
            return Err(other(format!(
                "Установленный Backspace завершился ({status})"
            )));
        }
        thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacement_only_accepts_a_filename() {
        assert!(valid_target_name(OsStr::new("Мой Backspace.exe")));
        assert!(!valid_target_name(OsStr::new("C:\\Windows\\cmd.exe")));
        assert!(!valid_target_name(OsStr::new("..\\outside.exe")));
        assert!(!valid_target_name(OsStr::new("payload.exe:stream.exe")));
        assert!(!valid_target_name(OsStr::new("backspace.zip")));
    }

    #[test]
    fn rollback_restores_target_and_recovers_a_missing_path() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let original = directory.path().join("Backspace.exe");
        let new = directory.path().join("Downloaded.exe");
        let backup = directory.path().join("Backup.exe");
        fs::write(&original, b"original")?;
        fs::write(&new, b"replacement")?;
        let manifest = Manifest {
            parent: 0,
            target_name: OsString::from("Backspace.exe"),
            expected: file_hash(&new)?,
            original: file_hash(&original)?,
        };
        replace(&original, &new, Some(&backup))?;
        assert_eq!(file_hash(&original)?, manifest.expected);
        restore_original(&original, &backup, &manifest)?;
        assert_eq!(file_hash(&original)?, manifest.original);
        fs::rename(&original, &backup)?;
        restore_original(&original, &backup, &manifest)?;
        assert_eq!(file_hash(&original)?, manifest.original);
        Ok(())
    }
}
