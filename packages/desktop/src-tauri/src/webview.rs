use std::{cell::RefCell, collections::HashSet, rc::Rc, time::Duration};

use tauri::{Manager, Url, WebviewWindow};
use tokio::sync::oneshot;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT,
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_STYLESHEET,
    COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL, ICoreWebView2, ICoreWebView2_2,
    ICoreWebView2_20, ICoreWebView2_22, ICoreWebView2_27, ICoreWebView2Environment,
    ICoreWebView2FrameInfo2, ICoreWebView2ScreenCaptureStartingEventArgs,
    ICoreWebView2WebResourceResponse,
};
use webview2_com::{
    CallDevToolsProtocolMethodCompletedHandler, NavigationCompletedEventHandler,
    NavigationStartingEventHandler, NewWindowRequestedEventHandler,
    ScreenCaptureStartingEventHandler, WebResourceRequestedEventHandler, take_pwstr,
};
use windows::Win32::{
    Foundation::{E_FAIL, E_NOINTERFACE},
    UI::{
        Shell::{SHCreateMemStream, ShellExecuteW},
        WindowsAndMessaging::SW_SHOWNORMAL,
    },
};
use windows::core::{BOOL, Error, HSTRING, Interface, PCWSTR, PWSTR, Result, w};

type LoadResult = std::result::Result<(), String>;

struct InitialLoad {
    reply: Option<oneshot::Sender<LoadResult>>,
    navigation_id: Option<u64>,
    embedded_document: bool,
}

impl InitialLoad {
    fn complete(&mut self, result: LoadResult) {
        if let Some(reply) = self.reply.take() {
            let _ = reply.send(result);
        }
    }
}

const INDEX_PATH: &str = "/index.html";
const MARKER_PATH: &str = "/__backspace_native.js";
const MARKER_TAG: &str = "<head>\n<script src=\"/__backspace_native.js\"></script>";

const CONTENT_SECURITY_POLICY: &str = concat!(
    "default-src 'self'; ",
    "script-src 'self' 'wasm-unsafe-eval'; ",
    "style-src 'self' 'unsafe-inline'; ",
    "img-src 'self' data: blob: https: http:; ",
    "media-src 'self' data: blob: https: http:; ",
    "font-src 'self' data:; ",
    "connect-src 'self' https: http: wss: ws: blob: data:; ",
    "worker-src blob:; ",
    "child-src 'self' blob:; ",
    "frame-src https://www.youtube-nocookie.com https://player.vimeo.com https://open.spotify.com; ",
    "manifest-src 'self'; ",
    "object-src 'none'; ",
    "base-uri 'self'; ",
    "form-action 'self'; ",
    "frame-ancestors 'none'",
);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ResourceKind {
    Document,
    Executable,
    Other,
}

#[derive(Debug, Eq, PartialEq)]
enum Route<'a> {
    Network,
    Denied,
    Index,
    Marker,
    Asset(&'a str),
}

fn is_under(path: &str, prefix: &str) -> bool {
    path.strip_prefix(prefix)
        .is_some_and(|suffix| suffix.is_empty() || suffix.starts_with('/'))
}

fn is_app_route(path: &str) -> bool {
    matches!(path, "/" | INDEX_PATH)
        || matches!(
            path.strip_suffix('/').unwrap_or(path),
            "/login" | "/register" | "/explore" | "/backspace"
        )
        || is_under(path, "/channels")
        || is_under(path, "/join")
}

fn is_app_navigation(instance: &Url, target: &Url) -> bool {
    target.origin() == instance.origin()
        && target.username().is_empty()
        && target.password().is_none()
        && is_app_route(target.path())
}

fn desktop_marker(can_request_own_audio_exclusion: bool) -> String {
    format!(
        "Object.defineProperty(window, 'backspaceTauri', {{ value: Object.freeze({{ \
         bundledWebClient: true, screenShare: Object.freeze({{ \
         canRequestOwnAudioExclusion: {can_request_own_audio_exclusion} }}) }}) }});"
    )
}

fn is_app_capture_source(instance: &Url, source: &Url, main_frame: u32, source_frame: u32) -> bool {
    main_frame != 0 && source_frame == main_frame && is_app_navigation(instance, source)
}

