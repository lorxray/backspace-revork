use crate::i18n::t;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use eframe::egui::{self, Frame, Label, ProgressBar, RichText, Ui};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use reqwest::{Method, RequestBuilder, Response};
use serde::Deserialize;
use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncSeekExt, SeekFrom},
    sync::{Semaphore, oneshot},
};
use url::Url;

use crate::{
    App, ChatKind, Update,
    api::{Api, Attachment, Session, checked_response, limited_body},
    ui::{DANGER, SECONDARY},
};

const CHUNK_SIZE: u64 = 5 * 1024 * 1024;
const MAX_FILES: usize = 10;

pub(crate) type Destination = (ChatKind, String);

pub(crate) struct Drafts {
    files: HashMap<Destination, Vec<StagedFile>>,
    next_id: u64,
    requests: Arc<Semaphore>,
    picker_request: Option<Destination>,
    picker_open: bool,
}

impl Default for Drafts {
    fn default() -> Self {
        Self {
            files: HashMap::new(),
            next_id: 0,
            requests: Arc::new(Semaphore::new(3)),
            picker_request: None,
            picker_open: false,
        }
    }
}

struct StagedFile {
    id: u64,
    source: SourceFile,
    state: Transfer,
}

#[derive(Clone)]
pub(crate) struct SourceFile {
    path: PathBuf,
    _scratch: Option<Arc<tempfile::TempDir>>,
}

impl From<PathBuf> for SourceFile {
    fn from(path: PathBuf) -> Self {
        Self {
            path,
            _scratch: None,
        }
    }
}

enum Transfer {
    Uploading {
        _abort: oneshot::Sender<()>,
        progress: Arc<AtomicU8>,
    },
    Ready(String),
    Failed(String),
}

pub(crate) enum Event {
    Picked {
        destination: Destination,
        result: Result<Vec<SourceFile>, String>,
    },
    Uploaded {
        destination: Destination,
        local_id: u64,
        result: Result<String, String>,
    },
}

impl App {
    fn attachment_destination(&self) -> Option<Destination> {
        Some((self.chat_kind, self.selected_channel.clone()?))
    }

    fn attachment_files(&self) -> &[StagedFile] {
        self.attachment_destination()
            .and_then(|key| self.attachments.files.get(&key))
            .map_or(&[], Vec::as_slice)
    }

    pub(crate) fn has_staged_attachments(&self) -> bool {
        !self.attachment_files().is_empty()
    }

    pub(crate) fn ready_attachment_ids(&self) -> Vec<String> {
        self.attachment_files()
            .iter()
            .filter_map(|file| match &file.state {
                Transfer::Ready(id) => Some(id.clone()),
                _ => None,
            })
            .collect()
    }

    pub(crate) fn can_send_attachments(&self) -> bool {
        self.attachment_files()
            .iter()
            .all(|file| matches!(file.state, Transfer::Ready(_)))
    }

    pub(crate) fn remove_sent_attachments(
        &mut self,
        kind: ChatKind,
        channel: &str,
        ids: &[String],
    ) {
        let destination = (kind, channel.to_owned());
        if let Some(files) = self.attachments.files.get_mut(&destination) {
            files.retain(|file| !matches!(&file.state, Transfer::Ready(id) if ids.contains(id)));
            if files.is_empty() {
                self.attachments.files.remove(&destination);
            }
        }
    }

    pub(crate) fn can_attach_files(&self) -> bool {
        if self.chat_session().is_none() || self.sending || self.selected_channel.is_none() {
            return false;
        }
        self.chat_kind == ChatKind::Direct
            || self
                .channels
                .iter()
                .find(|channel| Some(channel.id.as_str()) == self.selected_channel.as_deref())
                .and_then(|channel| channel.my_permissions.as_deref())
                .and_then(|permissions| permissions.parse::<u64>().ok())
                .is_none_or(|permissions| permissions & ((1 << 12) | 1) != 0)
    }

    pub(crate) fn request_attachment_picker(&mut self) {
        if self.can_attach_files() && !self.attachments.picker_open {
            self.attachments.picker_request = self.attachment_destination();
        }
    }

