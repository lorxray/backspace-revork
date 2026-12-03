use std::{
    cell::RefCell,
    future::Future,
    marker::PhantomData,
    mem::size_of,
    num::NonZeroIsize,
    slice,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use tokio::sync::{mpsc, oneshot};
use windows::{
    Foundation::TypedEventHandler,
    Graphics::{
        Capture::{
            Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem,
            GraphicsCapturePicker, GraphicsCaptureSession,
        },
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
    },
    System::{DispatcherQueue, DispatcherQueueController, DispatcherQueueHandler},
    Win32::{
        Foundation::{E_ABORT, ERROR_CANCELLED, HWND, LPARAM, RECT},
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_HARDWARE,
            Direct3D11::{
                D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
                D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
                D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext,
                ID3D11Multithread, ID3D11Texture2D,
            },
            Dxgi::{
                Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC},
                IDXGIDevice,
            },
            Gdi::{
                DISPLAY_DEVICE_ACTIVE, DISPLAY_DEVICEW, EnumDisplayDevicesW, EnumDisplayMonitors,
                GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
            },
        },
        System::WinRT::{
            CreateDispatcherQueueController, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT,
            Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess},
            DispatcherQueueOptions,
            Graphics::Capture::IGraphicsCaptureItemInterop,
            RO_INIT_MULTITHREADED, RO_INIT_SINGLETHREADED, RO_INIT_TYPE, RoInitialize,
            RoUninitialize,
        },
        UI::{
            Shell::IInitializeWithWindow,
            WindowsAndMessaging::{
                EDD_GET_DEVICE_INTERFACE_NAME, EnumWindows, GWL_EXSTYLE, GetWindowLongW,
                GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
                MONITORINFOF_PRIMARY, WS_EX_TOOLWINDOW,
            },
        },
    },
    core::{BOOL, Error as WindowsError, HRESULT, Interface, PCWSTR, factory},
};
use windows_future::AsyncOperationCompletedHandler;

const FRAME_BUFFER_COUNT: i32 = 2;
const FORMAT: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;

thread_local! {
    static CAPTURE_DISPATCHER: RefCell<Option<DispatcherQueueController>> = const { RefCell::new(None) };
}

type Result<T> = std::result::Result<T, ScreenCaptureError>;

