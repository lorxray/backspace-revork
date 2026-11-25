#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use serde::Deserialize;
use tauri::{
    AppHandle, Manager, State, Url, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent,
    async_runtime::Mutex,
    menu::{MenuBuilder, SubmenuBuilder},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    webview::NewWindowResponse,
};

#[path = "../../rust/autolaunch-rs/src/port.rs"]
#[allow(
    dead_code,
    reason = "AppImage functions are replayed in the source bridge"
)]
mod autolaunch;
mod system_audio;
mod webview;

const PICKER: &str = "picker";
const CLIENT_PREFIX: &str = "client-";

struct Desktop {
    data: PathBuf,
    client: reqwest::Client,
    session: Mutex<Option<WebviewWindow>>,
    next_window: AtomicU64,
}

impl Desktop {
    fn profile(&self) -> PathBuf {
        self.data.join("webview")
    }

    fn config(&self) -> PathBuf {
        self.data.join("instance-url")
    }

    fn saved_instance(&self) -> std::io::Result<Option<String>> {
        match fs::read_to_string(self.config()) {
            Ok(address) => Ok(Some(address)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn save(&self, instance: &Url) -> std::io::Result<()> {
        let mut pending = tempfile::NamedTempFile::new_in(&self.data)?;
        pending.write_all(instance.as_str().as_bytes())?;
        pending.as_file().sync_all()?;
        pending.persist(self.config())?;
        Ok(())
    }
}

fn normalize_address(address: &str) -> Result<Url, String> {
    let address = address.trim();
    if address.is_empty() {
        return Err("Enter a Backspace server address.".into());
    }
    let url = if address.contains("://") {
        Url::parse(address)
    } else {
        Url::parse(&format!("https://{address}"))
    };
    let url = url.map_err(|_| "Enter a valid Backspace server address.".to_owned())?;
    if !is_instance_address(&url) {
        return Err("Use an HTTP or HTTPS server address without credentials.".into());
    }
    Url::parse(&url.origin().ascii_serialization()).map_err(|error| error.to_string())
}

fn is_instance_address(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none()
}

async fn verify_instance(client: &reqwest::Client, instance: Url) -> Result<Url, String> {
    #[derive(Deserialize)]
    struct InstanceInfo {
        name: String,
    }

    let url = instance
        .join("/api/instance/info")
        .map_err(|error| error.to_string())?;
    let mut response = client
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|_| "Could not reach the Backspace server. Check its address and try again.")?;
    let destination = response.url().origin().ascii_serialization();
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "Could not read the server response.")?
    {
        if body.len() + chunk.len() > 64 * 1024 {
            return Err("The server returned unexpected instance information.".into());
        }
        body.extend_from_slice(&chunk);
    }
    if !serde_json::from_slice::<InstanceInfo>(&body).is_ok_and(|info| !info.name.trim().is_empty())
    {
        return Err("This address did not return Backspace instance information.".into());
    }
    normalize_address(&destination)
}

#[tauri::command]
fn saved_instance(state: State<'_, Desktop>) -> Result<Option<String>, String> {
    state.saved_instance().map_err(|error| error.to_string())
}

#[tauri::command]
async fn connect_instance(
    address: String,
    app: AppHandle,
    state: State<'_, Desktop>,
) -> Result<(), String> {
    let mut session = state.session.lock().await;
    let instance = verify_instance(&state.client, normalize_address(&address)?).await?;
    launch_client(&app, &state, &mut session, instance, true, false).await
}

async fn launch_client(
    app: &AppHandle,
    state: &Desktop,
    session: &mut Option<WebviewWindow>,
    instance: Url,
    remember: bool,
    minimized: bool,
) -> Result<(), String> {
    let id = state.next_window.fetch_add(1, Ordering::Relaxed);
    let label = format!("{CLIENT_PREFIX}{id}");
    let blank = Url::parse("about:blank").map_err(|error| error.to_string())?;
    let window = WebviewWindowBuilder::new(app, label, WebviewUrl::External(blank))
        .title("Backspace")
        .inner_size(1200.0, 800.0)
        .min_inner_size(640.0, 420.0)
        .data_directory(state.profile())
        .visible(false)
        .build()
        .map_err(|error| error.to_string())?;

    let result = async {
        webview::load_instance(&window, instance.clone()).await?;
        window.show().map_err(|error| error.to_string())?;
        if minimized {
            window.minimize().map_err(|error| error.to_string())?;
        }
        if remember {
            state.save(&instance).map_err(|error| error.to_string())?;
        }
        Ok::<_, String>(())
    }
    .await;
    if let Err(error) = result {
        let _ = window.destroy();
        return Err(error);
    }

    let closed = window.clone();
    window.on_window_event(move |event| {
        if let WindowEvent::CloseRequested { api, .. } = event {
            api.prevent_close();
            let _ = closed.hide();
        }
    });
    if let Some(previous) = session.replace(window) {
        let _ = previous.destroy();
    }
    if let Some(picker) = app.get_webview_window(PICKER) {
        let _ = picker.hide();
    }
    Ok(())
}

fn show_picker(app: &AppHandle) {
    if let Some(picker) = app.get_webview_window(PICKER) {
        let _ = picker.eval("window.refreshSavedBackspaceServer?.()");
        let _ = picker.show();
        let _ = picker.set_focus();
    }
}

fn show_client(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<Desktop>();
        let session = state.session.lock().await;
        if let Some(window) = session.as_ref() {
            let _ = window.show();
            let _ = window.unminimize();
            let _ = window.set_focus();
        } else {
            show_picker(&app);
        }
    });
}

