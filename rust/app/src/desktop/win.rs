use std::{
    cell::RefCell,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use eframe::egui;
use tokio::sync::watch;
use windows::{
    Win32::{
        Foundation::{
            CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, LRESULT, POINT,
            WPARAM,
        },
        System::{
            DataExchange::COPYDATASTRUCT, LibraryLoader::GetModuleHandleW, Threading::CreateMutexW,
        },
        UI::{
            Input::KeyboardAndMouse::{
                GetAsyncKeyState, HOT_KEY_MODIFIERS, MOD_NOREPEAT, RegisterHotKey,
                UnregisterHotKey, VK_CONTROL, VK_MENU, VK_SHIFT,
            },
            Shell::{
                NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_REALTIME, NIF_SHOWTIP, NIF_TIP, NIIF_NOSOUND,
                NIIF_RESPECT_QUIET_TIME, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION,
                NIN_BALLOONHIDE, NIN_BALLOONTIMEOUT, NIN_BALLOONUSERCLICK, NIN_SELECT,
                NOTIFY_ICON_DATA_FLAGS, NOTIFYICON_VERSION_4, NOTIFYICONDATAW,
                QUNS_ACCEPTS_NOTIFICATIONS, SHQueryUserNotificationState,
                SetCurrentProcessExplicitAppUserModelID, Shell_NotifyIconW,
            },
            WindowsAndMessaging::{
                AllowSetForegroundWindow, AppendMenuW, CREATESTRUCTW, CreatePopupMenu,
                CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow, DispatchMessageW,
                FindWindowW, GWLP_USERDATA, GetCursorPos, GetMessageW, GetWindowLongPtrW,
                GetWindowThreadProcessId, HICON, IsIconic, IsWindowVisible, KillTimer, LoadIconW,
                MF_STRING, MSG, PostMessageW, PostQuitMessage, RegisterClassW,
                RegisterWindowMessageW, SMTO_ABORTIFHUNG, SW_HIDE, SW_RESTORE, SendMessageTimeoutW,
                SetForegroundWindow, SetTimer, SetWindowLongPtrW, ShowWindow, ShowWindowAsync,
                TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage,
                WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CANCELMODE, WM_CLOSE, WM_CONTEXTMENU,
                WM_COPYDATA, WM_DESTROY, WM_HOTKEY, WM_LBUTTONUP, WM_NCCREATE, WM_NCDESTROY,
                WM_NULL, WM_TIMER, WNDCLASSW,
            },
        },
    },
    core::{PCWSTR, w},
};

use super::{Bindings, Hotkey, Link, Notice, Shortcut, Target};

#[cfg(not(test))]
const MUTEX_NAME: PCWSTR = w!("Local\\Backspace.Native.Desktop.v1");
#[cfg(test)]
const MUTEX_NAME: PCWSTR = w!("Local\\Backspace.Native.Desktop.test");
#[cfg(not(test))]
const WINDOW_CLASS: PCWSTR = w!("Backspace.Native.Desktop.v1");
#[cfg(test)]
const WINDOW_CLASS: PCWSTR = w!("Backspace.Native.Desktop.test");
const WINDOW_TITLE: PCWSTR = w!("Backspace Native");
const APP_ID: PCWSTR = w!("io.github.lorxray.BackspaceNative");
const COMMAND_MESSAGE: u32 = WM_APP + 1;
const TRAY_MESSAGE: u32 = WM_APP + 2;
const COPY_MAGIC: usize = 0x42534e31;
const TRAY_ID: u16 = 1;
const NOTICE_TIMER: usize = 1;
const TALK_TIMER: usize = 2;
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;

pub(super) enum Start {
    Running(Worker),
    Forwarded,
}

pub(super) enum Event {
    Visible(bool),
    Route(Link),
    Quit,
    Hotkey(Hotkey),
    PushToTalk {
        generation: u64,
        held: bool,
    },
    Tray(bool),
    Hotkeys {
        active: Bindings,
        error: Option<String>,
    },
    Activated(Target),
}

pub(super) enum Command {
    Context(egui::Context, Option<isize>),
    Hotkeys(Bindings),
    TalkSession(Option<TalkSession>),
    Notify(Notice),
    Dismiss,
}

pub(super) struct TalkSession {
    pub(super) generation: u64,
    pub(super) held: Arc<AtomicBool>,
    pub(super) control: watch::Sender<Option<crate::voice_control::Preferences>>,
}

pub(super) struct Worker {
    window: HWND,
    commands: Sender<Command>,
    pub(super) events: Receiver<Event>,
    thread: Option<JoinHandle<()>>,
    _mutex: MutexHandle,
    pub(super) tray: bool,
}

struct MutexHandle(HANDLE);

impl Drop for MutexHandle {
    fn drop(&mut self) {
        // SAFETY: this wrapper owns the mutex handle.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

impl Worker {
    pub(super) fn send(&self, command: Command) -> Result<(), String> {
        self.commands
            .send(command)
            .map_err(|_| "Системные функции Windows недоступны".to_owned())?;
        // SAFETY: the window is owned by the worker, and the message has no pointer payload.
        unsafe { PostMessageW(Some(self.window), COMMAND_MESSAGE, WPARAM(0), LPARAM(0)) }
            .map_err(|error| error.to_string())
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        // SAFETY: both messages are queued to our thread-owned window with no pointer payload.
        unsafe {
            let _ = PostMessageW(Some(self.window), WM_CANCELMODE, WPARAM(0), LPARAM(0));
            let _ = PostMessageW(Some(self.window), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        if let Some(worker) = self.thread.take() {
            let deadline = Instant::now() + Duration::from_millis(500);
            while !worker.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
            if worker.is_finished() {
                let _ = worker.join();
            }
        }
    }
}

pub(super) fn start(link: Option<&str>, bindings: Bindings) -> Result<Start, String> {
    // SAFETY: this process opens a non-inheritable named mutex with a static name.
    let mutex = unsafe { CreateMutexW(None, false, MUTEX_NAME) }
        .map(MutexHandle)
        .map_err(|error| error.to_string())?;
    // SAFETY: the preceding CreateMutexW call sets the current thread's error state.
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return forward(link).map(|()| Start::Forwarded);
    }

    // SAFETY: APP_ID is a NUL-terminated constant. This runs before the app creates a window.
    let _ = unsafe { SetCurrentProcessExplicitAppUserModelID(APP_ID) };
    let (commands, receivers) = mpsc::channel();
    let (sender, events) = mpsc::channel();
    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
    let thread = thread::Builder::new()
        .name("backspace-windows".into())
        .spawn(move || {
            run(receivers, sender, bindings, ready_tx);
        })
        .map_err(|error| error.to_string())?;
    let (window, tray) = ready_rx.recv().map_err(|error| error.to_string())??;
    Ok(Start::Running(Worker {
        window: HWND(window as *mut _),
        commands,
        events,
        thread: Some(thread),
        _mutex: mutex,
        tray,
    }))
}

fn forward(link: Option<&str>) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(4);
    let window = loop {
        // SAFETY: both class and title are NUL-terminated, static strings.
        if let Ok(window) = unsafe { FindWindowW(WINDOW_CLASS, WINDOW_TITLE) } {
            break window;
        }
        if Instant::now() >= deadline {
            return Err("Не удалось открыть уже запущенное окно Backspace".into());
        }
        thread::sleep(Duration::from_millis(50));
    };
    let mut pid = 0;
    let bytes = link.unwrap_or("").as_bytes();
    let data = COPYDATASTRUCT {
        dwData: COPY_MAGIC,
        cbData: bytes.len() as u32,
        lpData: bytes.as_ptr().cast_mut().cast(),
    };
    let mut accepted = 0;
    // SAFETY: the buffers live through Win32's synchronous cross-process copy.
    unsafe {
        GetWindowThreadProcessId(window, Some(&mut pid));
        let _ = AllowSetForegroundWindow(pid);
        let sent = SendMessageTimeoutW(
            window,
            WM_COPYDATA,
            WPARAM(0),
            LPARAM((&raw const data) as isize),
            SMTO_ABORTIFHUNG,
            1_000,
            Some(&mut accepted),
        );
        if sent.0 != 0 && accepted == 1 {
            return Ok(());
        }
    }
    Err("Запущенный Backspace не принял запрос".into())
}

struct State {
    commands: Receiver<Command>,
    events: Sender<Event>,
    context: Option<egui::Context>,
    application: Option<HWND>,
    taskbar_message: u32,
    icon: HICON,
    tray: bool,
    bindings: Bindings,
    talk_session: Option<TalkSession>,
    talk_held: Option<Shortcut>,
    notification: Option<(u16, Target)>,
    next_notice: u16,
}

impl State {
    fn emit(&self, event: Event) {
        let activate = matches!(
            event,
            Event::Visible(true) | Event::Route(_) | Event::Activated(_) | Event::Tray(false)
        );
        let quit = matches!(event, Event::Quit);
        if self.events.send(event).is_err() {
            return;
        }
        if let Some(window) = self.application {
            // SAFETY: this HWND belongs to the live app window in our process. These calls
            // can be made from its desktop worker and queue work on the app's thread.
            unsafe {
                if activate && (!IsWindowVisible(window).as_bool() || IsIconic(window).as_bool()) {
                    let _ = ShowWindowAsync(window, SW_RESTORE);
                    let _ = SetForegroundWindow(window);
                }
                if quit {
                    let _ = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
        }
        if let Some(context) = &self.context {
            context.request_repaint();
        }
    }

    fn set_hotkeys(&mut self, window: HWND, bindings: Bindings) {
        if self.bindings == bindings {
            self.emit(Event::Hotkeys {
                active: bindings,
                error: None,
            });
            return;
        }
        self.release_talk(window);
        unregister_hotkeys(window);
        let old = std::mem::take(&mut self.bindings);
        let error = match register_hotkeys(window, &bindings) {
            Ok(()) => {
                self.bindings = bindings;
                None
            }
            Err(error) => {
                unregister_hotkeys(window);
                if register_hotkeys(window, &old).is_ok() {
                    self.bindings = old;
                } else {
                    unregister_hotkeys(window);
                }
                Some(error)
            }
        };
        self.emit(Event::Hotkeys {
            active: self.bindings.clone(),
            error,
        });
    }

    fn commands(&mut self, window: HWND) {
        while let Ok(command) = self.commands.try_recv() {
            match command {
                Command::Context(context, window) => {
                    self.context = Some(context);
                    self.application = window.map(|handle| HWND(handle as *mut _));
                }
                Command::Hotkeys(bindings) => self.set_hotkeys(window, bindings),
                Command::TalkSession(session) => {
                    self.release_talk(window);
                    self.talk_session = session;
                }
                Command::Notify(notice) => self.notify(window, notice),
                Command::Dismiss => self.dismiss(window),
            }
        }
    }

    fn hotkey(&mut self, window: HWND, id: i32) {
        let Some(action) = Hotkey::ALL.into_iter().find(|action| *action as i32 == id) else {
            return;
        };
        if action != Hotkey::Talk {
            self.emit(Event::Hotkey(action));
            return;
        }
        let (Some(session), Ok(Some(chord))) = (
            &self.talk_session,
            Shortcut::parse(self.bindings.chord(action)),
        ) else {
            return;
        };
        if self.talk_held.is_some() || !chord_is_down(chord) {
            return;
        }
        // SAFETY: this timer is scoped to the worker window. Only the registered
        // chord is polled and only while a talk press is active.
        if unsafe { SetTimer(Some(window), TALK_TIMER, 25, None) } != 0 {
            self.talk_held = Some(chord);
            session.held.store(true, Ordering::Release);
            self.emit(Event::PushToTalk {
                generation: session.generation,
                held: true,
            });
        }
    }

    fn release_talk(&mut self, window: HWND) {
        if self.talk_held.take().is_none() {
            return;
        }
        // SAFETY: this timer belongs to the worker window.
        let _ = unsafe { KillTimer(Some(window), TALK_TIMER) };
        if let Some(session) = &self.talk_session {
            session.held.store(false, Ordering::Release);
            // Close the live microphone even if the hidden window has not painted yet.
            session.control.send_if_modified(|settings| {
                if let Some(settings) = settings
                    && !settings.muted
                {
                    settings.muted = true;
                    return true;
                }
                false
            });
            self.emit(Event::PushToTalk {
                generation: session.generation,
                held: false,
            });
        }
    }

    fn notify(&mut self, window: HWND, notice: Notice) {
        if self.notification.is_some() {
            return;
        }
        let id = self.next_notice;
        // SAFETY: read-only Shell query for the current desktop notification state.
        if unsafe { SHQueryUserNotificationState() }.ok() != Some(QUNS_ACCEPTS_NOTIFICATIONS) {
            return;
        }
        self.next_notice = id.checked_add(1).unwrap_or(TRAY_ID + 1);
        let mut data = icon_data(window, id, self.icon);
        if !add_icon(&mut data) {
            return;
        }
        data.uFlags = NIF_INFO | NIF_REALTIME;
        data.dwInfoFlags = NIIF_NOSOUND | NIIF_RESPECT_QUIET_TIME;
        write_wide(&mut data.szInfoTitle, &notice.title);
        write_wide(&mut data.szInfo, &notice.body);
        // SAFETY: the data lives through this Shell call and identifies our own notification.
        if unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) }.as_bool() {
            self.notification = Some((id, notice.target));
            // SAFETY: timer is scoped to the live worker window, which handles WM_TIMER.
            if unsafe { SetTimer(Some(window), NOTICE_TIMER, 60_000, None) } == 0 {
                self.dismiss(window);
            }
        } else {
            remove_icon(window, id);
        }
    }

    fn dismiss(&mut self, window: HWND) {
        if let Some((id, _)) = self.notification.take() {
            // SAFETY: this timer is scoped to our worker window.
            let _ = unsafe { KillTimer(Some(window), NOTICE_TIMER) };
            remove_icon(window, id);
        }
    }

    fn tray_event(&mut self, window: HWND, id: u16, event: u32) {
        if id == TRAY_ID {
            if matches!(event, WM_LBUTTONUP | NIN_KEYSELECT) {
                let show = self.application.is_none_or(|window| {
                    // SAFETY: this reads the window state of the app in the same process.
                    unsafe { !IsWindowVisible(window).as_bool() || IsIconic(window).as_bool() }
                });
                self.emit(Event::Visible(show));
            }
        } else if self
            .notification
            .as_ref()
            .is_some_and(|(active, _)| *active == id)
        {
            match event {
                NIN_BALLOONUSERCLICK => {
                    let Some((_, target)) = self.notification.clone() else {
                        return;
                    };
                    self.dismiss(window);
                    self.emit(Event::Activated(target));
                }
                NIN_BALLOONHIDE | NIN_BALLOONTIMEOUT => self.dismiss(window),
                _ => {}
            }
        }
    }
}

fn run(
    commands: Receiver<Command>,
    events: Sender<Event>,
    bindings: Bindings,
    ready: mpsc::SyncSender<Result<(usize, bool), String>>,
) {
    // SAFETY: a null module name requests the current executable's module handle.
    let module = match unsafe { GetModuleHandleW(PCWSTR::null()) } {
        Ok(module) => module,
        Err(error) => {
            let _ = ready.send(Err(error.to_string()));
            return;
        }
    };
    let instance = module.into();
    // SAFETY: 1 is the Win32 resource identifier emitted by build.rs.
    let icon = unsafe { LoadIconW(Some(instance), PCWSTR(std::ptr::without_provenance(1))) }
        .unwrap_or_default();
    // SAFETY: the literal is NUL-terminated, and RegisterWindowMessageW copies it.
    let taskbar_message = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    let state = RefCell::new(State {
        commands,
        events,
        context: None,
        application: None,
        taskbar_message,
        icon,
        tray: false,
        bindings: Bindings::default(),
        talk_session: None,
        talk_held: None,
        notification: None,
        next_notice: TRAY_ID + 1,
    });
    let class = WNDCLASSW {
        lpfnWndProc: Some(window_proc),
        hInstance: instance,
        lpszClassName: WINDOW_CLASS,
        ..Default::default()
    };
    // SAFETY: the class contains a valid callback and static class name.
    if unsafe { RegisterClassW(&class) } == 0 {
        let _ = ready.send(Err(windows::core::Error::from_thread().to_string()));
        return;
    }
    // SAFETY: State lives on this thread until after the window is destroyed.
    let window = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            WINDOW_CLASS,
            WINDOW_TITLE,
            WINDOW_STYLE::default(),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            Some((&raw const state).cast()),
        )
    };
    let window = match window {
        Ok(window) => window,
        Err(error) => {
            let _ = ready.send(Err(error.to_string()));
            return;
        }
    };
    let tray = add_icon(&mut icon_data(window, TRAY_ID, icon));
    {
        let mut state = state.borrow_mut();
        state.tray = tray;
        state.set_hotkeys(window, bindings);
    }
    if ready.send(Ok((window.0 as usize, tray))).is_ok() {
        let mut message = MSG::default();
        // SAFETY: the loop pumps messages on the thread that owns the worker window.
        unsafe {
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }
    // SAFETY: the state outlives window destruction even if the message loop failed.
    let _ = unsafe { DestroyWindow(window) };
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: WM_NCCREATE supplies the CREATESTRUCT from CreateWindowExW.
    // Later messages run on this same thread and retrieve the original State pointer.
    let state = unsafe {
        if message == WM_NCCREATE {
            let create = &*(lparam.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(window, GWLP_USERDATA, create.lpCreateParams as isize);
        }
        let pointer = GetWindowLongPtrW(window, GWLP_USERDATA) as *const RefCell<State>;
        if message == WM_NCDESTROY {
            SetWindowLongPtrW(window, GWLP_USERDATA, 0);
        }
        pointer.as_ref()
    };
    if message == WM_DESTROY {
        if let Some(state) = state.and_then(|state| state.try_borrow_mut().ok()) {
            let mut state = state;
            state.dismiss(window);
            state.release_talk(window);
            remove_icon(window, TRAY_ID);
            unregister_hotkeys(window);
            state.emit(Event::Tray(false));
        }
        // SAFETY: this worker owns the thread's message loop.
        unsafe { PostQuitMessage(0) };
        return LRESULT(0);
    }
    if let Some(state) = state {
        if message == TRAY_MESSAGE {
            let event = lparam.0 as u16 as u32;
            let id = (lparam.0 as usize >> 16) as u16;
            if id == TRAY_ID && event == WM_CONTEXTMENU {
                if let Some(event) = tray_menu(window)
                    && let Ok(state) = state.try_borrow()
                {
                    state.emit(event);
                }
                return LRESULT(0);
            }
        }
        // Shell and Win32 may re-enter this callback while we process a message.
        if let Ok(mut state) = state.try_borrow_mut() {
            match message {
                TRAY_MESSAGE => {
                    let event = lparam.0 as u16 as u32;
                    let id = (lparam.0 as usize >> 16) as u16;
                    state.tray_event(window, id, event);
                    return LRESULT(0);
                }
                COMMAND_MESSAGE => {
                    state.commands(window);
                    return LRESULT(0);
                }
                WM_HOTKEY => {
                    state.hotkey(window, wparam.0 as i32);
                    return LRESULT(0);
                }
                WM_TIMER if wparam.0 == NOTICE_TIMER => {
                    state.dismiss(window);
                    return LRESULT(0);
                }
                WM_TIMER if wparam.0 == TALK_TIMER => {
                    if state.talk_held.is_some_and(|chord| !chord_is_down(chord)) {
                        state.release_talk(window);
                    }
                    return LRESULT(0);
                }
                WM_COPYDATA => {
                    // SAFETY: WM_COPYDATA provides a synchronous, system-owned copy of the input.
                    let message = unsafe { receive_link(lparam) };
                    if let Some(link) = message {
                        state.emit(Event::Route(link));
                        return LRESULT(1);
                    }
                    return LRESULT(0);
                }
                restart if restart != 0 && restart == state.taskbar_message => {
                    state.dismiss(window);
                    state.tray = add_icon(&mut icon_data(window, TRAY_ID, state.icon));
                    state.emit(Event::Tray(state.tray));
                    return LRESULT(0);
                }
                _ => {}
            }
        }
    }
    // SAFETY: unhandled window messages are forwarded with their original arguments.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

unsafe fn receive_link(lparam: LPARAM) -> Option<Link> {
    // SAFETY: the caller identified a WM_COPYDATA callback from Windows.
    let data = unsafe { (lparam.0 as *const COPYDATASTRUCT).as_ref()? };
    let len = data.cbData as usize;
    if data.dwData != COPY_MAGIC || len > super::MAX_LINK {
        return None;
    }
    if len == 0 {
        return Some(Link::Show);
    }
    if data.lpData.is_null() {
        return None;
    }
    // SAFETY: WM_COPYDATA provides cbData readable bytes for the duration of this dispatch.
    let bytes = unsafe { std::slice::from_raw_parts(data.lpData.cast(), len) };
    Link::parse(std::str::from_utf8(bytes).ok()?)
}

fn register_hotkeys(window: HWND, bindings: &Bindings) -> Result<(), String> {
    for action in Hotkey::ALL {
        let value = bindings.chord(action);
        let Some(combo) = Shortcut::parse(value)? else {
            continue;
        };
        // SAFETY: our worker owns the HWND and uses stable, unique hotkey IDs.
        unsafe {
            RegisterHotKey(
                Some(window),
                action as i32,
                HOT_KEY_MODIFIERS(combo.modifiers) | MOD_NOREPEAT,
                combo.key,
            )
        }
        .map_err(|error| format!("Не удалось назначить {value}: {error}"))?;
    }
    Ok(())
}

fn unregister_hotkeys(window: HWND) {
    // SAFETY: the IDs are used only for our worker window's shortcuts.
    unsafe {
        for action in Hotkey::ALL {
            let _ = UnregisterHotKey(Some(window), action as i32);
        }
    }
}

fn chord_is_down(chord: Shortcut) -> bool {
    // SAFETY: GetAsyncKeyState reads the current state of an explicitly registered key.
    let down = |key| unsafe { GetAsyncKeyState(key) } < 0;
    down(chord.key as i32)
        && [(1, VK_MENU), (2, VK_CONTROL), (4, VK_SHIFT)]
            .into_iter()
            .all(|(flag, key)| chord.modifiers & flag == 0 || down(i32::from(key.0)))
}

fn icon_data(window: HWND, id: u16, icon: HICON) -> NOTIFYICONDATAW {
    let mut data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: u32::from(id),
        uFlags: NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP,
        uCallbackMessage: TRAY_MESSAGE,
        hIcon: icon,
        ..Default::default()
    };
    if !icon.is_invalid() {
        data.uFlags |= NIF_ICON;
    }
    write_wide(&mut data.szTip, "Backspace");
    data
}

fn write_wide<const N: usize>(destination: &mut [u16; N], text: &str) {
    let mut offset = 0;
    for character in text.chars().filter(|character| *character != '\0') {
        let mut buffer = [0; 2];
        let encoded = character.encode_utf16(&mut buffer);
        if offset + encoded.len() >= N {
            break;
        }
        destination[offset..offset + encoded.len()].copy_from_slice(encoded);
        offset += encoded.len();
    }
}

fn add_icon(data: &mut NOTIFYICONDATAW) -> bool {
    // SAFETY: data has a complete NOTIFYICONDATAW with the live HWND and icon.
    unsafe {
        if !Shell_NotifyIconW(NIM_ADD, data).as_bool() {
            return false;
        }
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        if !Shell_NotifyIconW(NIM_SETVERSION, data).as_bool() {
            let _ = Shell_NotifyIconW(NIM_DELETE, data);
            return false;
        }
        true
    }
}

fn remove_icon(window: HWND, id: u16) {
    let data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: u32::from(id),
        uFlags: NOTIFY_ICON_DATA_FLAGS::default(),
        ..Default::default()
    };
    // SAFETY: the request identifies an icon belonging to this worker window.
    let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &data) };
}