#[derive(Debug, thiserror::Error)]
pub(crate) enum ScreenCaptureError {
    #[error("На этом устройстве захват экрана недоступен")]
    Unsupported,
    #[error("Конфигурация мониторов изменилась. Выберите монитор ещё раз")]
    MonitorChanged,
    #[error("Окно закрылось или изменилось. Выберите окно ещё раз")]
    WindowChanged,
    #[error("Windows вернула кадр с неподдерживаемым форматом или размером")]
    InvalidFrame,
    #[error("Поток захвата экрана остановился неожиданно")]
    WorkerEnded,
    #[error("Не удалось запустить поток захвата экрана: {0}")]
    Worker(#[from] std::io::Error),
    #[error("Ошибка захвата экрана Windows: {0}")]
    Windows(#[from] WindowsError),
}

pub(crate) struct ScreenSelection {
    source: Source,
    monitor: bool,
}

enum Source {
    Desktop(GraphicsCaptureItem),
    #[cfg(test)]
    Fixture(mpsc::Receiver<ScreenFrame>),
}

/// Call on the window thread. Await the returned operation without blocking that thread.
pub(crate) fn begin_picker(
    hwnd: NonZeroIsize,
) -> Result<impl Future<Output = Result<Option<ScreenSelection>>> + Send> {
    let _apartment = Apartment::new(RO_INIT_SINGLETHREADED)?;
    check_support()?;
    let dispatcher = capture_dispatcher()?;
    let picker = GraphicsCapturePicker::new()?;
    let owner = picker.cast::<IInitializeWithWindow>()?;
    // SAFETY: The caller provides the current native window's HWND on its owning thread.
    unsafe { owner.Initialize(HWND(hwnd.get() as _))? };
    let operation = picker.PickSingleItemAsync()?;
    let (complete, selected) = oneshot::channel();
    // Get the result on the window thread, which has a dispatcher and pumps messages.
    // The Tokio worker only waits for the selection sent from that thread.
    let pending = Arc::new(Mutex::new(Some((complete, picker, operation.clone()))));
    operation.SetCompleted(&AsyncOperationCompletedHandler::new(move |_, _| {
        let completion = pending.clone();
        let dispatch = dispatcher.TryEnqueue(&DispatcherQueueHandler::new(move || {
            let Some((complete, _picker, operation)) =
                completion.lock().ok().and_then(|mut state| state.take())
            else {
                return Ok(());
            };
            if !complete.is_closed() {
                let result = match operation.GetResults() {
                    Ok(item) => Ok(Some(ScreenSelection {
                        source: Source::Desktop(item),
                        monitor: false,
                    })),
                    Err(error)
                        if is_null_result(&error)
                            || error.code() == E_ABORT
                            || error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) =>
                    {
                        Ok(None)
                    }
                    Err(error) => Err(error.into()),
                };
                let _ = complete.send(result);
            }
            Ok(())
        }));
        if !matches!(dispatch, Ok(true)) {
            let _ = pending.lock().map(|mut state| state.take());
        }
        Ok(())
    }))?;
    Ok(async move {
        selected
            .await
            .map_err(|_| ScreenCaptureError::WorkerEnded)?
    })
}

pub(crate) struct Monitor {
    handle: isize,
    identity: MonitorIdentity,
    label: String,
}

pub(crate) struct Window {
    handle: isize,
    process: u32,
    pub(crate) title: String,
}

pub(crate) fn windows() -> Result<Vec<Window>> {
    let mut list: Vec<Window> = Vec::new();
    // SAFETY: EnumWindows calls the callback synchronously with this live vector.
    unsafe {
        EnumWindows(
            Some(collect_window),
            LPARAM((&mut list as *mut Vec<Window>) as isize),
        )?
    };
    list.sort_by_cached_key(|window| window.title.to_lowercase());
    Ok(list)
}

fn window_identity(hwnd: HWND) -> Option<(u32, String)> {
    let mut title = [0_u16; 512];
    let mut pid = 0;
    // SAFETY: These APIs validate HWND and write into the fixed local buffer and PID.
    let length = unsafe {
        if !IsWindowVisible(hwnd).as_bool()
            || IsIconic(hwnd).as_bool()
            || (GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0) != 0
            || GetWindowThreadProcessId(hwnd, Some(&mut pid)) == 0
        {
            return None;
        }
        GetWindowTextW(hwnd, &mut title)
    };
    (length > 0).then(|| (pid, String::from_utf16_lossy(&title[..length as usize])))
}

unsafe extern "system" fn collect_window(hwnd: HWND, state: LPARAM) -> BOOL {
    if let Some((process, title)) = window_identity(hwnd) {
        // SAFETY: Only windows() registers this callback, with a live Vec<Window>.
        unsafe {
            (&mut *(state.0 as *mut Vec<Window>)).push(Window {
                handle: hwnd.0 as isize,
                process,
                title,
            })
        };
    }
    true.into()
}

impl Window {
    pub(crate) fn select(&self) -> Result<ScreenSelection> {
        let _apartment = Apartment::new(RO_INIT_SINGLETHREADED)?;
        check_support()?;
        let hwnd = HWND(self.handle as _);
        let verify = || {
            window_identity(hwnd)
                .filter(|(pid, title)| *pid == self.process && title == &self.title)
                .ok_or(ScreenCaptureError::WindowChanged)
        };
        verify()?;
        let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        // SAFETY: The HWND was revalidated against the window the user selected.
        let item = unsafe { interop.CreateForWindow(hwnd)? };
        verify()?;
        Ok(ScreenSelection {
            source: Source::Desktop(item),
            monitor: false,
        })
    }
}

#[derive(PartialEq)]
struct MonitorIdentity {
    device: String,
    device_paths: Vec<String>,
    bounds: RECT,
    primary: bool,
}

pub(crate) fn monitors() -> Result<Vec<Monitor>> {
    let mut handles = Vec::new();
    // SAFETY: EnumDisplayMonitors invokes the callback synchronously. The callback receives
    // the address of this live Vec<HMONITOR> for each monitor on the current thread.
    unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(collect_monitor),
            LPARAM((&mut handles as *mut Vec<HMONITOR>) as isize),
        )
        .ok()?
    };
    let mut monitors: Vec<_> = handles
        .into_iter()
        .filter_map(|handle| {
            let identity = monitor_identity(handle).ok()?;
            let bounds = identity.bounds;
            let name = identity
                .device
                .strip_prefix(r"\\.\")
                .unwrap_or(&identity.device);
            let primary = if identity.primary {
                " · основной"
            } else {
                ""
            };
            let label = format!(
                "{name} · {} × {} · ({}, {}){primary}",
                bounds.right - bounds.left,
                bounds.bottom - bounds.top,
                bounds.left,
                bounds.top,
            );
            Some(Monitor {
                handle: handle.0 as isize,
                identity,
                label,
            })
        })
        .collect();
    monitors.sort_by_key(|monitor| {
        let identity = &monitor.identity;
        (!identity.primary, identity.bounds.top, identity.bounds.left)
    });
    Ok(monitors)
}