fn create_tray(app: &AppHandle) -> tauri::Result<()> {
    let tray_menu = MenuBuilder::new(app)
        .text("show", "Open Backspace")
        .text("switch", "Switch server…")
        .separator()
        .text("quit", "Quit")
        .build()?;
    let mut tray = TrayIconBuilder::new()
        .menu(&tray_menu)
        .tooltip("Backspace")
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                show_client(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

fn build_picker(app: &AppHandle, profile: PathBuf) -> tauri::Result<()> {
    let picker = WebviewWindowBuilder::new(app, PICKER, WebviewUrl::App("picker.html".into()))
        .title("Backspace")
        .inner_size(490.0, 355.0)
        .min_inner_size(355.0, 295.0)
        .data_directory(profile)
        .on_navigation(|url| {
            matches!(
                (url.scheme(), url.host_str()),
                ("http" | "https", Some("tauri.localhost")) | ("tauri", Some("localhost"))
            ) && url.path() == "/picker.html"
                && url.port().is_none()
                && url.username().is_empty()
                && url.password().is_none()
        })
        .on_new_window(|_, _| NewWindowResponse::Deny)
        .build()?;
    let window = picker.clone();
    picker.on_window_event(move |event| {
        if let WindowEvent::CloseRequested { api, .. } = event {
            api.prevent_close();
            let _ = window.hide();
        }
    });
    Ok(())
}

fn data_directory(app: &AppHandle) -> tauri::Result<PathBuf> {
    #[cfg(debug_assertions)]
    if let Some(path) = std::env::var_os("BACKSPACE_TAURI_TEST_DATA_DIR") {
        let path = PathBuf::from(path);
        if path.is_absolute() {
            return Ok(path);
        }
    }
    app.path().app_local_data_dir()
}

fn make_http_client() -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            let downgrade = attempt.previous().last().is_some_and(|previous| {
                previous.scheme() == "https" && attempt.url().scheme() != "https"
            });
            if attempt.previous().len() >= 5 || downgrade || !is_instance_address(attempt.url()) {
                attempt.error("Unsafe redirect or too many redirects")
            } else {
                attempt.follow()
            }
        }))
        .build()
}

fn launch_saved(app: AppHandle, config: &Path) {
    let Ok(address) = fs::read_to_string(config) else {
        return;
    };
    let Ok(instance) = normalize_address(&address) else {
        return;
    };
    let minimized =
        autolaunch::derive_start_minimized_from_args(Some(std::env::args().skip(1).collect()))
            .unwrap_or(false);
    tauri::async_runtime::spawn(async move {
        let state = app.state::<Desktop>();
        let mut session = state.session.lock().await;
        if session.is_none()
            && let Err(error) =
                launch_client(&app, &state, &mut session, instance, false, minimized).await
        {
            eprintln!("Backspace could not open the saved server: {error}");
        }
    });
}

fn main() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![saved_instance, connect_instance])
        .on_menu_event(|app, event| match event.id().as_ref() {
            "show" => show_client(app),
            "switch" => show_picker(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .setup(|app| {
            let app = app.handle();
            let data = data_directory(app)?;
            fs::create_dir_all(&data)?;
            let state = Desktop {
                data,
                client: make_http_client()?,
                session: Mutex::new(None),
                next_window: AtomicU64::new(1),
            };
            let config = state.config();
            let profile = state.profile();
            app.manage(state);
            let menu = SubmenuBuilder::new(app, "Backspace")
                .text("switch", "Switch server…")
                .text("quit", "Quit")
                .build()?;
            app.set_menu(MenuBuilder::new(app).item(&menu).build()?)?;
            create_tray(app)?;
            build_picker(app, profile)?;
            launch_saved(app.clone(), &config);
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("could not start Backspace");
}
