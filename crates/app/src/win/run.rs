//! knobTrac as a tray app: Raw Input from the knob → Controller → actions and overlays.
//!
//! Threads:
//! * main: one hidden window receiving WM_INPUT, device changes, hotkeys, timers, clipboard
//!   updates, tray clicks and overlay clicks. It owns all app state, the overlays and the tray.
//! * hook: the low-level keyboard hook (installed once knob control is on), reads atomic flags.
//! * executor: performs keystrokes and brightness so the main loop never waits on them.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::time::Instant;

use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::DataExchange::AddClipboardFormatListener;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
};
use windows_sys::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER,
    RIDEV_DEVNOTIFY, RIDEV_INPUTSINK, RID_INPUT, RIM_TYPEHID,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, KillTimer, MessageBoxW,
    PostMessageW, PostQuitMessage, RegisterClassExW, RegisterWindowMessageW, SetTimer,
    TranslateMessage, GIDC_ARRIVAL, HICON, IDYES, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK,
    MB_YESNO, MSG, SW_SHOWNORMAL, WM_CLIPBOARDUPDATE, WM_HOTKEY, WM_INPUT, WM_INPUT_DEVICE_CHANGE,
    WM_LBUTTONUP, WM_RBUTTONUP, WM_TIMER, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_POPUP,
};

use super::clipboard::{ClipHistory, ClipKind};
use super::launcher::IconCache;
use super::overlay::{Overlay, PanelHit, WM_APP_PICK};
use super::system::{self, log};
use super::tray::{self, Menu, Tray, WM_TRAY};
use super::{brightness, foreground, hook, inject, launcher, rawinput, wide};
use crate::render::{self, Glyph, Panel, Rgb, Row, RowIcon, Theme};
use knobtrac_core::controller::{Command, Controller};
use knobtrac_core::device::{DeviceIdentity, RouteState};
use knobtrac_core::engine::{
    classify_foreground, Action, ClickAction, Context, Foreground, ListEvent, ListKind,
};
use knobtrac_core::hotkey::{Hotkey, EMERGENCY_PAUSE, EMERGENCY_QUIT, FALLBACK_PICKER_HOTKEYS};
use knobtrac_core::settings::{self, InputMethod, LoadOutcome, Settings, SETTINGS_FILE};
use knobtrac_core::Mode;

const HOTKEY_PAUSE: i32 = 1;
const HOTKEY_QUIT: i32 = 2;
const HOTKEY_PICKER: i32 = 3;

const TIMER_HUD_HOLD: usize = 10;
const TIMER_HUD_FADE: usize = 11;
const TIMER_PICKER: usize = 12;
const TIMER_LIST: usize = 13;
const TIMER_CLICK: usize = 14;
const TIMER_PASTE: usize = 15;
const FADE_TICK_MS: u32 = 16;
const FADE_STEP: u8 = 22; // ≈190 ms from opaque to hidden

/// Posted by the brightness worker: wParam = level 0–100, or one of the codes below.
const WM_APP_BRIGHTNESS: u32 = WM_APP_PICK + 1;
const BRIGHTNESS_UNSUPPORTED: usize = 255;
const BRIGHTNESS_FAILED: usize = 254;
/// The window switcher lets go of Alt after this long without turning (selects the window).
const ALT_RELEASE_MS: u128 = 1500;

// Tray menu ids.
const ID_MODE: u32 = 100; // + index into the enabled modes
const ID_PAUSE: u32 = 200;
const ID_CONTROL: u32 = 201;
const ID_ADD_APP: u32 = 300;
const ID_REMOVE_APP: u32 = 310; // + index
const ID_OPT_DOUBLE: u32 = 400;
const ID_OPT_PRESS_TURN: u32 = 401;
const ID_OPT_HUD: u32 = 402;
const ID_OPT_AUTOSTART: u32 = 403;
const ID_DETECT: u32 = 404;
const ID_CLEAR_CLIPS: u32 = 405;
const ID_OPEN_SETTINGS: u32 = 500;
const ID_OPEN_LOG: u32 = 501;
const ID_QUIT: u32 = 900;

/// Whether knob control is on: the hook blocks keys and actions are really sent.
static LIVE: AtomicBool = AtomicBool::new(false);
/// Explorer broadcasts this when it restarts; the tray icon must be added again.
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

struct App {
    hwnd: HWND,
    started: Instant,
    settings: Settings,
    settings_path: PathBuf,
    controller: Controller,
    overlay: Option<Overlay>,
    tray: Option<Tray>,
    icon_on: HICON,
    icon_paused: HICON,
    exec: Sender<Action>,
    preparsed: HashMap<usize, Option<Vec<u64>>>,
    hook_installed: bool,
    detecting: bool,
    clips: ClipHistory,
    launcher_idx: usize,
    icons: IconCache,
    picker_hotkey: Option<Hotkey>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

fn settings_path() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("knobTrac")
        .join(SETTINGS_FILE)
}

fn parse_device(s: &str) -> Option<DeviceIdentity> {
    let (v, p) = s.split_once(':')?;
    Some(DeviceIdentity {
        vendor_id: u16::from_str_radix(v.trim(), 16).ok()?,
        product_id: u16::from_str_radix(p.trim(), 16).ok()?,
        usage_page: 0x0C,
        usage: 0x01,
    })
}