unsafe extern "system" fn collect_monitor(
    monitor: HMONITOR,
    _dc: HDC,
    _bounds: *mut RECT,
    state: LPARAM,
) -> BOOL {
    // SAFETY: The callback is only registered by monitors, with a mutable Vec<HMONITOR>.
    unsafe { (&mut *(state.0 as *mut Vec<HMONITOR>)).push(monitor) };
    true.into()
}

impl Monitor {
    pub(crate) fn label(&self) -> &str {
        &self.label
    }

    /// Call on the window thread after the user explicitly chooses this monitor.
    pub(crate) fn select(&self) -> Result<ScreenSelection> {
        let _apartment = Apartment::new(RO_INIT_SINGLETHREADED)?;
        check_support()?;
        capture_dispatcher()?;
        let handle = HMONITOR(self.handle as _);
        let verify = || {
            (monitor_identity(handle).ok().as_ref() == Some(&self.identity))
                .then_some(())
                .ok_or(ScreenCaptureError::MonitorChanged)
        };
        verify()?;
        let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        // SAFETY: The handle was revalidated against the monitor the user selected.
        let item = unsafe { interop.CreateForMonitor(handle)? };
        verify()?;
        Ok(ScreenSelection {
            source: Source::Desktop(item),
            monitor: true,
        })
    }
}

fn monitor_identity(handle: HMONITOR) -> windows::core::Result<MonitorIdentity> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: MONITORINFOEXW begins with MONITORINFO. cbSize tells Windows the full allocation's size.
    unsafe { GetMonitorInfoW(handle, (&raw mut info).cast()).ok()? };

    let mut device_paths = Vec::new();
    for index in 0.. {
        let mut device = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        // SAFETY: szDevice is a NUL-terminated name returned by GetMonitorInfoW. cb specifies
        // the full size of the writable display-device structure.
        if !unsafe {
            EnumDisplayDevicesW(
                PCWSTR(info.szDevice.as_ptr()),
                index,
                &mut device,
                EDD_GET_DEVICE_INTERFACE_NAME,
            )
        }
        .as_bool()
        {
            break;
        }
        if device.StateFlags.contains(DISPLAY_DEVICE_ACTIVE) {
            device_paths.push(utf16_string(&device.DeviceID));
        }
    }
    device_paths.sort_unstable();
    Ok(MonitorIdentity {
        device: utf16_string(&info.szDevice),
        device_paths,
        bounds: info.monitorInfo.rcMonitor,
        primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
    })
}

