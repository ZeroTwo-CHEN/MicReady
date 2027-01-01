#![windows_subsystem = "windows"]
mod audio;
mod preference;
mod startup;
mod watch;

use std::{
    cell::{Cell, RefCell},
    time::{Duration, Instant},
};
use windows::{
    core::{w, Error, Result, HRESULT, PCWSTR},
    Win32::{
        Foundation::*,
        System::{Com::*, LibraryLoader::GetModuleHandleW, Threading::CreateMutexW},
        UI::{Shell::*, WindowsAndMessaging::*},
    },
};

const CLASS: PCWSTR = w!("MicReady.Tray");
const TITLE: PCWSTR = w!("MicReady · 麦克风保活");
const SELECT_DEFAULT: i32 = 100;
const SELECT_FIRST: i32 = 101;
const TRAY: u32 = WM_APP + 1;
const MENU: u32 = WM_APP + 2;
const STATUS: u32 = WM_APP + 3;
const PAUSE: u32 = WM_APP + 4;
const RESUME: u32 = WM_APP + 5;
const DEFAULT_CHANGED: u32 = WM_APP + 6;
const WAKE: u32 = WM_APP + 7;
const TIMER: usize = 1;
const RETRY_MS: u32 = 4000;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Active = 10,
    Paused = 11,
    Waiting = 12,
    Starting = 13,
}
enum Action {
    Tick,
    Pause,
    Resume,
    Select(Option<audio::Device>),
    Wake,
}

struct Audio {
    watcher: Option<watch::Watch>,
    default_changed: bool,
    error: Option<HRESULT>,
    target: Option<audio::Device>,
    check_default: Instant,
    stream: Option<audio::Stream>,
    mode: Mode,
    last: Instant,
}
impl Audio {
    fn new() -> Self {
        Self {
            watcher: None,
            default_changed: false,
            error: None,
            target: None,
            check_default: Instant::now(),
            stream: None,
            mode: Mode::Waiting,
            last: Instant::now(),
        }
    }
    fn delay(&self) -> u32 {
        match self.mode {
            Mode::Paused => 0,
            Mode::Waiting => RETRY_MS,
            Mode::Starting | Mode::Active => self
                .stream
                .as_ref()
                .map_or(audio::START_MS, audio::Stream::interval_ms),
        }
    }

    fn reset(&mut self, action: Action) {
        match action {
            Action::Tick => return,
            Action::Pause => self.mode = Mode::Paused,
            Action::Resume if self.mode == Mode::Paused => self.mode = Mode::Waiting,
            Action::Resume => return,
            Action::Select(target) => self.target = target,
            Action::Wake => {}
        }
        self.stream = None;
        self.watcher = None;
        self.default_changed = false;
        self.error = None;
        if self.mode != Mode::Paused {
            self.mode = Mode::Waiting;
        }
    }

    fn poll(&mut self, hwnd: HWND) -> Result<()> {
        if self.mode == Mode::Paused {
            return Ok(());
        }
        // Coalesce endpoint notifications until the next audio tick. If registration
        // failed, keep checking the default every four seconds as before.
        if self.stream.is_some()
            && self.target.is_none()
            && (self.default_changed
                || self.check_default.elapsed()
                    >= Duration::from_secs(if self.watcher.is_some() { 60 } else { 4 }))
        {
            self.check_default = Instant::now();
            self.default_changed = false;
            let id = audio::default_id()?;
            if self.stream.as_ref().is_some_and(|s| s.device.id != id) {
                self.stream = None;
            }
        }
        if let Some(stream) = &mut self.stream {
            if stream.drain()? {
                self.last = Instant::now();
                self.mode = Mode::Active;
            } else if self.last.elapsed() >= Duration::from_secs(3) {
                return Err(ERROR_TIMEOUT.to_hresult().into());
            }
        } else {
            if self.target.is_none() && self.watcher.is_none() {
                self.watcher = watch::Watch::register(hwnd).ok();
            }
            self.default_changed = false;
            self.stream = Some(audio::Stream::open(self.target.as_ref())?);
            self.last = Instant::now();
            self.check_default = self.last;
            self.mode = Mode::Starting;
        }
        Ok(())
    }
}
thread_local! {
    static AUDIO:RefCell<Audio>=RefCell::new(Audio::new());
    static TIMER_MS:Cell<u32>=const {Cell::new(0)};
    static RESTART:Cell<u32>=const {Cell::new(0)};
    static REGISTERED:Cell<bool>=const {Cell::new(false)};
    static OPEN_MENU:Cell<bool>=const {Cell::new(false)};
}
fn mode() -> Mode {
    AUDIO.with(|a| a.try_borrow().map(|x| x.mode).unwrap_or(Mode::Starting))
}
fn fill(dest: &mut [u16], text: &str) {
    let mut n = 0;
    for ch in text.chars() {
        if n + ch.len_utf16() >= dest.len() {
            break;
        }
        n += ch.encode_utf16(&mut dest[n..]).len();
    }
}