    pub(crate) fn paste_attachment(&mut self) {
        if !self.can_attach_files() || self.attachments.picker_open {
            return;
        }
        let Some(destination) = self.attachment_destination() else {
            return;
        };
        self.attachments.picker_open = true;
        self.launch(async move {
            let result = tokio::task::spawn_blocking(files_from_clipboard)
                .await
                .unwrap_or_else(|_| Err("Не удалось прочитать буфер обмена.".into()));
            Update::Attachment(Event::Picked {
                destination,
                result,
            })
        });
    }

    pub(crate) fn launch_attachment_picker(&mut self, frame: &eframe::Frame) {
        let Some(destination) = self.attachments.picker_request.take() else {
            return;
        };
        let owner = frame
            .window_handle()
            .ok()
            .and_then(|window| match window.as_raw() {
                RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
                _ => None,
            });
        self.attachments.picker_open = true;
        self.launch(async move {
            let result = tokio::task::spawn_blocking(move || select_files(owner))
                .await
                .unwrap_or_else(|_| Err("Не удалось открыть выбор файлов.".into()))
                .map(|paths| paths.into_iter().map(SourceFile::from).collect());
            Update::Attachment(Event::Picked {
                destination,
                result,
            })
        });
    }

    pub(crate) fn attach_paths(&mut self, paths: Vec<PathBuf>) {
        if !self.can_attach_files() {
            return;
        }
        if let Some(destination) = self.attachment_destination() {
            self.attach_to(
                destination,
                paths.into_iter().map(SourceFile::from).collect(),
            );
        }
    }

    fn attach_to(&mut self, destination: Destination, sources: Vec<SourceFile>) {
        let Some(session) = self.session_for_space(&destination.1).cloned() else {
            return;
        };
        for source in sources {
            let files = self
                .attachments
                .files
                .entry(destination.clone())
                .or_default();
            if files.iter().any(|file| file.source.path == source.path) {
                continue;
            }
            if files.len() == MAX_FILES {
                self.status = Some(format!(
                    "В одном сообщении можно прикрепить до {MAX_FILES} файлов."
                ));
                break;
            }
            let id = self.attachments.next_id;
            self.attachments.next_id = id.wrapping_add(1);
            let state =
                self.start_attachment(session.clone(), destination.clone(), id, source.clone());
            self.attachments
                .files
                .entry(destination.clone())
                .or_default()
                .push(StagedFile { id, source, state });
        }
    }

    fn retry_attachment(&mut self, id: u64) {
        if !self.can_attach_files() {
            return;
        }
        let (Some(session), Some(destination)) =
            (self.chat_session().cloned(), self.attachment_destination())
        else {
            return;
        };
        let Some(source) = self.attachment_files().iter().find_map(|file| {
            (file.id == id && matches!(file.state, Transfer::Failed(_)))
                .then(|| file.source.clone())
        }) else {
            return;
        };
        let state = self.start_attachment(session, destination.clone(), id, source);
        if let Some(file) = self
            .attachments
            .files
            .get_mut(&destination)
            .and_then(|files| files.iter_mut().find(|file| file.id == id))
        {
            file.state = state;
        }
    }

    fn start_attachment(
        &self,
        session: Session,
        destination: Destination,
        local_id: u64,
        source: SourceFile,
    ) -> Transfer {
        let (abort, cancelled) = oneshot::channel();
        let progress = Arc::new(AtomicU8::new(0));
        let report = Arc::clone(&progress);
        let ctx = self.repaint.clone();
        let api = self.api.clone();
        let requests = Arc::clone(&self.attachments.requests);
        self.launch(async move {
            let result = match requests.acquire().await {
                Ok(_request) => {
                    api.upload_attachment(&session, &source.path, cancelled, |percent| {
                        report.store(percent, Ordering::Relaxed);
                        ctx.request_repaint();
                    })
                    .await
                }
                Err(_) => Err("Загрузка отменена.".into()),
            };
            Update::Attachment(Event::Uploaded {
                destination,
                local_id,
                result,
            })
        });
        Transfer::Uploading {
            _abort: abort,
            progress,
        }
    }

    fn remove_attachment(&mut self, id: u64) {
        let Some(destination) = self.attachment_destination() else {
            return;
        };
        self.remove_staged(&destination, id);
    }

    fn remove_staged(&mut self, destination: &Destination, id: u64) {
        if let Some(files) = self.attachments.files.get_mut(destination) {
            files.retain(|file| file.id != id);
            if files.is_empty() {
                self.attachments.files.remove(destination);
            }
        }
    }