fn utf16_string(units: &[u16]) -> String {
    let end = units
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

fn check_support() -> Result<()> {
    if GraphicsCaptureSession::IsSupported()? {
        Ok(())
    } else {
        Err(ScreenCaptureError::Unsupported)
    }
}

fn capture_dispatcher() -> Result<DispatcherQueue> {
    match DispatcherQueue::GetForCurrentThread() {
        Ok(queue) => return Ok(queue),
        Err(error) if is_null_result(&error) => (),
        Err(error) => return Err(error.into()),
    }

    // GraphicsCaptureItem.Closed uses the dispatcher of the thread that creates the item.
    // Keep this controller for the lifetime of the app's native window thread.
    let options = DispatcherQueueOptions {
        dwSize: size_of::<DispatcherQueueOptions>() as u32,
        threadType: DQTYPE_THREAD_CURRENT,
        apartmentType: DQTAT_COM_NONE,
    };
    // SAFETY: The caller owns and pumps this UI thread. Its apartment is initialized.
    let controller = unsafe { CreateDispatcherQueueController(options)? };
    let queue = controller.DispatcherQueue()?;
    CAPTURE_DISPATCHER.with(|current| current.replace(Some(controller)));
    Ok(queue)
}

fn is_null_result(error: &WindowsError) -> bool {
    // The windows crate represents a successful call returning a null WinRT object this way.
    error.code() == WindowsError::empty().code()
}

struct Apartment(PhantomData<*const ()>);

impl Apartment {
    fn new(mode: RO_INIT_TYPE) -> windows::core::Result<Self> {
        // SAFETY: The selected mode matches the eframe UI thread or the dedicated worker.
        unsafe { RoInitialize(mode)? };
        Ok(Self(PhantomData))
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: Each guard is dropped on the thread that initialized WinRT.
        unsafe { RoUninitialize() };
    }
}

pub(crate) struct ScreenFrame {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) bgra: Vec<u8>,
}

pub(crate) struct ScreenCapture {
    frames: mpsc::Receiver<ScreenFrame>,
    finished: Option<oneshot::Receiver<Result<()>>>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::Thread>,
}

impl ScreenSelection {
    #[cfg(test)]
    pub(crate) fn fixture(monitor: bool) -> (Self, mpsc::Sender<ScreenFrame>) {
        let (sender, frames) = mpsc::channel(1);
        (
            Self {
                source: Source::Fixture(frames),
                monitor,
            },
            sender,
        )
    }

    pub(crate) fn is_monitor(&self) -> bool {
        self.monitor
    }

    pub(crate) fn start(self, fps: u16) -> Result<ScreenCapture> {
        #[cfg(not(test))]
        let Source::Desktop(item) = self.source;
        #[cfg(test)]
        let item = match self.source {
            Source::Desktop(item) => item,
            Source::Fixture(frames) => {
                return Ok(ScreenCapture {
                    frames,
                    finished: None,
                    stop: Arc::new(AtomicBool::new(false)),
                    worker: None,
                });
            }
        };
        let (frame_tx, frames) = mpsc::channel(1);
        let (finish_tx, finished) = oneshot::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = stop.clone();
        let worker = thread::Builder::new()
            .name("backspace-screen-capture".into())
            .spawn(move || {
                let result = (|| {
                    let _apartment = Apartment::new(RO_INIT_MULTITHREADED)?;
                    capture(
                        item,
                        &cancelled,
                        frame_tx,
                        Duration::from_nanos(1_000_000_000 / u64::from(fps.clamp(1, 60))),
                    )
                })();
                let _ = finish_tx.send(result);
            })?
            .thread()
            .clone();
        Ok(ScreenCapture {
            frames,
            finished: Some(finished),
            stop,
            worker: Some(worker),
        })
    }
}

impl ScreenCapture {
    pub(crate) async fn next_frame(&mut self) -> Result<Option<ScreenFrame>> {
        if let Some(frame) = self.frames.recv().await {
            return Ok(Some(frame));
        }
        if let Some(finished) = self.finished.as_mut() {
            let result = finished.await;
            self.finished = None;
            result.map_err(|_| ScreenCaptureError::WorkerEnded)??;
        }
        Ok(None)
    }
}

impl Drop for ScreenCapture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = &self.worker {
            worker.unpark();
        }
    }
}

struct CaptureSession {
    session: GraphicsCaptureSession,
    pool: Direct3D11CaptureFramePool,
    closed_token: Option<i64>,
    item: GraphicsCaptureItem,
}

impl Drop for CaptureSession {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
        if let Some(token) = self.closed_token {
            let _ = self.item.RemoveClosed(token);
        }
    }
}