fn screen_capture_allowed(
    instance: &Url,
    webview: &ICoreWebView2,
    args: &ICoreWebView2ScreenCaptureStartingEventArgs,
) -> Result<bool> {
    // SAFETY: WebView2 supplies the sender and its frame data on the owning UI thread.
    unsafe {
        let frame = args.OriginalSourceFrameInfo()?;
        let mut main_frame = 0;
        webview
            .cast::<ICoreWebView2_20>()?
            .FrameId(&mut main_frame)?;
        let mut source_frame = 0;
        frame
            .cast::<ICoreWebView2FrameInfo2>()?
            .FrameId(&mut source_frame)?;
        let mut source = PWSTR::null();
        frame.Source(&mut source)?;
        Ok(Url::parse(&take_pwstr(source))
            .is_ok_and(|source| is_app_capture_source(instance, &source, main_frame, source_frame)))
    }
}

fn install_screen_capture_policy(webview: &ICoreWebView2, instance: &Url) -> Result<()> {
    let capture_api = match webview.cast::<ICoreWebView2_27>() {
        Ok(capture_api) => capture_api,
        Err(error) if error.code() == E_NOINTERFACE => return Ok(()),
        Err(error) => return Err(error),
    };
    let instance = instance.clone();
    // SAFETY: This registers a callback on the owning WebView2 UI thread.
    unsafe {
        capture_api.add_ScreenCaptureStarting(
            &ScreenCaptureStartingEventHandler::create(Box::new(move |sender, args| {
                if let Some(args) = args {
                    let allowed = sender.is_some_and(|sender| {
                        screen_capture_allowed(&instance, &sender, &args).unwrap_or(false)
                    });
                    if !allowed {
                        args.SetCancel(true)?;
                    }
                }
                Ok(())
            })),
            &mut 0,
        )
    }
}

fn is_private_asset(path: &str) -> bool {
    matches!(
        path,
        "/picker.html"
            | "/picker.js"
            | "/picker.css"
            | "/bundle-manifest.json"
            | "/sw.js"
            | "/registerSW.js"
            | "/sw-rollover.js"
    ) || (path.starts_with("/workbox-") && path.ends_with(".js"))
}

fn route<'a>(
    instance: &Url,
    target: &'a Url,
    method: &str,
    kind: ResourceKind,
    assets: &HashSet<String>,
) -> Route<'a> {
    if target.origin() != instance.origin() {
        return Route::Network;
    }

    let path = target.path();
    let read = matches!(method, "GET" | "HEAD");
    if kind == ResourceKind::Document {
        return if read && is_app_navigation(instance, target) {
            Route::Index
        } else {
            Route::Denied
        };
    }

    if is_private_asset(path) {
        return Route::Denied;
    }
    if path == MARKER_PATH {
        return if read { Route::Marker } else { Route::Denied };
    }
    if ["/api", "/uploads", "/ws", "/.well-known"]
        .iter()
        .any(|prefix| is_under(path, prefix))
    {
        return if kind == ResourceKind::Executable {
            Route::Denied
        } else {
            Route::Network
        };
    }
    if read && !path.ends_with(".html") && assets.contains(path) {
        return Route::Asset(path);
    }
    if kind == ResourceKind::Executable
        || ["/assets", "/icons"]
            .iter()
            .any(|prefix| is_under(path, prefix))
    {
        return Route::Denied;
    }
    Route::Network
}

fn make_response(
    environment: &ICoreWebView2Environment,
    status: i32,
    reason: &str,
    mime: &str,
    bytes: &[u8],
    head: bool,
) -> Result<ICoreWebView2WebResourceResponse> {
    let headers = HSTRING::from(format!(
        "Content-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\n\
         Referrer-Policy: strict-origin-when-cross-origin\r\n\
         Permissions-Policy: display-capture=(self)\r\n\
         Content-Security-Policy: {CONTENT_SECURITY_POLICY}\r\n",
        bytes.len()
    ));
    // SAFETY: WebView2 invokes its handlers on the UI thread. The shell stream
    // copies the byte slice and the returned COM response retains the stream.
    unsafe {
        let stream = if head || bytes.is_empty() {
            None
        } else {
            Some(
                SHCreateMemStream(Some(bytes))
                    .ok_or_else(|| Error::new(E_FAIL, "Could not allocate bundled asset stream"))?,
            )
        };
        environment.CreateWebResourceResponse(
            stream.as_ref(),
            status,
            &HSTRING::from(reason),
            &headers,
        )
    }
}