fn tray_menu(window: HWND) -> Option<Event> {
    // SAFETY: the menu and worker window are both owned by the current thread.
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        let mut position = POINT::default();
        let event = if AppendMenuW(menu, MF_STRING, 1, w!("Открыть Backspace")).is_ok()
            && AppendMenuW(menu, MF_STRING, 2, w!("Выйти")).is_ok()
            && GetCursorPos(&mut position).is_ok()
        {
            // Foreground ownership lets the menu close when the user clicks elsewhere.
            let _ = SetForegroundWindow(window);
            match TrackPopupMenu(
                menu,
                TPM_NONOTIFY | TPM_RETURNCMD | TPM_RIGHTBUTTON,
                position.x,
                position.y,
                None,
                window,
                None,
            )
            .0
            {
                1 => Some(Event::Route(Link::Show)),
                2 => Some(Event::Quit),
                _ => None,
            }
        } else {
            None
        };
        let _ = DestroyMenu(menu);
        let _ = PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = ShowWindow(window, SW_HIDE);
        event
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_instance_accepts_a_native_protocol_redirect() -> Result<(), String> {
        let Start::Running(worker) = start(None, Bindings::default())? else {
            return Err("the desktop fixture unexpectedly found another instance".into());
        };
        assert!(matches!(
            start(Some("backspace://channel/123/456"), Bindings::default())?,
            Start::Forwarded
        ));
        let deadline = Instant::now() + Duration::from_secs(2);
        while let Ok(event) = worker
            .events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            if let Event::Route(link) = event {
                assert_eq!(
                    link,
                    Link::Channel {
                        space: "123".into(),
                        channel: "456".into()
                    }
                );
                return Ok(());
            }
        }
        Err("the first instance did not receive the activation".into())
    }
}