fn capture(
    item: GraphicsCaptureItem,
    stop: &AtomicBool,
    frames: mpsc::Sender<ScreenFrame>,
    interval: Duration,
) -> Result<()> {
    let (device, context, rt_device) = create_device()?;
    let mut size = item.Size()?;
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
        &rt_device,
        FORMAT,
        FRAME_BUFFER_COUNT,
        size,
    )?;
    let session = pool.CreateCaptureSession(&item)?;
    let mut capture = CaptureSession {
        session,
        pool,
        closed_token: None,
        item,
    };
    let closed = Arc::new(AtomicBool::new(false));
    let was_closed = closed.clone();
    let worker = thread::current();
    capture.closed_token = Some(capture.item.Closed(&TypedEventHandler::new(move |_, _| {
        was_closed.store(true, Ordering::Release);
        worker.unpark();
        Ok(())
    }))?);
    if stop.load(Ordering::Acquire) || frames.is_closed() {
        return Ok(());
    }
    capture.session.StartCapture()?;

    let mut staging = None;
    while !stop.load(Ordering::Acquire) && !closed.load(Ordering::Acquire) && !frames.is_closed() {
        let started = std::time::Instant::now();
        if let Some(frame) = newest_frame(&capture.pool)? {
            let content = frame.ContentSize()?;
            if content.Width > 0 && content.Height > 0 {
                if size != content {
                    drop(frame);
                    capture
                        .pool
                        .Recreate(&rt_device, FORMAT, FRAME_BUFFER_COUNT, content)?;
                    size = content;
                    staging = None;
                } else if let Ok(permit) = frames.try_reserve() {
                    let width = content.Width as u32;
                    let height = content.Height as u32;
                    if staging.is_none() {
                        staging = Some(readback_texture(&device, width, height)?);
                    }
                    let texture = staging.as_ref().ok_or(ScreenCaptureError::InvalidFrame)?;
                    let bgra = read_bgra(&context, &frame, texture, width, height)?;
                    permit.send(ScreenFrame {
                        width,
                        height,
                        bgra,
                    });
                }
            }
        }
        thread::park_timeout(interval.saturating_sub(started.elapsed()));
    }
    Ok(())
}

fn newest_frame(pool: &Direct3D11CaptureFramePool) -> Result<Option<Direct3D11CaptureFrame>> {
    let mut frame = None;
    for _ in 0..FRAME_BUFFER_COUNT {
        match pool.TryGetNextFrame() {
            Ok(next) => frame = Some(next),
            Err(error) if is_null_result(&error) => break,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(frame)
}

fn create_device() -> Result<(ID3D11Device, ID3D11DeviceContext, IDirect3DDevice)> {
    let mut device = None;
    let mut context = None;
    // SAFETY: Uses the default hardware adapter. Direct3D writes the COM interfaces to
    // initialized output slots that live through the call.
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            Default::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?
    };
    let device = device.ok_or_else(WindowsError::empty)?;
    let context = context.ok_or_else(WindowsError::empty)?;
    let multithreading = device.cast::<ID3D11Multithread>()?;
    let dxgi_device = device.cast::<IDXGIDevice>()?;
    // SAFETY: Enable device serialization before sharing it with the WinRT capture pool.
    let rt_device = unsafe {
        let _ = multithreading.SetMultithreadProtected(true);
        CreateDirect3D11DeviceFromDXGIDevice(&dxgi_device)?.cast::<IDirect3DDevice>()?
    };
    Ok((device, context, rt_device))
}

fn readback_texture(device: &ID3D11Device, width: u32, height: u32) -> Result<ID3D11Texture2D> {
    let description = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_STAGING,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        ..Default::default()
    };
    let mut staging = None;
    // SAFETY: The descriptor and COM output slot are valid for the duration of the call.
    unsafe { device.CreateTexture2D(&description, None, Some(&mut staging))? };
    staging.ok_or(ScreenCaptureError::InvalidFrame)
}