fn install_and_navigate(
    webview: &ICoreWebView2,
    instance: Url,
    assets: tauri::AssetResolver<tauri::Wry>,
    initial_load: &Rc<RefCell<InitialLoad>>,
) -> Result<()> {
    let asset_paths: HashSet<String> = assets.iter().map(|(path, _)| path.into_owned()).collect();
    let index = assets
        .get(INDEX_PATH.to_owned())
        .filter(|_| asset_paths.contains(INDEX_PATH))
        .ok_or_else(|| Error::new(E_FAIL, "Bundled Backspace index.html is missing"))?;
    let index = String::from_utf8(index.bytes)
        .map_err(|_| Error::new(E_FAIL, "Bundled Backspace index.html is malformed"))?;
    if !index.contains("<head>") {
        return Err(Error::new(
            E_FAIL,
            "Bundled Backspace index.html has no head",
        ));
    }
    let index = index.replacen("<head>", MARKER_TAG, 1).into_bytes();
    let marker = desktop_marker(crate::system_audio::windows_own_playback_exclusion_is_possible());
    install_screen_capture_policy(webview, &instance)?;

    // SAFETY: Called by Tauri's platform webview callback on the owning UI
    // thread. Event handlers and completion callbacks run in that same apartment.
    unsafe {
        let settings = webview.Settings()?;
        settings.SetAreHostObjectsAllowed(false)?;
        settings.SetIsWebMessageEnabled(false)?;

        let navigation_origin = instance.clone();
        let starting = initial_load.clone();
        webview.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    let mut uri = PWSTR::null();
                    let allowed = args.Uri(&mut uri).is_ok()
                        && Url::parse(&take_pwstr(uri))
                            .is_ok_and(|target| is_app_navigation(&navigation_origin, &target));
                    if !allowed {
                        args.SetCancel(true)?;
                    } else {
                        let mut initial = starting.borrow_mut();
                        if initial.reply.is_some() && initial.navigation_id.is_none() {
                            let mut id = 0;
                            args.NavigationId(&mut id)?;
                            initial.navigation_id = Some(id);
                        }
                    }
                }
                Ok(())
            })),
            &mut 0,
        )?;

        let completed = initial_load.clone();
        webview.add_NavigationCompleted(
            &NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else {
                    return Ok(());
                };
                let mut id = 0;
                args.NavigationId(&mut id)?;
                let mut initial = completed.borrow_mut();
                if initial.navigation_id != Some(id) || initial.reply.is_none() {
                    return Ok(());
                }
                let mut success = BOOL(0);
                let result = if let Err(error) = args.IsSuccess(&mut success) {
                    Err(format!("Could not check the Backspace page: {error}"))
                } else if !success.as_bool() {
                    let mut status = COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN;
                    let _ = args.WebErrorStatus(&mut status);
                    Err(format!(
                        "The Backspace page failed to load (WebView2 error {}).",
                        status.0
                    ))
                } else if !initial.embedded_document {
                    Err("WebView2 did not load the packaged Backspace page.".into())
                } else {
                    Ok(())
                };
                initial.complete(result);
                Ok(())
            })),
            &mut 0,
        )?;

        webview.add_NewWindowRequested(
            &NewWindowRequestedEventHandler::create(Box::new(|_, args| {
                let Some(args) = args else {
                    return Ok(());
                };
                args.SetHandled(true)?;
                let mut user_initiated = BOOL(0);
                args.IsUserInitiated(&mut user_initiated)?;
                if !user_initiated.as_bool() {
                    return Ok(());
                }
                let mut uri = PWSTR::null();
                args.Uri(&mut uri)?;
                let Ok(target) = Url::parse(&take_pwstr(uri)) else {
                    return Ok(());
                };
                if matches!(target.scheme(), "http" | "https")
                    && target.host_str().is_some()
                    && target.username().is_empty()
                    && target.password().is_none()
                {
                    let target = HSTRING::from(target.as_str());
                    ShellExecuteW(
                        None,
                        w!("open"),
                        &target,
                        PCWSTR::null(),
                        PCWSTR::null(),
                        SW_SHOWNORMAL,
                    );
                }
                Ok(())
            })),
            &mut 0,
        )?;

        let filter = HSTRING::from(format!("{}/*", instance.origin().ascii_serialization()));
        webview
            .cast::<ICoreWebView2_22>()?
            .AddWebResourceRequestedFilterWithRequestSourceKinds(
                &filter,
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
            )?;

        let environment = webview.cast::<ICoreWebView2_2>()?.Environment()?;
        let resource_origin = instance.clone();
        let resources = initial_load.clone();
        webview.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |sender, args| {
                let Some(args) = args else {
                    return Ok(());
                };
                let result = (|| {
                    let request = args.Request()?;
                    let mut uri = PWSTR::null();
                    request.Uri(&mut uri)?;
                    let target = Url::parse(&take_pwstr(uri))
                        .map_err(|_| Error::new(E_FAIL, "Invalid WebView2 request URL"))?;
                    let mut method = PWSTR::null();
                    request.Method(&mut method)?;
                    let method = take_pwstr(method);
                    let mut context = COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL;
                    args.ResourceContext(&mut context)?;
                    let kind = match context {
                        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT => ResourceKind::Document,
                        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT
                        | COREWEBVIEW2_WEB_RESOURCE_CONTEXT_STYLESHEET => ResourceKind::Executable,
                        _ => ResourceKind::Other,
                    };
                    let head = method == "HEAD";
                    let route = route(&resource_origin, &target, &method, kind, &asset_paths);
                    let is_index = route == Route::Index;
                    let response = match route {
                        Route::Network => return Ok(()),
                        Route::Denied => make_response(
                            &environment,
                            404,
                            "Not Found",
                            "text/plain; charset=utf-8",
                            &[],
                            head,
                        )?,
                        Route::Index => make_response(
                            &environment,
                            200,
                            "OK",
                            "text/html; charset=utf-8",
                            &index,
                            head,
                        )?,
                        Route::Marker => make_response(
                            &environment,
                            200,
                            "OK",
                            "text/javascript; charset=utf-8",
                            marker.as_bytes(),
                            head,
                        )?,
                        Route::Asset(path) => {
                            let asset = assets.get(path.to_owned()).ok_or_else(|| {
                                Error::new(E_FAIL, "Could not load a packaged Backspace asset")
                            })?;
                            make_response(
                                &environment,
                                200,
                                "OK",
                                &asset.mime_type,
                                &asset.bytes,
                                head,
                            )?
                        }
                    };
                    args.SetResponse(&response)?;
                    if is_index {
                        resources.borrow_mut().embedded_document = true;
                    }
                    Ok(())
                })();
                if let Err(error) = &result {
                    resources.borrow_mut().complete(Err(format!(
                        "Could not serve the packaged Backspace page: {error}"
                    )));
                    // A failed local response must never fall through to a server
                    // document or script. Cancel loading if setting a 500 also fails.
                    let failed = make_response(
                        &environment,
                        500,
                        "Internal Server Error",
                        "text/plain; charset=utf-8",
                        &[],
                        false,
                    )
                    .and_then(|response| args.SetResponse(&response));
                    if failed.is_err()
                        && let Some(webview) = sender
                    {
                        let _ = webview.Stop();
                    }
                }
                result
            })),
            &mut 0,
        )?;

        // A previously registered same-origin worker could otherwise supply
        // network code before WebResourceRequested sees the document.
        let target = HSTRING::from(instance.as_str());
        let view = webview.clone();
        let navigating = initial_load.clone();
        webview.CallDevToolsProtocolMethod(
            w!("Network.setBypassServiceWorker"),
            w!("{\"bypass\":true}"),
            &CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |status, _| {
                if let Err(error) = status.and_then(|()| view.Navigate(&target)) {
                    navigating.borrow_mut().complete(Err(format!(
                        "Could not open the packaged Backspace page: {error}"
                    )));
                }
                Ok(())
            })),
        )?;
    }
    Ok(())
}