    pub(crate) fn apply_attachment(&mut self, event: Event) {
        match event {
            Event::Picked {
                destination,
                result,
            } => {
                self.attachments.picker_open = false;
                match result {
                    Ok(paths) => self.attach_to(destination, paths),
                    Err(error) => self.status = Some(error),
                }
            }
            Event::Uploaded {
                destination,
                local_id,
                result,
            } => {
                if let Some(file) = self
                    .attachments
                    .files
                    .get_mut(&destination)
                    .and_then(|files| files.iter_mut().find(|file| file.id == local_id))
                {
                    file.state = match result {
                        Ok(id) => Transfer::Ready(id),
                        Err(error) => Transfer::Failed(error),
                    };
                }
            }
        }
    }
}

impl Api {
    async fn upload_attachment(
        &self,
        session: &Session,
        path: &Path,
        cancelled: oneshot::Receiver<()>,
        progress: impl Fn(u8) + Send,
    ) -> Result<String, String> {
        self.upload_file(session, path, cancelled, progress)
            .await
            .map(|file| file.id)
    }

    pub(crate) async fn upload_file(
        &self,
        session: &Session,
        path: &Path,
        mut cancelled: oneshot::Receiver<()>,
        progress: impl Fn(u8) + Send,
    ) -> Result<Uploaded, String> {
        let local_error = |_| "Не удалось прочитать файл. Проверьте, что он доступен.".to_owned();
        let mut file = File::open(path).await.map_err(local_error)?;
        let metadata = file.metadata().await.map_err(local_error)?;
        if !metadata.is_file() {
            return Err("Для вложения выберите файл, а не папку.".into());
        }
        let name = path
            .file_name()
            .ok_or("Не удалось определить имя файла.")?
            .to_string_lossy();
        let length = metadata.len();
        let create = self
            .tus_request(session, Method::POST, None)?
            .header("Upload-Length", length)
            .header(
                "Upload-Metadata",
                format!("filename {}", STANDARD.encode(name.as_bytes())),
            )
            .header(reqwest::header::CONTENT_LENGTH, 0);
        let response = tokio::select! {
            biased;
            _ = &mut cancelled => return Err("Загрузка отменена.".into()),
            result = checked_response(create) => result.map_err(upload_error)?,
        };
        if length == 0 {
            return finish_upload(response).await;
        }
        let id = response
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|location| location.to_str().ok())
            .and_then(|location| upload_id(&session.origin, location))
            .ok_or("Сервер вернул неверный адрес загрузки.")?;
        drop(response);
        let result = tokio::select! {
            biased;
            _ = &mut cancelled => Err("Загрузка отменена.".into()),
            result = self.upload_chunks(session, &id, &mut file, length, progress) => result,
        };
        if result.is_err()
            && let Ok(remove) = self.tus_request(session, Method::DELETE, Some(&id))
        {
            let _ = remove.timeout(Duration::from_secs(3)).send().await;
        }
        result
    }

    async fn upload_chunks(
        &self,
        session: &Session,
        id: &str,
        file: &mut File,
        length: u64,
        progress: impl Fn(u8),
    ) -> Result<Uploaded, String> {
        let mut offset = 0;
        let mut retries = 0;
        while offset < length {
            let next_offset = offset + (length - offset).min(CHUNK_SIZE);
            let mut chunk = vec![0_u8; (next_offset - offset) as usize];
            file.read_exact(&mut chunk)
                .await
                .map_err(|_| "Файл изменился или стал недоступен во время загрузки.".to_owned())?;
            let request = self
                .tus_request(session, Method::PATCH, Some(id))?
                .header("Upload-Offset", offset)
                .header(
                    reqwest::header::CONTENT_TYPE,
                    "application/offset+octet-stream",
                )
                .timeout(Duration::from_secs(90))
                .body(chunk);
            match checked_response(request).await {
                Ok(response) => {
                    if upload_offset(&response) != Some(next_offset) {
                        return Err("Сервер подтвердил неверный размер загруженных данных.".into());
                    }
                    offset = next_offset;
                    retries = 0;
                    progress(((u128::from(offset) * 100) / u128::from(length)) as u8);
                    if offset == length {
                        return finish_upload(response).await;
                    }
                }
                Err(error) if resumable(&error) && retries < 2 => {
                    retries += 1;
                    tokio::time::sleep(Duration::from_millis(500 * retries)).await;
                    let head = self.tus_request(session, Method::HEAD, Some(id))?;
                    let remote = checked_response(head)
                        .await
                        .map_err(|_| upload_error(error))?;
                    offset = upload_offset(&remote)
                        .filter(|offset| *offset < length)
                        .ok_or("Сервер не подтвердил состояние загрузки.")?;
                    file.seek(SeekFrom::Start(offset))
                        .await
                        .map_err(|_| "Не удалось продолжить чтение файла.".to_owned())?;
                }
                Err(error) => return Err(upload_error(error)),
            }
        }
        Err("Сервер не вернул вложение после загрузки.".into())
    }

    fn tus_request(
        &self,
        session: &Session,
        method: Method,
        id: Option<&str>,
    ) -> Result<RequestBuilder, String> {
        self.authorized(session, method, ["api", "files"].into_iter().chain(id))
            .map(|request| request.header("Tus-Resumable", "1.0.0"))
            .map_err(upload_error)
    }
}