fn read_bgra(
    context: &ID3D11DeviceContext,
    frame: &Direct3D11CaptureFrame,
    staging: &ID3D11Texture2D,
    width: u32,
    height: u32,
) -> Result<Vec<u8>> {
    let surface = frame.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?;
    let mut description = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: The live WinRT capture surface owns a Direct3D 11 texture. GetDesc writes
    // the initialized descriptor, and the format and size are checked before copying.
    let source = unsafe {
        let texture = surface.GetInterface::<ID3D11Texture2D>()?;
        texture.GetDesc(&mut description);
        texture
    };
    if description.Width != width
        || description.Height != height
        || description.Format != DXGI_FORMAT_B8G8R8A8_UNORM
        || description.SampleDesc.Count != 1
        || description.ArraySize != 1
        || description.MipLevels != 1
    {
        return Err(ScreenCaptureError::InvalidFrame);
    }

    let mut mapping = D3D11_MAPPED_SUBRESOURCE::default();
    let row_bytes = width as usize * 4;
    let rows = height as usize;
    let mut pixels = Vec::with_capacity(row_bytes * rows);
    // SAFETY: Both resources use the same device, format and dimensions. The CPU-readable
    // staging texture is unmapped on every path after a successful Map. Each copied row
    // stays in the mapped allocation and respects D3D11's row pitch and BGRA layout.
    unsafe {
        context.CopyResource(staging, &source);
        context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapping))?;
        let pitch = mapping.RowPitch as usize;
        if !mapping.pData.is_null() && pitch >= row_bytes {
            let base = mapping.pData.cast::<u8>();
            for row in 0..rows {
                pixels.extend_from_slice(slice::from_raw_parts(base.add(row * pitch), row_bytes));
            }
        }
        context.Unmap(staging, 0);
    }
    if pixels.is_empty() {
        return Err(ScreenCaptureError::InvalidFrame);
    }
    Ok(pixels)
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{SyncSender, sync_channel};

    use windows::{
        Win32::{
            Foundation::{COLORREF, HINSTANCE, LRESULT, WPARAM},
            Graphics::Gdi::{CreateSolidBrush, DeleteObject, UpdateWindow},
            System::LibraryLoader::GetModuleHandleW,
            UI::WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
                IsWindow, MSG, PM_REMOVE, PeekMessageW, PostMessageW, PostQuitMessage,
                RegisterClassW, SW_SHOWNOACTIVATE, ShowWindow, TranslateMessage, UnregisterClassW,
                WM_CLOSE, WM_DESTROY, WNDCLASSW, WS_EX_TOPMOST, WS_OVERLAPPEDWINDOW,
            },
        },
        core::w,
    };

    use super::*;

    const FIXTURE_CLASS: PCWSTR = w!("BackspaceNativeCaptureFixture");
    const FIXTURE_BGRA: [u8; 3] = [213, 139, 12];
    const TEST_TIMEOUT: Duration = Duration::from_secs(8);

    #[test]
    #[ignore = "opens and captures a small synthetic Windows fixture window, then closes it"]
    fn captures_synthetic_window_and_ends_after_close()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let _apartment = Apartment::new(RO_INIT_SINGLETHREADED)?;
        capture_dispatcher()?;
        let mut fixture = WindowFixture::open()?;
        let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        // SAFETY: The test captures only its own dedicated fixture window, kept alive by `fixture`.
        let item = unsafe { interop.CreateForWindow(HWND(fixture.hwnd as _))? };
        let selection = ScreenSelection {
            source: Source::Desktop(item),
            monitor: false,
        };
        assert!(!selection.is_monitor());
        let mut capture = selection.start(30)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()?;
        let verify = async {
            let mut frames = 0;
            let mut sample = [0; 3];
            let captured = tokio::time::timeout(TEST_TIMEOUT, async {
                while let Some(frame) = capture.next_frame().await? {
                    frames += 1;
                    let width = frame.width as usize;
                    let height = frame.height as usize;
                    assert_eq!(frame.bgra.len(), width * height * 4);
                    let center = (width * (height / 2) + width / 2) * 4;
                    sample.copy_from_slice(&frame.bgra[center..center + 3]);
                    if sample
                        .iter()
                        .zip(FIXTURE_BGRA)
                        .all(|(sample, expected)| sample.abs_diff(expected) <= 5)
                    {
                        return Ok(());
                    }
                }
                Err(ScreenCaptureError::WorkerEnded)
            })
            .await;
            captured.map_err(|_| {
                format!("Capture returned {frames} frames, last captured BGR was {sample:?}")
            })??;
            fixture.close();
            // SAFETY: IsWindow queries the synthetic fixture's HWND without accessing its contents.
            assert!(!unsafe { IsWindow(Some(HWND(fixture.hwnd as _))) }.as_bool());
            tokio::time::timeout(TEST_TIMEOUT, async {
                while capture.next_frame().await?.is_some() {}
                Ok::<_, ScreenCaptureError>(())
            })
            .await
            .map_err(|_| "Capture did not exit after the test window closed")??;
            Ok::<_, Box<dyn std::error::Error>>(())
        };
        runtime.block_on(async {
            tokio::pin!(verify);
            let mut pump = tokio::time::interval(Duration::from_millis(10));
            loop {
                tokio::select! {
                    _ = pump.tick() => pump_messages(),
                    result = &mut verify => break result,
                }
            }
        })
    }

    fn pump_messages() {
        let mut message = MSG::default();
        // SAFETY: The test owns this thread and initializes its WinRT dispatcher.
        unsafe {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }

    struct WindowFixture {
        hwnd: isize,
        thread: Option<thread::JoinHandle<()>>,
    }

    impl WindowFixture {
        fn open() -> std::result::Result<Self, Box<dyn std::error::Error>> {
            let (sender, receiver) = sync_channel(1);
            let thread = thread::spawn(move || {
                if let Err(error) = fixture_window(&sender) {
                    let _ = sender.send(Err(error));
                }
            });
            let hwnd = receiver.recv_timeout(TEST_TIMEOUT)??;
            Ok(Self {
                hwnd,
                thread: Some(thread),
            })
        }

        fn close(&mut self) {
            if let Some(thread) = self.thread.take() {
                // SAFETY: The handle belongs to the fixture thread. Posting close lets
                // the owning thread destroy the window and end its message loop.
                let _ = unsafe {
                    PostMessageW(Some(HWND(self.hwnd as _)), WM_CLOSE, WPARAM(0), LPARAM(0))
                };
                let _ = thread.join();
            }
        }
    }

    impl Drop for WindowFixture {
        fn drop(&mut self) {
            self.close();
        }
    }

    fn fixture_window(
        ready: &SyncSender<windows::core::Result<isize>>,
    ) -> windows::core::Result<()> {
        // SAFETY: All Win32 handles are owned by this fixture thread except the module
        // handle, which refers to the test executable. The window name and class are static.
        unsafe {
            let module = HINSTANCE(GetModuleHandleW(None)?.0);
            let [blue, green, red] = FIXTURE_BGRA.map(u32::from);
            let brush = CreateSolidBrush(COLORREF(red | (green << 8) | (blue << 16)));
            if brush.is_invalid() {
                return Err(WindowsError::from_thread());
            }
            let class = WNDCLASSW {
                lpfnWndProc: Some(fixture_proc),
                hInstance: module,
                hbrBackground: brush,
                lpszClassName: FIXTURE_CLASS,
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                let error = WindowsError::from_thread();
                let _ = DeleteObject(brush.into());
                return Err(error);
            }
            let window = CreateWindowExW(
                WS_EX_TOPMOST,
                FIXTURE_CLASS,
                w!("Backspace Native Capture Fixture"),
                WS_OVERLAPPEDWINDOW,
                80,
                80,
                320,
                200,
                None,
                None,
                Some(module),
                None,
            );
            if let Ok(window) = window.as_ref() {
                let _ = ShowWindow(*window, SW_SHOWNOACTIVATE);
                let _ = UpdateWindow(*window);
                if ready.send(Ok(window.0 as isize)).is_ok() {
                    let mut message = MSG::default();
                    while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                        let _ = TranslateMessage(&message);
                        DispatchMessageW(&message);
                    }
                }
                let _ = DestroyWindow(*window);
            }
            let _ = UnregisterClassW(FIXTURE_CLASS, Some(module));
            // Windows deletes the class background brush when unregistering its class.
            window.map(|_| ())
        }
    }

    unsafe extern "system" fn fixture_proc(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // SAFETY: These arguments were supplied by the Win32 message dispatcher.
        unsafe {
            if message == WM_DESTROY {
                PostQuitMessage(0);
                LRESULT(0)
            } else {
                DefWindowProcW(window, message, wparam, lparam)
            }
        }
    }
}
