use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver},
    },
    time::Duration,
};

use eframe::egui::{self, Ui};
use reqwest::{Client, Response, StatusCode};
use ring::digest::{Context, SHA256};
use semver::Version;
use serde::Deserialize;
use tempfile::NamedTempFile;
use tokio::{io::AsyncWriteExt, runtime::Handle};
use url::Url;

use super::installer;
use crate::ui::{DANGER, SECONDARY, semibold};

const OWNER: &str = "lorxray";
const REPOSITORY: &str = "backspace-revork";
const FEED: &str = "https://api.github.com/repos/lorxray/backspace-revork/releases?per_page=30";
const PORTABLE_PREFIX: &str = "Backspace-Native-";
const PORTABLE_SUFFIX: &str = "-portable-x64.exe";
const CHECKSUMS: &str = "SHA256SUMS.txt";
const MAX_PORTABLE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_CHECKSUMS_BYTES: u64 = 64 * 1024;

#[derive(Clone, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    size: u64,
    digest: Option<String>,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    prerelease: bool,
    draft: bool,
    assets: Vec<Asset>,
}

#[derive(Clone)]
struct Offer {
    version: Version,
    name: String,
    url: Url,
    size: u64,
    sha256: Option<String>,
    sums_url: Option<Url>,
}

pub(super) struct Downloaded {
    pub(super) file: NamedTempFile,
    pub(super) sha256: String,
    pub(super) version: Version,
}

enum Change {
    Available(Result<Option<Offer>, String>),
    Downloaded(Result<Downloaded, String>),
    InstallReady(Result<(), String>),
}

enum Stage {
    Idle,
    Checking,
    Available(Offer),
    Downloading(Offer, Arc<AtomicU64>),
    Downloaded(Downloaded),
    Installing,
}

pub(super) struct Updater {
    stage: Stage,
    events: Receiver<Change>,
    sender: mpsc::Sender<Change>,
    status: Option<String>,
    error: Option<String>,
}

impl Default for Updater {
    fn default() -> Self {
        let (sender, events) = mpsc::channel();
        Self {
            stage: Stage::Idle,
            events,
            sender,
            status: None,
            error: None,
        }
    }
}

impl Updater {
    pub(super) fn poll(&mut self) -> bool {
        while let Ok(change) = self.events.try_recv() {
            match change {
                Change::Available(Ok(Some(offer))) => self.stage = Stage::Available(offer),
                Change::Available(Ok(None)) => {
                    self.stage = Stage::Idle;
                    self.status = Some("Новых версий нативного клиента нет.".into());
                }
                Change::Available(Err(error)) => {
                    self.stage = Stage::Idle;
                    self.error = Some(error);
                }
                Change::Downloaded(Ok(file)) => self.stage = Stage::Downloaded(file),
                Change::Downloaded(Err(error)) => {
                    if let Stage::Downloading(offer, _) = &self.stage {
                        self.stage = Stage::Available(offer.clone());
                    }
                    self.error = Some(error);
                }
                Change::InstallReady(Ok(())) => return true,
                Change::InstallReady(Err(error)) => {
                    self.stage = Stage::Idle;
                    self.error = Some(error);
                }
            }
        }
        false
    }

    pub(super) fn render(&mut self, ui: &mut Ui, runtime: &Handle, in_voice: bool) {
        use egui::RichText;

        ui.label(RichText::new("Обновления").font(semibold(16.0)));
        ui.label(format!("Версия {}", env!("CARGO_PKG_VERSION")));
        let context = ui.ctx().clone();
        match &self.stage {
            Stage::Idle => {
                if ui.button("Проверить обновления").clicked() {
                    self.status = None;
                    self.error = None;
                    self.stage = Stage::Checking;
                    let sender = self.sender.clone();
                    runtime.spawn(async move {
                        let result = check().await;
                        let _ = sender.send(Change::Available(result));
                        context.request_repaint();
                    });
                }
            }
            Stage::Checking => {
                ui.spinner();
            }
            Stage::Available(offer) => {
                ui.label(format!("Доступна {}", offer.version));
                if ui.button("Загрузить обновление").clicked() {
                    let offer = offer.clone();
                    let progress = Arc::new(AtomicU64::default());
                    self.stage = Stage::Downloading(offer.clone(), progress.clone());
                    self.error = None;
                    let sender = self.sender.clone();
                    runtime.spawn(async move {
                        let result = download(offer, progress, &context).await;
                        let _ = sender.send(Change::Downloaded(result));
                        context.request_repaint();
                    });
                }
                if ui.button("Пропустить").clicked() {
                    self.stage = Stage::Idle;
                    self.error = None;
                }
            }
            Stage::Downloading(offer, progress) => {
                let fraction = progress.load(Ordering::Relaxed) as f32 / offer.size as f32;
                ui.add(egui::ProgressBar::new(fraction).show_percentage());
            }
            Stage::Downloaded(file) => {
                ui.label(format!("Версия {} готова к установке", file.version));
                let install =
                    ui.add_enabled(!in_voice, egui::Button::new("Установить и перезапустить"));
                if in_voice {
                    install
                        .clone()
                        .on_disabled_hover_text("Завершите звонок перед обновлением");
                }
                if install.clicked() {
                    let Stage::Downloaded(file) =
                        std::mem::replace(&mut self.stage, Stage::Installing)
                    else {
                        unreachable!();
                    };
                    let sender = self.sender.clone();
                    runtime.spawn_blocking(move || {
                        let result = installer::prepare(&file).map_err(|error| error.to_string());
                        let _ = sender.send(Change::InstallReady(result));
                        context.request_repaint();
                    });
                }
                if ui.button("Отложить").clicked() {
                    self.stage = Stage::Idle;
                    self.error = None;
                }
            }
            Stage::Installing => {
                ui.spinner();
                ui.label("Подготовка установки");
            }
        }
        if let Some(status) = &self.status {
            ui.label(RichText::new(status).color(SECONDARY));
        }
        if let Some(error) = &self.error {
            ui.label(RichText::new(error).color(DANGER));
        }
    }
}