fn mods(h: &Hotkey) -> HOT_KEY_MODIFIERS {
    let mut m = MOD_NOREPEAT;
    if h.ctrl {
        m |= MOD_CONTROL;
    }
    if h.alt {
        m |= MOD_ALT;
    }
    if h.shift {
        m |= MOD_SHIFT;
    }
    if h.win {
        m |= MOD_WIN;
    }
    m
}

fn message_box(hwnd: HWND, text: &str, flags: u32) -> i32 {
    let (t, c) = (wide(text), wide("knobTrac"));
    // SAFETY: NUL-terminated strings.
    unsafe { MessageBoxW(hwnd, t.as_ptr(), c.as_ptr(), flags) }
}

const USAGE: &str = "knobTrac — turn a USB volume knob into a multi-mode controller (runs in the tray)

  knobtrac [--device VID:PID] [--live | --dry-run] [--hotkey \"Ctrl+Alt+N\"] [--press-turn-picker] [--console]

  --device VID:PID     Use this knob instead of detecting it (find it with knobtrac-diag identify)
  --live               Turn knob control on for this run
  --dry-run            Overlay only: nothing is blocked or sent
  --hotkey KEYS        Shortcut that opens the mode picker
  --press-turn-picker  Pressing and turning the knob also opens the picker
  --console            Print the log to the terminal that started knobTrac

Emergency keys: Ctrl+Alt+Shift+P pause/resume, Ctrl+Alt+Shift+Q quit.";

pub fn run() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--console") {
        system::attach_console();
    }
    system::open_log();
    let mut live_arg: Option<bool> = None;
    let mut device: Option<DeviceIdentity> = None;
    let mut hotkey_arg: Option<String> = None;
    let mut press_turn = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--live" => live_arg = Some(true),
            "--dry-run" => live_arg = Some(false),
            "--press-turn-picker" => press_turn = true,
            "--console" => {}
            "--device" => {
                i += 1;
                device = args.get(i).and_then(|s| parse_device(s));
                if device.is_none() {
                    eprintln!("--device expects VID:PID in hex, e.g. 0925:1234");
                    return 2;
                }
            }
            "--hotkey" => {
                i += 1;
                hotkey_arg = args.get(i).cloned();
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return 0;
            }
            other => {
                eprintln!("unknown argument {other}\n\n{USAGE}");
                return 2;
            }
        }
        i += 1;
    }

    if !system::single_instance() {
        message_box(null_mut(), "knobTrac is already running.\n\nLook for its icon next to the clock (you may need to click the ^ arrow).", MB_OK | MB_ICONINFORMATION);
        return 0;
    }

    // Settings: loaded if present; saved whenever they change from the tray menu.
    let path = settings_path();
    let mut s = match settings::load(&path) {
        Ok(LoadOutcome::Loaded(s)) => {
            log(&format!("settings: {}", path.display()));
            s
        }
        Ok(LoadOutcome::Recovered {
            settings,
            backup,
            reason,
        }) => {
            log(&format!(
                "settings file was unusable ({reason}); kept a copy at {} and using defaults",
                backup.display()
            ));
            settings
        }
        Ok(LoadOutcome::Defaults(s)) => s,
        Err(e) => {
            log(&format!(
                "could not read {}: {e}; using defaults",
                path.display()
            ));
            Settings::default()
        }
    };
    if let Some(d) = device {
        if s.input.device.as_ref() != Some(&d) {
            s.input.device = Some(d);
            s.input.device_path = None;
        }
    }
    if let Some(h) = hotkey_arg {
        s.picker.hotkey = h;
    }
    if press_turn {
        s.picker.press_turn_opens = true;
    }
    if let Err(e) = s.validate() {
        message_box(
            null_mut(),
            &format!("knobTrac settings are invalid:\n\n{e}"),
            MB_OK | MB_ICONINFORMATION,
        );
        return 2;
    }
    s.launch_at_login = system::autostart_enabled();
    let picker_hotkey = s.picker_hotkey().ok();
    let controller = match Controller::new(&s) {
        Ok(c) => c,
        Err(e) => {
            log(&format!("invalid mode settings: {e}"));
            return 2;
        }
    };
    let live = live_arg.unwrap_or(s.input.method == InputMethod::GlobalMediaKeys);
    LIVE.store(live, Ordering::SeqCst);

    // SAFETY: window creation and registration on this thread; all state stays on this thread.
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        TASKBAR_CREATED.store(
            RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()),
            Ordering::Relaxed,
        );

        // A hidden top-level window (never shown): it owns the tray icon and its menu, and
        // receives raw input, hotkeys, timers and clipboard updates.
        let hinst = GetModuleHandleW(null());
        let class = wide("knobTracMain");
        let mut wc: WNDCLASSEXW = zeroed();
        wc.cbSize = size_of::<WNDCLASSEXW>() as u32;
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = hinst;
        wc.lpszClassName = class.as_ptr();
        if RegisterClassExW(&wc) == 0 {
            log(&format!("RegisterClassExW failed ({})", GetLastError()));
            return 1;
        }
        let hwnd: HWND = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class.as_ptr(),
            class.as_ptr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            hinst,
            null(),
        );
        if hwnd.is_null() {
            log(&format!("CreateWindowExW failed ({})", GetLastError()));
            return 1;
        }

        // Emergency keys first: interception is never enabled without them.
        if RegisterHotKey(
            hwnd,
            HOTKEY_PAUSE,
            mods(&EMERGENCY_PAUSE),
            EMERGENCY_PAUSE.vk as u32,
        ) == 0
            || RegisterHotKey(
                hwnd,
                HOTKEY_QUIT,
                mods(&EMERGENCY_QUIT),
                EMERGENCY_QUIT.vk as u32,
            ) == 0
        {
            message_box(
                hwnd,
                "knobTrac couldn't reserve its emergency keys (Ctrl+Alt+Shift+P and Ctrl+Alt+Shift+Q). Another app may be using them, so knobTrac won't start.",
                MB_OK | MB_ICONINFORMATION,
            );
            return 1;
        }
        let mut candidates: Vec<Hotkey> = picker_hotkey.into_iter().collect();
        for f in FALLBACK_PICKER_HOTKEYS {
            if let Ok(h) = f.parse::<Hotkey>() {
                if !candidates.contains(&h) {
                    candidates.push(h);
                }
            }
        }
        let mut active_hotkey = None;
        for h in candidates {
            if RegisterHotKey(hwnd, HOTKEY_PICKER, mods(&h), h.vk as u32) != 0 {
                active_hotkey = Some(h);
                break;
            }
            log(&format!(
                "{h} is already used by another app; trying the next shortcut"
            ));
        }

        let accent = Rgb::parse(&s.overlay.accent).unwrap_or(Rgb(0x22, 0xD3, 0xEE));
        let overlay = match Overlay::new(hwnd, Theme { accent }, s.overlay.enabled) {
            Ok(o) => Some(o),
            Err(e) => {
                log(&format!("overlay unavailable ({e})"));
                None
            }
        };
        let icon_on = tray::make_icon(&render::tray_icon(32, accent, false));
        let icon_paused = tray::make_icon(&render::tray_icon(32, accent, true));
        let tray = Tray::add(hwnd, if live { icon_on } else { icon_paused }, "knobTrac");

        let exec_tx = start_executor(hwnd as usize);
        let clips = ClipHistory::new(
            s.clipboard.history as usize,
            s.clipboard.max_item_mb as usize,
        );
        let detecting = s.input.device.is_none();

        APP.with(|a| {
            *a.borrow_mut() = Some(App {
                hwnd,
                started: Instant::now(),
                settings: s,
                settings_path: path,
                controller,
                overlay,
                tray,
                icon_on,
                icon_paused,
                exec: exec_tx,
                preparsed: HashMap::new(),
                hook_installed: false,
                detecting,
                clips,
                launcher_idx: 0,
                icons: IconCache::default(),
                picker_hotkey: active_hotkey,
            })
        });

        let dev = RAWINPUTDEVICE {
            usUsagePage: 0x0C,
            usUsage: 0x01,
            dwFlags: RIDEV_INPUTSINK | RIDEV_DEVNOTIFY,
            hwndTarget: hwnd,
        };
        if RegisterRawInputDevices(&dev, 1, size_of::<RAWINPUTDEVICE>() as u32) == 0 {
            log(&format!(
                "RegisterRawInputDevices failed ({})",
                GetLastError()
            ));
            return 1;
        }
        if AddClipboardFormatListener(hwnd) == 0 {
            log("clipboard history unavailable (AddClipboardFormatListener failed)");
        }

        for inst in rawinput::present_hid() {
            with_app(|app| {
                let cmds = app.controller.device_arrived(inst);
                handle(app, cmds);
            });
        }

        with_app(|app| {
            if live {
                ensure_hook(app);
            }
            apply_policy(app);
            refresh_tray(app);
            match app.picker_hotkey {
                Some(h) => log(&format!("mode picker shortcut: {h}")),
                None => log("no picker shortcut could be registered; choose one with --hotkey"),
            }
            if app.detecting {
                log("no knob set up yet — waiting for a turn");
                if let Some(t) = &app.tray {
                    t.notify(
                        "Set up your knob",
                        "Turn your knob once and knobTrac will recognise it.",
                    );
                }
            } else {
                let detail = app
                    .picker_hotkey
                    .map(|h| format!("Mode picker: {h}"))
                    .unwrap_or_else(|| "Running in the tray".into());
                show_hud(
                    app,
                    Glyph::Mode(Mode::Volume),
                    "knobTrac ready",
                    Some(&detail),
                    None,
                );
                if !LIVE.load(Ordering::SeqCst) && live_arg.is_none() {
                    offer_control(app);
                }
            }
            log(&format!(
                "ready — knob control {}",
                if LIVE.load(Ordering::SeqCst) {
                    "on"
                } else {
                    "off (overlay only)"
                }
            ));
        });

        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    shutdown();
    0
}