fn resumable(error: &crate::api::ApiError) -> bool {
    use crate::api::ApiError;
    matches!(
        error,
        ApiError::Network(_)
            | ApiError::Rejected {
                status: 409 | 500..=599,
                ..
            }
    )
}

fn upload_error(error: crate::api::ApiError) -> String {
    use crate::api::ApiError;
    match error {
        ApiError::Rejected { status: 413, .. } => "Файл превышает лимит загрузки сервера.".into(),
        ApiError::Rejected { status: 429, .. } => {
            "Слишком много загрузок. Попробуйте позже.".into()
        }
        _ => error.to_string(),
    }
}

fn upload_offset(response: &Response) -> Option<u64> {
    response
        .headers()
        .get("Upload-Offset")?
        .to_str()
        .ok()?
        .parse()
        .ok()
}

fn upload_id(origin: &Url, location: &str) -> Option<String> {
    let url = origin.join("/api/files/").ok()?.join(location).ok()?;
    if url.origin() != origin.origin()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let id = url.path().strip_prefix("/api/files/")?;
    (!id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')))
    .then(|| id.to_owned())
}

#[derive(Deserialize)]
pub(crate) struct Uploaded {
    id: String,
    pub(crate) filename: Option<String>,
}

async fn finish_upload(response: Response) -> Result<Uploaded, String> {
    let bytes = limited_body(response, 16 * 1024)
        .await
        .map_err(upload_error)?;
    let file: Uploaded = serde_json::from_slice(&bytes)
        .map_err(|_| "Сервер не вернул идентификатор вложения.".to_owned())?;
    if file.id.is_empty() || file.id.len() > 128 {
        return Err("Сервер вернул неверный идентификатор вложения.".into());
    }
    Ok(file)
}

pub(crate) fn indicator(ui: &mut Ui, app: &mut App) {
    use crate::ui_style::{self, Icon};
    let button = ui_style::icon_button(ui, Icon::Transfers, "Передача файлов", [32.0, 32.0], true);
    if !app.attachments.files.is_empty() {
        ui.painter().circle_filled(
            button.rect.right_top() + egui::vec2(-4.0, 4.0),
            3.0,
            crate::ui::ACCENT,
        );
    }
    let mut remove = None;
    let mut retry = None;
    egui::Popup::menu(&button)
        .width(300.0)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_width(300.0);
            ui.label(RichText::new("Передача файлов").font(crate::ui::semibold(15.0)));
            if app.attachments.files.is_empty() {
                ui.weak("Нет активных передач");
            }
            egui::ScrollArea::vertical()
                .max_height(ui.ctx().content_rect().height() * 0.5)
                .show(ui, |ui| {
                    for (dest, files) in &app.attachments.files {
                        let current = app.chat_kind == dest.0
                            && app.selected_channel.as_ref() == Some(&dest.1);
                        for file in files {
                            ui.push_id(file.id, |ui| {
                                ui_style::rule(ui);
                                let name = file
                                    .source
                                    .path
                                    .file_name()
                                    .unwrap_or_default()
                                    .to_string_lossy();
                                ui.horizontal(|ui| {
                                    ui.add_sized(
                                        [245.0, 22.0],
                                        Label::new(name.as_ref()).truncate(),
                                    )
                                    .on_hover_text(name.as_ref());
                                    if ui_style::icon_button(
                                        ui,
                                        Icon::Close,
                                        "Убрать вложение",
                                        [24.0, 24.0],
                                        !app.sending,
                                    )
                                    .clicked()
                                    {
                                        remove = Some((dest.clone(), file.id));
                                    }
                                });
                                match &file.state {
                                    Transfer::Uploading { progress, .. } => {
                                        ui.add(
                                            ProgressBar::new(
                                                f32::from(progress.load(Ordering::Relaxed)) / 100.0,
                                            )
                                            .show_percentage(),
                                        );
                                    }
                                    Transfer::Ready(_) => {
                                        ui.weak(if current {
                                            "Готово к отправке"
                                        } else {
                                            "В черновике другого чата"
                                        });
                                    }
                                    Transfer::Failed(reason) => {
                                        ui.colored_label(DANGER, reason);
                                        if current && ui.button(t("common.actions.retry")).clicked()
                                        {
                                            retry = Some(file.id);
                                        }
                                    }
                                }
                            });
                        }
                    }
                });
        });
    if let Some((dest, id)) = remove {
        app.remove_staged(&dest, id);
    }
    if let Some(id) = retry {
        app.retry_attachment(id);
    }
}