fn client(timeout: Duration) -> Result<Client, String> {
    Client::builder()
        .user_agent(concat!("BackspaceNative/", env!("CARGO_PKG_VERSION")))
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            let url = attempt.url();
            if attempt.previous().len() >= 4
                || url.scheme() != "https"
                || !url.username().is_empty()
                || url.password().is_some()
                || url.port().is_some()
                || !matches!(
                    url.host_str(),
                    Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com")
                )
            {
                attempt.error("Unexpected update redirect")
            } else {
                attempt.follow()
            }
        }))
        .build()
        .map_err(|error| error.to_string())
}

async fn check() -> Result<Option<Offer>, String> {
    let current = Version::parse(env!("CARGO_PKG_VERSION")).map_err(|error| error.to_string())?;
    let response = client(Duration::from_secs(15))?
        .get(FEED)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|error| error.to_string())?;
    if response.status() == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let body = read_bounded(response, 4 * 1024 * 1024).await?;
    let releases = serde_json::from_slice::<Vec<Release>>(&body)
        .map_err(|error| format!("Не удалось прочитать список выпусков: {error}"))?;
    Ok(select_offer(&releases, &current))
}

fn asset_url(tag: &str, asset: &Asset) -> Option<Url> {
    if tag.is_empty()
        || tag.len() > 200
        || tag.contains(['/', '\\', '%'])
        || matches!(tag, "." | "..")
    {
        return None;
    }
    let mut expected = Url::parse("https://github.com").ok()?;
    expected.path_segments_mut().ok()?.extend([
        OWNER,
        REPOSITORY,
        "releases",
        "download",
        tag,
        &asset.name,
    ]);
    (asset.browser_download_url == expected.as_str()).then_some(expected)
}

fn select_offer(releases: &[Release], current: &Version) -> Option<Offer> {
    releases
        .iter()
        .filter(|release| !release.draft && !release.prerelease)
        .flat_map(|release| {
            release.assets.iter().filter_map(|asset| {
                let version = Version::parse(
                    asset
                        .name
                        .strip_prefix(PORTABLE_PREFIX)?
                        .strip_suffix(PORTABLE_SUFFIX)?,
                )
                .ok()?;
                if !version.pre.is_empty()
                    || !version.build.is_empty()
                    || version <= *current
                    || release
                        .assets
                        .iter()
                        .filter(|other| other.name == asset.name)
                        .count()
                        != 1
                    || !(512..=MAX_PORTABLE_BYTES).contains(&asset.size)
                {
                    return None;
                }
                let url = asset_url(&release.tag_name, asset)?;
                let checksum = match &asset.digest {
                    Some(digest) => Some(parse_hash(digest.strip_prefix("sha256:")?)?),
                    None => None,
                };
                let sums_url = release
                    .assets
                    .iter()
                    .find(|other| {
                        other.name == CHECKSUMS && (1..=MAX_CHECKSUMS_BYTES).contains(&other.size)
                    })
                    .and_then(|other| asset_url(&release.tag_name, other));
                if checksum.is_none() && sums_url.is_none() {
                    return None;
                }
                Some(Offer {
                    version,
                    name: asset.name.clone(),
                    url,
                    size: asset.size,
                    sha256: checksum,
                    sums_url,
                })
            })
        })
        .max_by(|a, b| a.version.cmp(&b.version))
}

pub(super) fn parse_hash(hash: &str) -> Option<String> {
    (hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| hash.to_ascii_lowercase())
}