fn current_name() -> String {
    AUDIO.with(|a| {
        let Ok(state) = a.try_borrow() else {
            return "输入设备".into();
        };
        let current = state
            .stream
            .as_ref()
            .map(|s| &s.device)
            .or(state.target.as_ref());
        current
            .map(|d| d.name.clone())
            .unwrap_or_else(|| "系统默认麦克风".into())
    })
}

fn select(hwnd: HWND, target: Option<audio::Device>) -> Result<()> {
    preference::save(target.as_ref())?;
    refresh(hwnd, Action::Select(target));
    Ok(())
}

fn waiting_text(code: HRESULT) -> String {
    use windows::Win32::Media::Audio::*;
    let reason = match code {
        E_ACCESSDENIED => "麦克风访问被拒绝",
        AUDCLNT_E_DEVICE_IN_USE => "设备被占用",
        AUDCLNT_E_SERVICE_NOT_RUNNING => "音频服务未运行",
        AUDCLNT_E_DEVICE_INVALIDATED => "设备已失效",
        c if c == ERROR_NOT_FOUND.to_hresult() => "找不到录音设备",
        c if c == ERROR_TIMEOUT.to_hresult() => "未收到音频数据",
        _ => "麦克风连接或读取失败",
    };
    format!("{reason} (0x{:08X})，将自动重试", code.0 as u32)
}

fn notify(hwnd: HWND, balloon: bool) {
    let waiting;
    let (icon, text) = match mode() {
        Mode::Paused => (include_bytes!("../paused.ico"), "已暂停，已释放麦克风"),
        Mode::Waiting => {
            waiting = AUDIO
                .with(|a| a.try_borrow().ok().and_then(|s| s.error))
                .map(waiting_text)
                .unwrap_or_else(|| "等待麦克风，将自动重试".to_owned());
            (include_bytes!("../retry.ico"), waiting.as_str())
        }
        Mode::Starting => (include_bytes!("../active.ico"), "正在连接"),
        Mode::Active => (include_bytes!("../active.ico"), "保活中，右键管理"),
    };
    unsafe {
        let size = GetSystemMetrics(SM_CXSMICON);
        let Ok(image) =
            CreateIconFromResourceEx(&icon[22..], true, 0x30000, size, size, LR_DEFAULTCOLOR)
        else {
            return;
        };
        let mut n = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: TRAY,
            hIcon: image,
            ..Default::default()
        };
        fill(
            &mut n.szTip,
            &format!("MicReady · {text}\n{}", current_name()),
        );
        if balloon {
            n.uFlags |= NIF_INFO;
            n.dwInfoFlags = NIIF_INFO;
            fill(&mut n.szInfoTitle, "MicReady · 麦克风保活");
            fill(
                &mut n.szInfo,
                &format!("右键选择麦克风，双击暂停或恢复。\n{}", current_name()),
            );
        }
        let action = if REGISTERED.get() {
            NIM_MODIFY
        } else {
            NIM_ADD
        };
        let ok = Shell_NotifyIconW(action, &n).as_bool()
            || (action == NIM_MODIFY && Shell_NotifyIconW(NIM_ADD, &n).as_bool());
        REGISTERED.set(ok);
        let _ = DestroyIcon(image);
    }
}
fn refresh(hwnd: HWND, action: Action) {
    let force = !matches!(action, Action::Tick);
    let Some((delay, changed)) = AUDIO.with(|a| {
        let mut state = a.try_borrow_mut().ok()?;
        let before = (state.mode, state.error);
        state.reset(action);
        state.error = match state.poll(hwnd) {
            Ok(()) => None,
            Err(err) => {
                state.stream = None;
                state.mode = Mode::Waiting;
                Some(err.code())
            }
        };
        Some((state.delay(), before != (state.mode, state.error)))
    }) else {
        return;
    };

    // Timer policy is independent of the icon. A failed selection must replace
    // the active timer even if the resulting tray state looks unchanged.
    if delay != TIMER_MS.get() || (force && delay != 0) {
        unsafe {
            if delay == 0 {
                let _ = KillTimer(hwnd, TIMER);
            } else if SetTimer(hwnd, TIMER, delay, None) == 0 {
                PostQuitMessage(2);
                return;
            }
        }
        TIMER_MS.set(delay);
    }
    if changed || force || !REGISTERED.get() {
        notify(hwnd, false);
    }
}

