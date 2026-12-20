//! The low-level keyboard hook that swallows Windows' volume keys while the knob is remapped.
//!
//! It runs on its own thread with its own message loop, and does nothing but read two atomic
//! flags, because Windows silently removes a hook that is slow to answer. All decisions are
//! made elsewhere (core::controller::BlockPolicy) and published into these flags.
//!
//! It also recognises the knob's zoom-layer shortcuts (Ctrl+=, Ctrl+-, Ctrl+S sent within a
//! millisecond of Ctrl), swallows them and posts them to the main window as knob gestures.
//! The timing rule lives in core::zoomkeys, where it's tested.
//!
//! Safety properties:
//! * Only VK_VOLUME_UP/DOWN/MUTE, Next/Previous Track when press-and-turn opens the picker,
//!   and `=`/`-`/`S` when they arrive machine-fast after a fresh Ctrl press can ever be
//!   blocked. Every other key (Ctrl included) goes straight to CallNextHookEx.
//! * Keys knobTrac injected itself (INJECT_TAG) are never blocked.
//! * Windows removes the hook automatically when the process exits, however it exits.

use std::cell::RefCell;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    VK_MEDIA_NEXT_TRACK, VK_MEDIA_PREV_TRACK, VK_VOLUME_DOWN, VK_VOLUME_MUTE, VK_VOLUME_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, PostMessageW, SetWindowsHookExW,
    TranslateMessage, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLKHF_UP, MSG, WH_KEYBOARD_LL,
};

use super::INJECT_TAG;
use knobtrac_core::controller::{BlockPolicy, ZoomKey};
use knobtrac_core::zoomkeys::{Recognizer, Verdict};

/// Posted to the main window for each zoom-layer gesture; wparam = [`zoom_key_code`].
pub const WM_APP_ZOOM: u32 = windows_sys::Win32::UI::WindowsAndMessaging::WM_APP + 3;
static TARGET: AtomicIsize = AtomicIsize::new(0);
static BLOCK_ZOOM: AtomicBool = AtomicBool::new(false);

thread_local! {
    // Only the hook thread touches this.
    static RECOGNIZER: RefCell<Recognizer> = RefCell::new(Recognizer::new());
}

pub fn zoom_key_code(k: ZoomKey) -> usize {
    match k {
        ZoomKey::ZoomIn => 0,
        ZoomKey::ZoomOut => 1,
        ZoomKey::Save => 2,
    }
}

pub fn zoom_key_from_code(code: usize) -> Option<ZoomKey> {
    [ZoomKey::ZoomIn, ZoomKey::ZoomOut, ZoomKey::Save]
        .get(code)
        .copied()
}

/// Where zoom-layer gestures are posted.
pub fn set_target(hwnd: HWND) {
    TARGET.store(hwnd as isize, Ordering::SeqCst);
}

fn now_us() -> u64 {
    let (mut count, mut freq) = (0i64, 0i64);
    // SAFETY: both calls only write to the integers passed in.
    unsafe {
        QueryPerformanceCounter(&mut count);
        QueryPerformanceFrequency(&mut freq);
    }
    if freq <= 0 {
        return 0;
    }
    (count as i128 * 1_000_000 / freq as i128) as u64
}

static BLOCK_VOLUME: AtomicBool = AtomicBool::new(false);
static BLOCK_MUTE: AtomicBool = AtomicBool::new(false);
static BLOCK_TRACK: AtomicBool = AtomicBool::new(false);
pub static BLOCKED_COUNT: AtomicU64 = AtomicU64::new(0);

pub fn publish(policy: BlockPolicy) {
    BLOCK_VOLUME.store(policy.volume_keys, Ordering::SeqCst);
    BLOCK_MUTE.store(policy.mute_key, Ordering::SeqCst);
    BLOCK_TRACK.store(policy.track_keys, Ordering::SeqCst);
    BLOCK_ZOOM.store(policy.zoom_keys, Ordering::SeqCst);
}

unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for WH_KEYBOARD_LL with HC_ACTION, lparam points to a KBDLLHOOKSTRUCT.
        let k = &*(lparam as *const KBDLLHOOKSTRUCT);
        let injected = k.dwExtraInfo == INJECT_TAG || k.flags & LLKHF_INJECTED != 0;
        let verdict = RECOGNIZER.with(|r| {
            r.borrow_mut().key(
                k.vkCode as u16,
                k.flags & LLKHF_UP == 0,
                injected,
                BLOCK_ZOOM.load(Ordering::Relaxed),
                now_us(),
                k.time,
            )
        });
        if let Verdict::Block(gesture) = verdict {
            if let Some(g) = gesture {
                let target = TARGET.load(Ordering::Relaxed);
                if target != 0 {
                    PostMessageW(target as HWND, WM_APP_ZOOM, zoom_key_code(g), 0);
                }
            }
            BLOCKED_COUNT.fetch_add(1, Ordering::Relaxed);
            return 1;
        }
        let block = match k.vkCode {
            v if v == VK_VOLUME_UP as u32 || v == VK_VOLUME_DOWN as u32 => {
                BLOCK_VOLUME.load(Ordering::Relaxed)
            }
            v if v == VK_VOLUME_MUTE as u32 => BLOCK_MUTE.load(Ordering::Relaxed),
            v if v == VK_MEDIA_NEXT_TRACK as u32 || v == VK_MEDIA_PREV_TRACK as u32 => {
                BLOCK_TRACK.load(Ordering::Relaxed)
            }
            _ => false,
        };
        if block && k.dwExtraInfo != INJECT_TAG {
            BLOCKED_COUNT.fetch_add(1, Ordering::Relaxed);
            return 1; // non-zero = swallow the key
        }
    }
    CallNextHookEx(null_mut(), code, wparam, lparam)
}

/// Install the hook on a dedicated thread. Returns an error if Windows refuses it.
pub fn start() -> Result<(), String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        // SAFETY: the hook is installed and serviced on this thread's message loop.
        unsafe {
            let hook =
                SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), GetModuleHandleW(null()), 0);
            if hook.is_null() {
                let _ = tx.send(Err(format!(
                    "SetWindowsHookExW failed ({})",
                    windows_sys::Win32::Foundation::GetLastError()
                )));
                return;
            }
            let _ = tx.send(Ok(()));
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    });
    rx.recv().map_err(|_| "hook thread exited".to_string())?
}