pub(crate) async fn load_instance(
    window: &WebviewWindow,
    instance: Url,
) -> std::result::Result<(), String> {
    if !matches!(instance.scheme(), "http" | "https")
        || instance.host_str().is_none()
        || !is_app_navigation(&instance, &instance)
    {
        return Err("Expected an HTTP(S) Backspace instance URL".into());
    }

    let assets = window.app_handle().asset_resolver();
    let (reply, loaded) = oneshot::channel();
    window
        .with_webview(move |platform| {
            let initial_load = Rc::new(RefCell::new(InitialLoad {
                reply: Some(reply),
                navigation_id: None,
                embedded_document: false,
            }));
            // SAFETY: Tauri supplies the Win32 WebView2 controller on its UI thread.
            let result = unsafe { platform.controller().CoreWebView2() }.and_then(|webview| {
                install_and_navigate(&webview, instance, assets, &initial_load)
            });
            if let Err(error) = result {
                initial_load.borrow_mut().complete(Err(format!(
                    "Could not initialize the packaged Backspace page: {error}"
                )));
            }
        })
        .map_err(|error| error.to_string())?;
    tokio::time::timeout(Duration::from_secs(12), loaded)
        .await
        .map_err(|_| "Loading the packaged Backspace page timed out.".to_owned())?
        .map_err(|_| "WebView2 closed before loading Backspace.".to_owned())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_requires_the_main_frame_on_a_packaged_app_route() {
        let instance = Url::parse("https://backspace.invalid").unwrap();
        let channel = instance.join("/channels/@me").unwrap();
        assert!(is_app_capture_source(&instance, &channel, 12, 12));
        assert!(!is_app_capture_source(&instance, &channel, 0, 0));
        assert!(!is_app_capture_source(&instance, &channel, 12, 14));
        let api = instance.join("/api/health").unwrap();
        assert!(!is_app_capture_source(&instance, &api, 12, 12));
        let foreign = Url::parse("https://peer.invalid/channels/@me").unwrap();
        assert!(!is_app_capture_source(&instance, &foreign, 12, 12));
    }

    #[test]
    fn desktop_marker_exposes_only_an_immutable_capture_hint() {
        for value in [false, true] {
            let marker = desktop_marker(value);
            assert!(marker.contains("screenShare: Object.freeze("));
            assert!(marker.contains(&format!("canRequestOwnAudioExclusion: {value}")));
        }
    }

    #[test]
    fn packaged_assets_and_api_stay_on_the_instance_origin() {
        let instance = Url::parse("https://backspace.invalid").unwrap();
        let assets = HashSet::from(["/assets/app.js".to_owned()]);
        let check = |path, method, kind| {
            let target = instance.join(path).unwrap();
            route(&instance, &target, method, kind, &assets) == Route::Network
        };
        assert!(check("/api/login", "POST", ResourceKind::Other));
        assert!(check("/uploads/message.png", "GET", ResourceKind::Other));
        assert!(check("/ws", "GET", ResourceKind::Other));
        assert!(check(
            "https://peer.invalid/assets/app.js",
            "GET",
            ResourceKind::Executable
        ));
        let target = instance.join("/assets/app.js").unwrap();
        assert_eq!(
            route(&instance, &target, "GET", ResourceKind::Executable, &assets),
            Route::Asset("/assets/app.js"),
        );
    }

    #[test]
    fn packaged_window_never_loads_remote_code_or_picker_files() {
        let instance = Url::parse("https://backspace.invalid").unwrap();
        let assets = HashSet::from([
            "/picker.js".to_owned(),
            "/picker.css".to_owned(),
            "/sw.js".to_owned(),
        ]);
        for path in [
            "/assets/absent.js",
            "/api/jsonp",
            "/extra.js",
            "/picker.js",
            "/picker.css",
            "/sw.js",
        ] {
            let target = instance.join(path).unwrap();
            assert_eq!(
                route(&instance, &target, "GET", ResourceKind::Executable, &assets),
                Route::Denied,
            );
        }
        for path in ["/picker.html", "/uploads/message.html", "/assets/app.js"] {
            let target = instance.join(path).unwrap();
            assert!(!is_app_navigation(&instance, &target));
            assert_eq!(
                route(&instance, &target, "GET", ResourceKind::Document, &assets),
                Route::Denied,
            );
        }
        let target = instance.join("/channels/@me").unwrap();
        assert_eq!(
            route(&instance, &target, "GET", ResourceKind::Document, &assets),
            Route::Index,
        );
        let target = instance.join(MARKER_PATH).unwrap();
        assert_eq!(
            route(&instance, &target, "GET", ResourceKind::Executable, &assets),
            Route::Marker,
        );
    }
}