fn label(name: &str) -> String {
    name.replace(['\n', '\r', '\t'], " ").replace('&', "&&")
}
unsafe fn item(m: HMENU, flags: MENU_ITEM_FLAGS, id: usize, name: &str) -> Result<()> {
    let wide: Vec<_> = label(name).encode_utf16().chain([0]).collect();
    AppendMenuW(m, flags, id, PCWSTR(wide.as_ptr()))
}

unsafe fn inputs(m: HMENU, devices: &[audio::Device]) -> Result<()> {
    let selected = AUDIO.with(|a| a.borrow().target.clone());
    let current_default = audio::default_id().ok();
    let current_name = devices
        .iter()
        .find(|d| Some(&d.id) == current_default.as_ref());
    let default_text = match current_name {
        Some(d) => format!("跟随系统默认（{}）", d.name),
        None => "跟随系统默认".into(),
    };
    let check = |yes: bool| if yes { MF_CHECKED } else { MF_STRING };
    item(
        m,
        check(selected.is_none()),
        SELECT_DEFAULT as usize,
        &default_text,
    )?;
    AppendMenuW(m, MF_SEPARATOR, 0, None)?;
    if let Some(d) = &selected {
        if !devices.iter().any(|x| x.id == d.id) {
            item(
                m,
                MF_CHECKED | MF_GRAYED,
                0,
                &format!("{}（未连接）", d.name),
            )?;
        }
    }
    if devices.is_empty() {
        item(m, MF_GRAYED, 0, "没有可用的录音设备")?;
    }
    for (i, d) in devices.iter().enumerate() {
        let mut name = d.name.clone();
        if devices.iter().filter(|other| other.name == d.name).count() > 1 {
            let index = devices[..i]
                .iter()
                .filter(|other| other.name == d.name)
                .count()
                + 1;
            name.push_str(&format!(" · {index}"));
        }
        let checked = selected.as_ref().is_some_and(|x| x.id == d.id);
        item(m, check(checked), SELECT_FIRST as usize + i, &name)?;
    }
    Ok(())
}
unsafe fn menu(hwnd: HWND) -> Result<()> {
    if OPEN_MENU.get() {
        return Ok(());
    }
    let m = CreatePopupMenu()?;
    OPEN_MENU.set(true);
    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let caption = match mode() {
        Mode::Active => w!("MicReady  ·  保活中"),
        Mode::Starting => w!("MicReady  ·  正在连接"),
        Mode::Paused => w!("MicReady  ·  已暂停"),
        Mode::Waiting => w!("MicReady  ·  等待设备或使用权限"),
    };
    let paused = mode() == Mode::Paused;
    let _ = AppendMenuW(m, MF_GRAYED, 0, caption);
    let _ = item(m, MF_GRAYED, 0, &current_name());
    let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
    let devices = audio::list().unwrap_or_default();
    if let Ok(sub) = CreatePopupMenu() {
        if inputs(sub, &devices).is_err()
            || AppendMenuW(m, MF_POPUP, sub.0 as usize, w!("选择麦克风")).is_err()
        {
            let _ = DestroyMenu(sub);
        }
    }
    let _ = AppendMenuW(
        m,
        MF_STRING,
        1,
        if paused {
            w!("恢复保活")
        } else {
            w!("暂停并释放麦克风")
        },
    );
    let _ = AppendMenuW(
        m,
        if startup::enabled() {
            MF_CHECKED
        } else {
            MF_STRING
        },
        2,
        w!("登录 Windows 时自动保活"),
    );
    let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
    let _ = AppendMenuW(m, MF_STRING, 3, w!("退出 MicReady"));
    let _ = SetForegroundWindow(hwnd);
    let choice = TrackPopupMenu(
        m,
        TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
        pt.x,
        pt.y,
        0,
        hwnd,
        None,
    )
    .0;
    let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
    let _ = DestroyMenu(m);
    OPEN_MENU.set(false);
    match choice {
        1 => refresh(
            hwnd,
            if paused {
                Action::Resume
            } else {
                Action::Pause
            },
        ),
        2 => {
            if startup::toggle().is_err() {
                MessageBoxW(hwnd, w!("无法更改登录自启设置。"), TITLE, MB_ICONERROR);
            }
        }
        3 => PostQuitMessage(0),
        n if n >= SELECT_DEFAULT => {
            let next = if n == SELECT_DEFAULT {
                None
            } else {
                let Some(d) = devices.get((n - SELECT_FIRST) as usize) else {
                    return Ok(());
                };
                Some(d.clone())
            };
            if select(hwnd, next).is_err() {
                MessageBoxW(
                    hwnd,
                    w!("无法保存麦克风选择，已保留之前的设置。"),
                    TITLE,
                    MB_ICONERROR,
                );
            }
        }
        _ => {}
    }
    Ok(())
}
unsafe extern "system" fn window(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER if wp.0 == TIMER => refresh(hwnd, Action::Tick),
        DEFAULT_CHANGED => AUDIO.with(|a| {
            if let Ok(mut state) = a.try_borrow_mut() {
                if state.target.is_none() && state.mode != Mode::Paused {
                    state.default_changed = true;
                }
            }
        }),
        WM_POWERBROADCAST if wp.0 == PBT_APMRESUMEAUTOMATIC as usize => {
            // Keep the broadcast handler short. Re-open on our normal message loop.
            let _ = PostMessageW(hwnd, WAKE, WPARAM(0), LPARAM(0));
            return LRESULT(1);
        }
        WAKE => refresh(hwnd, Action::Wake),
        STATUS => return LRESULT(mode() as isize),
        PAUSE => refresh(hwnd, Action::Pause),
        RESUME => refresh(hwnd, Action::Resume),
        MENU => {
            let _ = menu(hwnd);
        }
        TRAY => match lp.0 as u32 {
            WM_RBUTTONUP => {
                let _ = menu(hwnd);
            }
            WM_LBUTTONDBLCLK => refresh(
                hwnd,
                if mode() == Mode::Paused {
                    Action::Resume
                } else {
                    Action::Pause
                },
            ),
            _ => {}
        },
        WM_CLOSE | WM_ENDSESSION if msg == WM_CLOSE || wp.0 != 0 => PostQuitMessage(0),
        _ if msg != 0 && msg == RESTART.get() => {
            REGISTERED.set(false);
            notify(hwnd, false);
        }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

unsafe fn run() -> Result<i32> {
    let arg = std::env::args().nth(1).unwrap_or_default();
    if arg == "--list" {
        for d in audio::list()? {
            println!("{}\t{}", d.id, d.name);
        }
        return Ok(0);
    }
    let action = match arg.as_str() {
        "/status" => STATUS,
        "/pause" => PAUSE,
        "/resume" => RESUME,
        "/exit" => WM_CLOSE,
        "/tray" => WM_NULL,
        "--select" => SELECT_DEFAULT as u32,
        "" => MENU,
        _ => return Ok(1),
    };
    let mutex = CreateMutexW(None, false, w!("Local\\MicReady.Tray"))?;
    if GetLastError() == ERROR_ALREADY_EXISTS {
        let _ = CloseHandle(mutex);
        if arg == "--select" {
            return Ok(16);
        }
        let target = FindWindowW(CLASS, None)?;
        if action == STATUS {
            let mut reply = 0;
            let ok = SendMessageTimeoutW(
                target,
                STATUS,
                WPARAM(0),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                1500,
                Some(&mut reply),
            );
            return Ok(if ok.0 == 0 { 15 } else { reply as i32 });
        }
        PostMessageW(target, action, WPARAM(0), LPARAM(0))?;
        return Ok(0);
    }
    if arg == "--select" {
        let Some(key) = std::env::args().nth(2) else {
            return Ok(1);
        };
        if key == "default" {
            preference::save(None)?;
        } else {
            let Some(d) = audio::list()?
                .into_iter()
                .find(|d| d.id.eq_ignore_ascii_case(&key))
            else {
                return Ok(17);
            };
            preference::save(Some(&d))?;
        }
        let _ = CloseHandle(mutex);
        return Ok(0);
    }
    if !matches!(action, MENU | WM_NULL) {
        let _ = CloseHandle(mutex);
        return Ok(14);
    }
    let target = match preference::read() {
        Ok(selected) => selected,
        Err(_) => {
            MessageBoxW(
                None,
                w!("无法读取麦克风设置，未打开任何设备。请用 --select default 重置设置。"),
                TITLE,
                MB_ICONERROR,
            );
            return Ok(2);
        }
    };
    AUDIO.with(|a| a.borrow_mut().target = target);
    let instance = HINSTANCE(GetModuleHandleW(None)?.0);
    let wc = WNDCLASSW {
        lpfnWndProc: Some(window),
        hInstance: instance,
        lpszClassName: CLASS,
        ..Default::default()
    };
    if RegisterClassW(&wc) == 0 {
        return Err(Error::from_win32());
    }
    RESTART.set(RegisterWindowMessageW(w!("TaskbarCreated")));
    let hwnd = CreateWindowExW(
        WS_EX_TOOLWINDOW,
        CLASS,
        TITLE,
        WS_POPUP,
        0,
        0,
        0,
        0,
        None,
        None,
        instance,
        None,
    )?;
    refresh(hwnd, Action::Resume);
    if action == MENU {
        notify(hwnd, true);
    }
    let mut msg = MSG::default();
    while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    let _ = KillTimer(hwnd, TIMER);
    AUDIO.with(|a| a.borrow_mut().reset(Action::Pause));
    let n = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    };
    let _ = Shell_NotifyIconW(NIM_DELETE, &n);
    let _ = DestroyWindow(hwnd);
    let _ = CloseHandle(mutex);
    Ok(msg.wParam.0 as i32)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selection_and_wake_respect_pause() {
        let mut audio = Audio::new();
        audio.reset(Action::Pause);
        audio.reset(Action::Select(Some(audio::Device {
            id: "test".into(),
            name: "input".into(),
        })));
        audio.reset(Action::Wake);
        assert_eq!(audio.delay(), 0);
        assert_eq!(audio.target.as_ref().unwrap().id, "test");
        audio.reset(Action::Resume);
        assert_eq!(audio.delay(), RETRY_MS);
    }

    #[test]
    fn failed_selection_uses_slow_timer() {
        let mut audio = Audio::new();
        audio.mode = Mode::Starting;
        assert_eq!(audio.delay(), 250);
        audio.reset(Action::Select(None));
        assert_eq!(audio.delay(), 4000);
        audio.reset(Action::Select(None));
        assert_eq!(audio.delay(), 4000);
    }

    #[test]
    fn error_status_contains_hresult() {
        assert!(waiting_text(E_ACCESSDENIED).contains("0x80070005"));
        assert!(waiting_text(ERROR_TIMEOUT.to_hresult()).contains("未收到音频数据"));
    }

    #[test]
    fn menu_names_are_literal() {
        assert_eq!(label("A&B\tMic"), "A&&B Mic");
    }
    #[test]
    fn tooltip_keeps_terminator_and_surrogate_pairs() {
        let mut buf = [0u16; 4];
        fill(&mut buf, "ab🎤");
        assert_eq!(buf, [97, 98, 0, 0]);
    }
}
fn main() {
    unsafe {
        if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_err() {
            std::process::exit(2)
        }
        let code = run().unwrap_or(2);
        CoUninitialize();
        std::process::exit(code);
    }
}