pub(crate) fn stage(ui: &mut Ui, app: &mut App) {
    let paths: Vec<_> = ui.input_mut(|input| {
        std::mem::take(&mut input.raw.dropped_files)
            .into_iter()
            .filter_map(|file| file.path)
            .collect()
    });
    if !paths.is_empty() {
        app.attach_paths(paths);
    }
    if !app.has_staged_attachments() {
        return;
    }

    let mut remove = None;
    let mut retry = None;
    Frame::NONE
        .inner_margin(egui::Margin::symmetric(12, 4))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for file in app.attachment_files() {
                    Frame::group(ui.style()).show(ui, |ui| {
                        let name = file.source.path.file_name().map_or_else(
                            || t("search.filters.has.file").into(),
                            |name| name.to_string_lossy(),
                        );
                        ui.horizontal(|ui| {
                            ui.add_sized(
                                [116.0, 20.0],
                                Label::new(RichText::new(name.as_ref()).size(12.0)).truncate(),
                            )
                            .on_hover_text(name.as_ref());
                            if ui
                                .add_enabled(!app.sending, egui::Button::new("×").small())
                                .on_hover_text("Убрать вложение")
                                .clicked()
                            {
                                remove = Some(file.id);
                            }
                        });
                        match &file.state {
                            Transfer::Ready(_) => {
                                ui.label(
                                    RichText::new("Готово к отправке")
                                        .size(11.0)
                                        .color(SECONDARY),
                                );
                            }
                            Transfer::Uploading { progress, .. } => {
                                ui.add(
                                    ProgressBar::new(
                                        f32::from(progress.load(Ordering::Relaxed)) / 100.0,
                                    )
                                    .desired_width(128.0)
                                    .show_percentage(),
                                );
                            }
                            Transfer::Failed(error) => {
                                if ui
                                    .add_enabled(
                                        !app.sending,
                                        egui::Button::new(
                                            RichText::new(t("common.actions.retry")).color(DANGER),
                                        )
                                        .small(),
                                    )
                                    .on_hover_text(error)
                                    .clicked()
                                {
                                    retry = Some(file.id);
                                }
                            }
                        }
                    });
                }
            });
        });
    if let Some(id) = remove {
        app.remove_attachment(id);
    }
    if let Some(id) = retry {
        app.retry_attachment(id);
    }
}

pub(crate) fn show(ui: &mut Ui, app: &App, attachment: &Attachment) {
    let Some(origin) = app.chat_session().map(|session| &session.origin) else {
        return;
    };
    let Some(filename) = attachment.filename.as_deref() else {
        ui.label(RichText::new("Вложение недоступно").color(SECONDARY));
        return;
    };
    let Some(url) = crate::ui_assets::upload_url(origin, filename) else {
        ui.label(RichText::new("Вложение недоступно").color(SECONDARY));
        return;
    };
    let media = attachment.mimetype.as_deref().unwrap_or_default();
    let preview = attachment
        .thumbnail_filename
        .as_deref()
        .and_then(|reference| crate::ui_assets::upload_url(origin, reference));
    if media.eq_ignore_ascii_case("image/gif") {
        crate::ui_gifs::chat_picture(ui, app, &url);
    } else if let Some(preview) = preview.as_ref() {
        crate::ui_gifs::chat_picture_link(ui, app, preview, &url);
    } else if matches!(media, "image/png" | "image/jpeg" | "image/webp") {
        crate::ui_gifs::chat_picture(ui, app, &url);
    }
    let name = attachment.original_name.as_deref().unwrap_or(filename);
    let label = attachment.size.map_or_else(
        || name.to_owned(),
        |size| {
            let size = format_size(size);
            format!("{name}  ·  {size}")
        },
    );
    let width = ui.available_width().clamp(50.0, 320.0);
    if ui
        .add_sized(
            [width, 25.0],
            egui::Button::new(RichText::new(label).size(12.0)).truncate(),
        )
        .on_hover_text(format!("Открыть файл: {name}"))
        .clicked()
    {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url.to_string()));
    }
}