fn hex_hash(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

fn checksum_line(sums: &[u8], filename: &str) -> Option<String> {
    let mut matches = std::str::from_utf8(sums).ok()?.lines().filter_map(|line| {
        let (hash, name) = line.split_once([' ', '\t'])?;
        (name.trim_start().trim_start_matches('*') == filename).then_some(hash)
    });
    let hash = parse_hash(matches.next()?)?;
    matches.next().is_none().then_some(hash)
}

async fn read_bounded(response: Response, max: u64) -> Result<Vec<u8>, String> {
    let mut response = response
        .error_for_status()
        .map_err(|error| error.to_string())?;
    if response.content_length().is_some_and(|size| size > max) {
        return Err("Ответ сервера обновлений слишком большой.".into());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| error.to_string())? {
        if (body.len() + chunk.len()) as u64 > max {
            return Err("Ответ сервера обновлений слишком большой.".into());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

async fn download(
    offer: Offer,
    progress: Arc<AtomicU64>,
    ctx: &egui::Context,
) -> Result<Downloaded, String> {
    let client = client(Duration::from_secs(600))?;
    let expected = match offer.sha256 {
        Some(sha256) => sha256,
        None => {
            let sums_url = offer.sums_url.ok_or("В выпуске отсутствует SHA-256.")?;
            let response = client
                .get(sums_url)
                .send()
                .await
                .map_err(|error| error.to_string())?;
            let sums = read_bounded(response, MAX_CHECKSUMS_BYTES).await?;
            checksum_line(&sums, &offer.name).ok_or("В выпуске отсутствует SHA-256 файла.")?
        }
    };
    let tmp = tempfile::Builder::new()
        .prefix("backspace-native-")
        .suffix(".exe")
        .tempfile()
        .map_err(|error| error.to_string())?;
    let mut output = tokio::fs::File::from_std(tmp.reopen().map_err(|error| error.to_string())?);
    let mut response = client
        .get(offer.url)
        .send()
        .await
        .and_then(Response::error_for_status)
        .map_err(|error| error.to_string())?;
    let mut done = 0;
    let mut digest = Context::new(&SHA256);
    while let Some(chunk) = response.chunk().await.map_err(|error| error.to_string())? {
        done += chunk.len() as u64;
        if done > offer.size {
            return Err("Размер обновления превышает размер файла в выпуске.".into());
        }
        digest.update(&chunk);
        output
            .write_all(&chunk)
            .await
            .map_err(|error| error.to_string())?;
        progress.store(done, Ordering::Relaxed);
        ctx.request_repaint();
    }
    if done != offer.size || hex_hash(digest.finish().as_ref()) != expected {
        return Err("Размер или SHA-256 обновления не совпадает с выпуском.".into());
    }
    output.sync_all().await.map_err(|error| error.to_string())?;
    verify_exe(tmp.path()).map_err(|error| error.to_string())?;
    Ok(Downloaded {
        file: tmp,
        sha256: expected,
        version: offer.version,
    })
}

pub(super) fn file_hash(path: &Path) -> io::Result<String> {
    let mut digest = Context::new(&SHA256);
    let mut file = File::open(path)?;
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            return Ok(hex_hash(digest.finish().as_ref()));
        }
        digest.update(&buffer[..count]);
    }
}

pub(super) fn verify_exe(path: &Path) -> io::Result<()> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Обновление не является EXE Windows x64",
        )
    };
    let mut file = File::open(path)?;
    let mut header = [0; 64];
    file.read_exact(&mut header)?;
    if &header[..2] != b"MZ" {
        return Err(invalid());
    }
    let offset = u32::from_le_bytes([header[60], header[61], header[62], header[63]]) as u64;
    if offset < 64 || file.metadata()?.len().saturating_sub(offset) < 26 {
        return Err(invalid());
    }
    file.seek(SeekFrom::Start(offset))?;
    let mut pe = [0; 26];
    file.read_exact(&mut pe)?;
    if &pe[..6] != b"PE\0\0\x64\x86" || &pe[24..26] != b"\x0b\x02" {
        return Err(invalid());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_new_native_asset_from_the_configured_release_is_selected() {
        let version = Version::new(1, 15, 2);
        let tag_name = String::from("desktop-v1.15.3-revork.1");
        let name = String::from("Backspace-Native-1.15.3-portable-x64.exe");
        let digest = "a".repeat(64);
        let correct = Asset {
            browser_download_url: format!(
                "https://github.com/{OWNER}/{REPOSITORY}/releases/download/{tag_name}/{name}"
            ),
            name,
            size: 2_000,
            digest: Some(format!("sha256:{digest}")),
        };
        let mut release = Release {
            tag_name,
            prerelease: false,
            draft: false,
            assets: vec![Asset {
                name: "Backspace-1.15.3-portable-x64.exe".into(),
                ..correct.clone()
            }],
        };
        assert!(select_offer(std::slice::from_ref(&release), &version).is_none());
        release.assets.push(correct.clone());
        assert_eq!(
            select_offer(std::slice::from_ref(&release), &version)
                .unwrap()
                .sha256,
            Some(digest)
        );
        release.assets[1].browser_download_url = "https://elsewhere.invalid/file.exe".into();
        assert!(select_offer(std::slice::from_ref(&release), &version).is_none());
        release.assets[1] = correct;
        release.draft = true;
        assert!(select_offer(&[release], &version).is_none());
    }

    #[test]
    fn checksums_use_the_exact_asset_name() {
        let hash = "a".repeat(64);
        let sums = format!("{hash}  old.exe\n{hash} *new.exe\r\n");
        assert_eq!(checksum_line(sums.as_bytes(), "new.exe"), Some(hash));
        assert!(checksum_line(sums.as_bytes(), "ew.exe").is_none());
        assert!(checksum_line(format!("{sums}{sums}").as_bytes(), "new.exe").is_none());
    }
}