/// Release everything and leave the PC exactly as before.
fn shutdown() {
    inject::release_alt();
    hook::publish(Default::default());
    with_app(|app| {
        if let Some(t) = &app.tray {
            t.remove();
        }
        tray::destroy_icon(app.icon_on);
        tray::destroy_icon(app.icon_paused);
    });
    log(&format!(
        "quit — {} key presses were blocked this session. Normal keys restored.",
        hook::BLOCKED_COUNT.load(Ordering::Relaxed)
    ));
}

/// Ask once before turning on knob control, because it blocks volume keys system-wide while
/// knobTrac is in another mode.
fn offer_control(app: &mut App) {
    if app.settings.input.method != InputMethod::Simulated {
        return;
    }
    let text = "Turn on knob control?\n\n\
        To make the knob switch tabs, scroll and so on without also changing the volume, knobTrac \
        blocks Windows' volume keys while you're in any mode other than Volume. Volume keys on other \
        devices (a keyboard, a headset) are blocked in those modes too.\n\n\
        You can turn this off any time from the tray icon, and Ctrl+Alt+Shift+P pauses it instantly.";
    if message_box(app.hwnd, text, MB_YESNO | MB_ICONQUESTION) == IDYES {
        set_live(app, true);
    } else {
        app.settings.input.method = InputMethod::Simulated;
        log("knob control left off; the overlay works but nothing is sent");
    }
}