fn format_size(size: u64) -> String {
    match size {
        0..=1023 => format!("{size} Б"),
        1024..=1_048_575 => format!("{:.1} КиБ", size as f64 / 1024.0),
        _ => format!("{:.1} МиБ", size as f64 / 1_048_576.0),
    }
}

fn files_from_clipboard() -> Result<Vec<SourceFile>, String> {
    let mut clipboard =
        arboard::Clipboard::new().map_err(|_| "Не удалось открыть буфер обмена.".to_owned())?;
    if let Ok(files) = clipboard.get().file_list()
        && !files.is_empty()
    {
        return Ok(files.into_iter().map(SourceFile::from).collect());
    }
    let image = clipboard
        .get()
        .image()
        .map_err(|_| "В буфере обмена нет файлов или изображений.".to_owned())?;
    drop(clipboard);
    if image.width.saturating_mul(image.height) > 25_000_000 {
        return Err("Изображение в буфере обмена слишком большое.".into());
    }
    let bitmap = image::RgbaImage::from_raw(
        image.width as u32,
        image.height as u32,
        image.bytes.into_owned(),
    )
    .ok_or("Не удалось прочитать изображение из буфера обмена.")?;
    let scratch =
        tempfile::tempdir().map_err(|_| "Не удалось сохранить изображение.".to_owned())?;
    let path = scratch.path().join("Изображение.png");
    bitmap
        .save(&path)
        .map_err(|_| "Не удалось сохранить изображение.".to_owned())?;
    Ok(vec![SourceFile {
        path,
        _scratch: Some(Arc::new(scratch)),
    }])
}

pub(crate) fn select_files(owner: Option<isize>) -> Result<Vec<PathBuf>, String> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows::Win32::{
        Foundation::{ERROR_CANCELLED, HWND},
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
        },
        UI::Shell::{
            FOS_ALLOWMULTISELECT, FOS_DONTADDTORECENT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM,
            FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH,
        },
    };

    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // SAFETY: This guard is created after successful CoInitializeEx on the same thread.
            unsafe { CoUninitialize() };
        }
    }
    let pick = || -> windows::core::Result<Vec<PathBuf>> {
        // SAFETY: The chooser runs in a blocking worker, with its own COM apartment.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?;
            let _apartment = Apartment;
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            let options = dialog.GetOptions()?;
            dialog.SetOptions(
                options
                    | FOS_ALLOWMULTISELECT
                    | FOS_DONTADDTORECENT
                    | FOS_FILEMUSTEXIST
                    | FOS_FORCEFILESYSTEM,
            )?;
            if let Err(error) = dialog.Show(owner.map(|handle| HWND(handle as *mut _))) {
                if error.code() == ERROR_CANCELLED.to_hresult() {
                    return Ok(Vec::new());
                }
                return Err(error);
            }
            let items = dialog.GetResults()?;
            let mut paths = Vec::new();
            for index in 0..items.GetCount()?.min((MAX_FILES + 1) as u32) {
                let path = items.GetItemAt(index)?.GetDisplayName(SIGDN_FILESYSPATH)?;
                paths.push(PathBuf::from(OsString::from_wide(path.as_wide())));
                CoTaskMemFree(Some(path.0.cast()));
            }
            Ok(paths)
        }
    };
    pick().map_err(|_| "Не удалось открыть выбор файлов Windows.".to_owned())
}

#[cfg(test)]
#[test]
fn tus_location_keeps_credentials_at_the_authenticated_upload_endpoint() {
    let origin = Url::parse("http://127.0.0.1:8137").unwrap();
    assert_eq!(
        upload_id(&origin, "/api/files/abc-123").as_deref(),
        Some("abc-123")
    );
    assert_eq!(upload_id(&origin, "abc-123").as_deref(), Some("abc-123"));
    assert!(upload_id(&origin, "http://127.0.0.1:8080/api/files/abc-123").is_none());
    assert!(upload_id(&origin, "/api/files/../other").is_none());
    assert!(upload_id(&origin, "/api/files/a%2Fb").is_none());
    assert!(upload_id(&origin, "/api/files/a?unexpected").is_none());
}

#[cfg(test)]
#[test]
#[ignore = "requires a local Backspace server fixture"]
fn isolated_server_native_attachment_round_trip() {
    let fixture =
        |name| std::env::var(name).expect("the fixture sets each required environment variable");
    let origin = fixture("BACKSPACE_NATIVE_TEST_ORIGIN");
    assert!(origin.starts_with("http://127.0.0.1:"));
    let mut app = App::new(&egui::Context::default()).unwrap();
    let session = app
        .runtime
        .block_on(app.api.login(
            &origin,
            &fixture("BACKSPACE_NATIVE_TEST_USERNAME"),
            &fixture("BACKSPACE_NATIVE_TEST_PASSWORD"),
        ))
        .unwrap();
    #[derive(Deserialize)]
    struct Registrant {
        user: crate::api::User,
    }
    let space = fixture("BACKSPACE_NATIVE_TEST_SPACE");
    let (channel, direct) = app.runtime.block_on(async {
        let channel: crate::api::Channel = crate::api::read_json(
            app.api
                .authorized(
                    &session,
                    Method::POST,
                    ["api", "spaces", &space, "channels"],
                )
                .unwrap()
                .json(&serde_json::json!({"name": "native-attachments", "type": "text"})),
        )
        .await
        .unwrap();
        let peer: Registrant = crate::api::read_json(
            reqwest::Client::new()
                .post(format!("{origin}/api/auth/register"))
                .json(&serde_json::json!({
                    "username": "native_attachment_peer",
                    "displayName": "Native Attachment Peer",
                    "password": "fixture-direct-password-71"
                })),
        )
        .await
        .unwrap();
        let direct = app.api.open_direct(&session, &peer.user.id).await.unwrap();
        (channel, direct)
    });
    app.session = Some(session.clone());
    let directory = tempfile::tempdir().unwrap();
    let payload = vec![b'x'; CHUNK_SIZE as usize + 17];
    let wait = |app: &mut App, complete: fn(&App) -> bool| {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !complete(app) {
            while let Ok(update) = app.rx.try_recv() {
                app.apply(update.update);
            }
            for file in app.attachment_files() {
                if let Transfer::Failed(error) = &file.state {
                    panic!("attachment upload failed: {error}");
                }
            }
            assert!(
                std::time::Instant::now() < deadline,
                "attachment fixture stalled: {:?}",
                app.status
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    };

    for (kind, channel, name) in [
        (ChatKind::Channel, channel.id, "Вложение канала.txt"),
        (ChatKind::Direct, direct.id, "Вложение диалога.txt"),
    ] {
        let path = directory.path().join(name);
        std::fs::write(&path, &payload).unwrap();
        app.switch_channel(Some(channel), kind);
        app.attach_paths(vec![path]);
        wait(&mut app, |app| app.ready_attachment_ids().len() == 1);
        assert!(app.draft.is_empty());
        app.send_message();
        wait(&mut app, |app| !app.sending);
        assert!(app.status.is_none(), "{:?}", app.status);
        assert!(!app.has_staged_attachments());

        let message = app.messages.last().expect("message returned");
        assert!(message.content.is_empty());
        let attachment = message.attachments.first().expect("attachment returned");
        assert_eq!(attachment.original_name.as_deref(), Some(name));
        assert_eq!(attachment.size, Some(payload.len() as u64));
        let request = app
            .api
            .authorized(
                &session,
                Method::GET,
                ["api", "uploads", attachment.filename.as_deref().unwrap()],
            )
            .unwrap();
        let bytes = app.runtime.block_on(async {
            limited_body(checked_response(request).await.unwrap(), payload.len())
                .await
                .unwrap()
        });
        assert_eq!(bytes, payload);
    }
}