fn set_live(app: &mut App, on: bool) {
    LIVE.store(on, Ordering::SeqCst);
    app.settings.input.method = if on {
        InputMethod::GlobalMediaKeys
    } else {
        InputMethod::Simulated
    };
    save(app);
    if on {
        ensure_hook(app);
    }
    apply_policy(app);
    refresh_tray(app);
    log(&format!("knob control {}", if on { "on" } else { "off" }));
}

fn ensure_hook(app: &mut App) {
    if app.hook_installed {
        return;
    }
    hook::set_target(app.hwnd);
    match hook::start() {
        Ok(()) => app.hook_installed = true,
        Err(e) => {
            log(&format!("could not install the keyboard hook: {e}"));
            message_box(
                app.hwnd,
                &format!("knobTrac couldn't start knob control:\n\n{e}"),
                MB_OK | MB_ICONINFORMATION,
            );
            LIVE.store(false, Ordering::SeqCst);
        }
    }
}

fn save(app: &mut App) {
    match settings::save(&app.settings_path, &app.settings) {
        Ok(()) => {}
        Err(e) => log(&format!("could not save settings: {e}")),
    }
}

/// The executor thread performs actions so the UI thread never waits on SendInput or PowerShell.
fn start_executor(hwnd: usize) -> Sender<Action> {
    let (tx, rx) = channel::<Action>();
    std::thread::spawn(move || {
        let brightness = brightness::start(move |r| {
            let code = match r {
                brightness::Report::Level(v) => v as usize,
                brightness::Report::Unsupported => BRIGHTNESS_UNSUPPORTED,
                brightness::Report::Failed(e) => {
                    log(&format!("brightness: {e}"));
                    BRIGHTNESS_FAILED
                }
            };
            // SAFETY: posting a message to our own window from another thread is allowed.
            unsafe { PostMessageW(hwnd as HWND, WM_APP_BRIGHTNESS, code, 0) };
        });
        let mut last_switch = Instant::now();
        loop {
            match rx.recv_timeout(std::time::Duration::from_millis(100)) {
                Ok(action) => {
                    if !LIVE.load(Ordering::SeqCst) {
                        log(&format!("[overlay only] would send {action}"));
                        continue;
                    }
                    match action {
                        Action::Brightness(n) => {
                            inject::release_alt();
                            let _ = brightness.send(brightness::Cmd::Adjust(n));
                        }
                        Action::Click(ClickAction::ToggleDim) => {
                            inject::release_alt();
                            let _ = brightness.send(brightness::Cmd::ToggleDim);
                        }
                        a => {
                            if matches!(a, Action::SwitchWindow(_)) {
                                last_switch = Instant::now();
                            }
                            if let Err(e) = inject::perform(a) {
                                log(&format!("could not send {a}: {e}"));
                            }
                        }
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    if inject::alt_held() && last_switch.elapsed().as_millis() >= ALT_RELEASE_MS {
                        inject::release_alt();
                    }
                }
                Err(RecvTimeoutError::Disconnected) => {
                    inject::release_alt();
                    break;
                }
            }
        }
    });
    tx
}

/// Run `f` with the app state. Uses try_borrow so a re-entrant window message can never panic.
fn with_app(f: impl FnOnce(&mut App)) {
    APP.with(|a| {
        if let Ok(mut guard) = a.try_borrow_mut() {
            if let Some(app) = guard.as_mut() {
                f(app);
            }
        }
    });
}

fn now_ms(app: &App) -> u64 {
    app.started.elapsed().as_millis() as u64
}

fn apply_policy(app: &mut App) {
    if LIVE.load(Ordering::SeqCst) {
        hook::publish(app.controller.policy());
    } else {
        hook::publish(Default::default());
    }
}

fn refresh_tray(app: &mut App) {
    let live = LIVE.load(Ordering::SeqCst);
    let paused = app.controller.is_paused();
    let state = if app.detecting {
        "turn your knob to set it up".to_string()
    } else if !matches!(app.controller.route_state(), RouteState::Bound(_)) {
        "knob not connected".to_string()
    } else if paused {
        "paused".to_string()
    } else if !live {
        format!("{} · overlay only", app.controller.mode())
    } else {
        app.controller.mode().label().to_string()
    };
    if let Some(t) = &app.tray {
        t.update(
            if live && !paused {
                app.icon_on
            } else {
                app.icon_paused
            },
            &format!("knobTrac — {state}"),
        );
    }
}

fn show_hud(app: &mut App, glyph: Glyph, title: &str, detail: Option<&str>, value: Option<u8>) {
    if let Some(o) = app.overlay.as_mut() {
        o.show_hud(glyph, title, detail, value);
        // SAFETY: timers on our own window.
        unsafe {
            KillTimer(app.hwnd, TIMER_HUD_FADE);
            SetTimer(app.hwnd, TIMER_HUD_HOLD, app.settings.overlay.fade_ms, None);
        }
    }
}

fn clipboard_panel(app: &mut App) {
    let rows: Vec<Row> = app
        .clips
        .entries
        .iter()
        .map(|e| Row {
            icon: match (&e.thumb, e.kind) {
                (Some(t), _) => RowIcon::Thumb(t),
                (None, ClipKind::Text) => RowIcon::Glyph(Glyph::Text),
                (None, ClipKind::Image) => RowIcon::Glyph(Glyph::Picture),
                (None, ClipKind::Files) => RowIcon::Glyph(Glyph::Files),
                (None, ClipKind::Other) => RowIcon::Glyph(Glyph::Data),
            },
            label: e.preview.clone(),
            detail: Some(format!("{} · {}", e.describe_kind(), e.age())),
            tag: None,
        })
        .collect();
    let panel = Panel {
        title: "CLIPBOARD",
        subtitle: "HISTORY",
        rows,
        highlight: app.clips.highlight,
        footer: "TURN TO BROWSE  ·  CLICK TO PASTE",
        empty: Some(("Nothing copied yet", "Copy something, then turn the knob")),
        max_rows: 7,
    };
    if let Some(o) = app.overlay.as_mut() {
        o.show_list(&panel, ListKind::Clipboard);
    }
}

fn launcher_panel(app: &mut App) {
    for a in &app.settings.launcher {
        app.icons.load(&a.path);
    }
    let rows: Vec<Row> = app
        .settings
        .launcher
        .iter()
        .map(|a| Row {
            icon: app
                .icons
                .peek(&a.path)
                .map(RowIcon::Thumb)
                .unwrap_or(RowIcon::Glyph(Glyph::App)),
            label: a.name.clone(),
            detail: None,
            tag: None,
        })
        .collect();
    let panel = Panel {
        title: "LAUNCHER",
        subtitle: "APPS",
        rows,
        highlight: app.launcher_idx,
        footer: "TURN TO CHOOSE  ·  CLICK TO OPEN",
        empty: Some(("No apps yet", "Tray icon › Launcher apps › Add app…")),
        max_rows: 7,
    };
    if let Some(o) = app.overlay.as_mut() {
        o.show_list(&panel, ListKind::Launcher);
    }
}

fn show_list(app: &mut App, kind: ListKind) {
    match kind {
        ListKind::Clipboard => clipboard_panel(app),
        ListKind::Launcher => launcher_panel(app),
    }
    // SAFETY: (re)start the auto-close timer on our own window.
    unsafe {
        SetTimer(
            app.hwnd,
            TIMER_LIST,
            app.settings.picker.auto_close_ms,
            None,
        )
    };
}

fn paste_selected(app: &mut App) {
    if app.clips.entries.is_empty() {
        return;
    }
    if !LIVE.load(Ordering::SeqCst) {
        log("[overlay only] would paste from history");
        return;
    }
    match app.clips.restore(app.clips.highlight, app.hwnd) {
        // Give the clipboard a moment to settle before pasting.
        // SAFETY: timer on our own window.
        Ok(()) => unsafe {
            SetTimer(app.hwnd, TIMER_PASTE, 60, None);
        },
        Err(e) => log(&format!("could not restore clipboard entry: {e}")),
    }
}

fn launch_selected(app: &mut App) {
    let Some(a) = app.settings.launcher.get(app.launcher_idx).cloned() else {
        return;
    };
    if !LIVE.load(Ordering::SeqCst) {
        log(&format!("[overlay only] would open {}", a.name));
        return;
    }
    inject::release_alt();
    match launcher::launch(&a) {
        Ok(()) => show_hud(
            app,
            Glyph::Mode(Mode::Launcher),
            &a.name,
            Some("Opening…"),
            None,
        ),
        Err(e) => {
            log(&e);
            show_hud(
                app,
                Glyph::Mode(Mode::Launcher),
                &a.name,
                Some("Couldn't open it"),
                None,
            );
        }
    }
}

fn handle(app: &mut App, cmds: Vec<Command>) {
    for c in cmds {
        match c {
            Command::Run(Action::ClipboardPaste) => paste_selected(app),
            Command::Run(Action::LaunchSelected) => launch_selected(app),
            Command::Run(a) => {
                let _ = app.exec.send(a);
            }
            Command::Hud {
                mode,
                title,
                detail,
            } => {
                log(&format!(
                    "▶ {title}{}",
                    detail
                        .as_ref()
                        .map(|d| format!(" — {d}"))
                        .unwrap_or_default()
                ));
                let glyph = if title == "Paused" {
                    Glyph::Paused
                } else {
                    Glyph::Mode(mode)
                };
                show_hud(app, glyph, &title, detail.as_deref(), None);
            }
            Command::Picker(Some(view)) => {
                inject::release_alt();
                if let Some(o) = app.overlay.as_mut() {
                    o.show_picker(&view);
                }
                // SAFETY: (re)start the auto-close timer on our own window.
                unsafe {
                    SetTimer(
                        app.hwnd,
                        TIMER_PICKER,
                        app.settings.picker.auto_close_ms,
                        None,
                    )
                };
            }
            Command::Picker(None) => {
                if let Some(o) = app.overlay.as_mut() {
                    o.hide_panel();
                }
                // SAFETY: timer on our own window.
                unsafe { KillTimer(app.hwnd, TIMER_PICKER) };
            }
            Command::List(ListEvent::Opened(kind)) => {
                inject::release_alt();
                match kind {
                    ListKind::Clipboard => app.clips.highlight = 0,
                    ListKind::Launcher => {
                        app.launcher_idx = app
                            .launcher_idx
                            .min(app.settings.launcher.len().saturating_sub(1))
                    }
                }
                show_list(app, kind);
            }
            Command::List(ListEvent::Moved(kind, steps)) => {
                match kind {
                    ListKind::Clipboard => app.clips.move_highlight(steps),
                    ListKind::Launcher => {
                        let n = app.settings.launcher.len() as i32;
                        if n > 0 {
                            app.launcher_idx =
                                (app.launcher_idx as i32 + steps).rem_euclid(n) as usize;
                        }
                    }
                }
                show_list(app, kind);
            }
            Command::List(ListEvent::Closed(_)) => {
                if let Some(o) = app.overlay.as_mut() {
                    o.hide_panel();
                }
                // SAFETY: timer on our own window.
                unsafe { KillTimer(app.hwnd, TIMER_LIST) };
            }
            Command::Status(text) => log(&text),
        }
    }
    // Never leave Alt held once the window switcher isn't the active, running mode.
    if app.controller.mode() != Mode::WindowSwitcher || app.controller.is_paused() {
        inject::release_alt();
    }
    // A click waiting for a possible second click needs a timer.
    // SAFETY: timer on our own window.
    unsafe {
        match app.controller.click_deadline() {
            Some(deadline) => {
                let wait = deadline.saturating_sub(now_ms(app)).max(1) as u32;
                SetTimer(app.hwnd, TIMER_CLICK, wait, None);
            }
            None => {
                KillTimer(app.hwnd, TIMER_CLICK);
            }
        }
    }
    apply_policy(app);
    refresh_tray(app);
}

fn current_context(app: &App) -> Context {
    Context {
        foreground: classify_foreground(
            foreground::foreground_exe().as_deref(),
            &app.settings.browsers,
        ),
    }
}

fn open_path(path: &std::path::Path) {
    let (verb, p) = (wide("open"), wide(&path.display().to_string()));
    // SAFETY: NUL-terminated strings.
    unsafe {
        ShellExecuteW(
            null_mut(),
            verb.as_ptr(),
            p.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    };
}

fn apply_settings(app: &mut App) {
    match app.controller.apply_settings(&app.settings) {
        Ok(cmds) => handle(app, cmds),
        Err(e) => log(&format!("settings not applied: {e}")),
    }
    save(app);
}

fn tray_menu(app: &mut App) {
    let live = LIVE.load(Ordering::SeqCst);
    let status = match (app.detecting, app.controller.route_state()) {
        (true, _) => "Turn your knob to set it up".to_string(),
        (_, RouteState::Bound(_)) => format!("Knob connected · {}", app.controller.mode()),
        (_, RouteState::NeedsSelection(_)) => "Two identical knobs: unplug one".into(),
        _ => "Knob not connected".into(),
    };
    let enabled = app.controller_modes();
    let mut modes = Menu::new();
    for (i, m) in enabled.iter().enumerate() {
        modes = modes.item(
            ID_MODE + i as u32,
            m.label(),
            *m == app.controller.mode(),
            !app.controller.is_paused(),
        );
    }
    let mut apps = Menu::new().item(ID_ADD_APP, "Add app…", false, true);
    if !app.settings.launcher.is_empty() {
        apps = apps.separator();
        for (i, a) in app.settings.launcher.iter().enumerate() {
            apps = apps.item(
                ID_REMOVE_APP + i as u32,
                &format!("Remove {}", a.name),
                false,
                true,
            );
        }
    }
    let hotkey = app
        .picker_hotkey
        .map(|h| h.to_string())
        .unwrap_or_else(|| "none".into());
    let options = Menu::new()
        .item(
            ID_OPT_DOUBLE,
            "Double-press the knob opens the picker",
            app.settings.picker.double_press_opens,
            true,
        )
        .item(
            ID_OPT_PRESS_TURN,
            "Press and turn opens the picker",
            app.settings.picker.press_turn_opens,
            true,
        )
        .item(
            ID_OPT_HUD,
            "Show the mode display",
            app.settings.overlay.enabled,
            true,
        )
        .item(
            ID_OPT_AUTOSTART,
            "Start with Windows",
            system::autostart_enabled(),
            true,
        )
        .separator()
        .item(ID_DETECT, "Set up a different knob…", false, true)
        .item(
            ID_CLEAR_CLIPS,
            "Clear clipboard history",
            false,
            !app.clips.entries.is_empty(),
        );
    let menu = Menu::new()
        .item(0, &status, false, false)
        .item(0, &format!("Mode picker: {hotkey}"), false, false)
        .separator()
        .submenu("Mode", modes)
        .item(
            ID_CONTROL,
            "Knob control (blocks volume keys in other modes)",
            live,
            true,
        )
        .item(
            ID_PAUSE,
            "Pause\tCtrl+Alt+Shift+P",
            app.controller.is_paused(),
            true,
        )
        .separator()
        .submenu("Launcher apps", apps)
        .submenu("Options", options)
        .item(ID_OPEN_SETTINGS, "Open settings file", false, true)
        .item(ID_OPEN_LOG, "Open log", false, true)
        .separator()
        .item(ID_QUIT, "Quit knobTrac\tCtrl+Alt+Shift+Q", false, true);
    let id = menu.show(app.hwnd);
    let ctx = Context {
        foreground: Foreground::Unknown,
    };
    match id {
        0 => {}
        ID_PAUSE => {
            let cmds = app.controller.toggle_pause();
            handle(app, cmds);
        }
        ID_CONTROL => set_live(app, !live),
        ID_ADD_APP => {
            if let Some(a) = launcher::choose_app(app.hwnd) {
                log(&format!("launcher: added {}", a.name));
                app.settings.launcher.push(a);
                save(app);
            }
        }
        ID_OPT_DOUBLE => {
            app.settings.picker.double_press_opens = !app.settings.picker.double_press_opens;
            apply_settings(app);
        }
        ID_OPT_PRESS_TURN => {
            app.settings.picker.press_turn_opens = !app.settings.picker.press_turn_opens;
            apply_settings(app);
        }
        ID_OPT_HUD => {
            app.settings.overlay.enabled = !app.settings.overlay.enabled;
            let on = app.settings.overlay.enabled;
            if let Some(o) = app.overlay.as_mut() {
                o.set_hud_enabled(on);
            }
            save(app);
        }
        ID_OPT_AUTOSTART => {
            let on = !system::autostart_enabled();
            match system::set_autostart(on) {
                Ok(()) => {
                    app.settings.launch_at_login = on;
                    save(app);
                }
                Err(e) => log(&format!("start with Windows: {e}")),
            }
        }
        ID_DETECT => {
            app.detecting = true;
            if let Some(t) = &app.tray {
                t.notify("Set up your knob", "Turn the knob you want to use once.");
            }
            refresh_tray(app);
        }
        ID_CLEAR_CLIPS => app.clips.clear(),
        ID_OPEN_SETTINGS => {
            save(app);
            open_path(&app.settings_path);
        }
        ID_OPEN_LOG => open_path(&system::log_path()),
        ID_QUIT => {
            // SAFETY: ends the message loop; shutdown() runs after it.
            unsafe { PostQuitMessage(0) };
        }
        id if (ID_MODE..ID_MODE + 50).contains(&id) => {
            if let Some(&m) = enabled.get((id - ID_MODE) as usize) {
                let cmds = app.controller.pick(m, ctx);
                handle(app, cmds);
            }
        }
        id if (ID_REMOVE_APP..ID_REMOVE_APP + 80).contains(&id) => {
            let i = (id - ID_REMOVE_APP) as usize;
            if i < app.settings.launcher.len() {
                let a = app.settings.launcher.remove(i);
                log(&format!("launcher: removed {}", a.name));
                app.launcher_idx = 0;
                save(app);
            }
        }
        _ => {}
    }
}

impl App {
    fn controller_modes(&self) -> Vec<Mode> {
        self.settings.engine_config().enabled_modes()
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_INPUT => on_input(lparam as HRAWINPUT),
        WM_INPUT_DEVICE_CHANGE => {
            let handle_id = lparam as usize;
            if wparam as u32 == GIDC_ARRIVAL {
                if let Some(inst) = rawinput::hid_instance(handle_id) {
                    with_app(|app| {
                        let cmds = app.controller.device_arrived(inst);
                        handle(app, cmds);
                    });
                }
            } else {
                with_app(|app| {
                    app.preparsed.remove(&handle_id);
                    let cmds = app.controller.device_removed(handle_id as u64);
                    handle(app, cmds);
                });
            }
            return 0;
        }
        WM_CLIPBOARDUPDATE => {
            with_app(|app| {
                if let Some(line) = app.clips.capture(app.hwnd) {
                    log(&line);
                }
                if app.controller.list_open() == Some(ListKind::Clipboard) {
                    show_list(app, ListKind::Clipboard);
                }
            });
            return 0;
        }
        WM_HOTKEY => {
            match wparam as i32 {
                HOTKEY_PAUSE => with_app(|app| {
                    let cmds = app.controller.toggle_pause();
                    handle(app, cmds);
                }),
                HOTKEY_QUIT => PostQuitMessage(0),
                HOTKEY_PICKER => with_app(|app| {
                    let ctx = current_context(app);
                    let cmds = app.controller.toggle_picker(ctx);
                    handle(app, cmds);
                }),
                _ => {}
            }
            return 0;
        }
        WM_TRAY => {
            match lparam as u32 {
                WM_LBUTTONUP => with_app(|app| {
                    let ctx = current_context(app);
                    let cmds = app.controller.toggle_picker(ctx);
                    handle(app, cmds);
                }),
                WM_RBUTTONUP => with_app(tray_menu),
                _ => {}
            }
            return 0;
        }
        hook::WM_APP_ZOOM => {
            // A gesture from the knob's built-in zoom layer (see core::controller).
            with_app(|app| {
                let Some(key) = hook::zoom_key_from_code(wparam) else {
                    return;
                };
                let ctx = current_context(app);
                let now = now_ms(app);
                let cmds = app.controller.zoom_key(key, ctx, now);
                handle(app, cmds);
            });
            return 0;
        }
        WM_APP_BRIGHTNESS => {
            with_app(|app| {
                let g = Glyph::Mode(Mode::Brightness);
                match wparam {
                    BRIGHTNESS_UNSUPPORTED => show_hud(
                        app,
                        g,
                        "Brightness",
                        Some("Not supported on this screen"),
                        None,
                    ),
                    BRIGHTNESS_FAILED => show_hud(
                        app,
                        g,
                        "Brightness",
                        Some("Couldn't change brightness"),
                        None,
                    ),
                    v => {
                        let v = v.min(100) as u8;
                        show_hud(app, g, "Brightness", Some(&format!("{v}%")), Some(v));
                    }
                }
            });
            return 0;
        }
        WM_APP_PICK => {
            with_app(|app| {
                let hit = app
                    .overlay
                    .as_ref()
                    .and_then(|o| o.panel_hit(wparam as i32, lparam as i32));
                let ctx = current_context(app);
                match hit {
                    Some(PanelHit::Mode(mode)) => {
                        let cmds = app.controller.pick(mode, ctx);
                        handle(app, cmds);
                    }
                    Some(PanelHit::Item(kind, idx)) => {
                        match kind {
                            ListKind::Clipboard => app.clips.highlight = idx,
                            ListKind::Launcher => app.launcher_idx = idx,
                        }
                        let cmds = app.controller.close_list(ctx);
                        handle(app, cmds);
                        match kind {
                            ListKind::Clipboard => paste_selected(app),
                            ListKind::Launcher => launch_selected(app),
                        }
                    }
                    None => {}
                }
            });
            return 0;
        }
        WM_TIMER => {
            match wparam {
                TIMER_HUD_HOLD => with_app(|app| {
                    KillTimer(app.hwnd, TIMER_HUD_HOLD);
                    if let Some(o) = app.overlay.as_mut() {
                        if o.reduced_motion {
                            o.hide_hud();
                        } else {
                            SetTimer(app.hwnd, TIMER_HUD_FADE, FADE_TICK_MS, None);
                        }
                    }
                }),
                TIMER_HUD_FADE => with_app(|app| {
                    let done = app
                        .overlay
                        .as_mut()
                        .map(|o| o.fade_hud(FADE_STEP))
                        .unwrap_or(true);
                    if done {
                        KillTimer(app.hwnd, TIMER_HUD_FADE);
                    }
                }),
                TIMER_PICKER => with_app(|app| {
                    let cmds = app.controller.close_picker(Context {
                        foreground: Foreground::Unknown,
                    });
                    handle(app, cmds);
                }),
                TIMER_LIST => with_app(|app| {
                    let cmds = app.controller.close_list(Context {
                        foreground: Foreground::Unknown,
                    });
                    handle(app, cmds);
                }),
                TIMER_CLICK => with_app(|app| {
                    KillTimer(app.hwnd, TIMER_CLICK);
                    let ctx = current_context(app);
                    let now = now_ms(app);
                    let cmds = app.controller.tick(now, ctx);
                    handle(app, cmds);
                }),
                TIMER_PASTE => with_app(|app| {
                    KillTimer(app.hwnd, TIMER_PASTE);
                    if let Err(e) = inject::paste() {
                        log(&format!("paste failed: {e}"));
                    }
                }),
                _ => {}
            }
            return 0;
        }
        m if m == TASKBAR_CREATED.load(Ordering::Relaxed) && m != 0 => {
            with_app(|app| {
                if let Some(t) = &app.tray {
                    t.show(app.icon_on, "knobTrac");
                }
                refresh_tray(app);
            });
            return 0;
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

/// First knob turn while setting up: remember that device.
fn detect(app: &mut App, device: usize) -> bool {
    let Some(inst) = rawinput::hid_instance(device) else {
        return false;
    };
    let id = inst.identity.clone();
    log(&format!(
        "knob set up: {:04X}:{:04X}",
        id.vendor_id, id.product_id
    ));
    app.settings.input.device = Some(id.clone());
    app.settings.input.device_path = Some(inst.path.clone());
    app.detecting = false;
    save(app);
    let cmds = app.controller.set_device(id.clone(), inst.path);
    handle(app, cmds);
    if let Some(t) = &app.tray {
        t.notify(
            "Knob ready",
            &format!(
                "knobTrac will use this knob ({:04X}:{:04X}).",
                id.vendor_id, id.product_id
            ),
        );
    }
    if !LIVE.load(Ordering::SeqCst) {
        offer_control(app);
    }
    true
}

unsafe fn on_input(h: HRAWINPUT) {
    let header = size_of::<RAWINPUTHEADER>() as u32;
    let mut size = 0u32;
    GetRawInputData(h, RID_INPUT, null_mut(), &mut size, header);
    if size == 0 {
        return;
    }
    let mut buf = vec![0u64; (size as usize).div_ceil(8)];
    if GetRawInputData(
        h,
        RID_INPUT,
        buf.as_mut_ptr() as *mut c_void,
        &mut size,
        header,
    ) == u32::MAX
    {
        return;
    }
    let raw = &*(buf.as_ptr() as *const RAWINPUT);
    if raw.header.dwType != RIM_TYPEHID {
        return;
    }
    let device = raw.header.hDevice as usize;
    let hid = &raw.data.hid;
    let each = hid.dwSizeHid as usize;
    if each == 0 {
        return;
    }
    let base = hid.bRawData.as_ptr();
    let reports: Vec<Vec<u8>> = (0..hid.dwCount as usize)
        .map(|i| std::slice::from_raw_parts(base.add(i * each), each).to_vec())
        .collect();
    with_app(|app| {
        let Some(pp) = app
            .preparsed
            .entry(device)
            .or_insert_with(|| rawinput::preparsed(device))
            .clone()
        else {
            return;
        };
        for mut report in reports {
            let usages = rawinput::consumer_usages(&pp, &mut report);
            if app.detecting {
                if !usages.is_empty() && detect(app, device) {
                    return;
                }
                continue;
            }
            // Only look up the foreground window when something was actually pressed.
            let ctx = if usages.is_empty() {
                Context {
                    foreground: Foreground::Unknown,
                }
            } else {
                current_context(app)
            };
            let now = now_ms(app);
            let cmds = app.controller.hid_report(device as u64, &usages, ctx, now);
            handle(app, cmds);
        }
    });
}
