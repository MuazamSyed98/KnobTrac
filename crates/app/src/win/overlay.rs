//! The on-screen overlay: a mode picker and a small mode display (HUD).
//!
//! Both are layered, topmost, tool windows with WS_EX_NOACTIVATE, shown with
//! SW_SHOWNOACTIVATE, and answer WM_MOUSEACTIVATE with MA_NOACTIVATE, so they never take focus
//! from the window you're working in, even when you click the picker. The HUD is also
//! click-through (WS_EX_TRANSPARENT). Pixels come from `crate::render`.
//!
//! The picker window doesn't touch app state itself: a click is posted to the main window as
//! WM_APP_PICK so it's handled in the same place as every other input.

use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicUsize, Ordering};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, GetMonitorInfoW,
    MonitorFromPoint, ReleaseDC, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetCursorPos, LoadCursorW, PostMessageW, RegisterClassExW,
    SetCursor, SetWindowPos, ShowWindow, SystemParametersInfoW, UpdateLayeredWindow, HWND_TOPMOST,
    IDC_HAND, MA_NOACTIVATE, SPI_GETCLIENTAREAANIMATION, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA, WM_APP, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_SETCURSOR,
    WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

use super::wide;
use crate::render::{self, Fonts, Glyph, Rendered, Theme};
use knobtrac_core::controller::PickerView;
use knobtrac_core::engine::ListKind;
use knobtrac_core::Mode;

/// Posted to the main window when the picker is clicked. wParam/lParam = x/y in picker pixels.
pub const WM_APP_PICK: u32 = WM_APP + 1;

static MAIN_HWND: AtomicUsize = AtomicUsize::new(0);

pub struct Overlay {
    hud: HWND,
    picker: HWND,
    fonts: Fonts,
    theme: Theme,
    hud_enabled: bool,
    picker_img: Option<Rendered>,
    /// What the panel window currently shows, to turn a click into a choice.
    panel_kind: Option<PanelKind>,
    hud_alpha: u8,
    pub reduced_motion: bool,
}

fn load_fonts() -> Result<Fonts, String> {
    let dir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
    let pairs = [("segoeui.ttf", "seguisb.ttf"), ("arial.ttf", "arialbd.ttf")];
    for (r, s) in pairs {
        let (rp, sp) = (format!(r"{dir}\Fonts\{r}"), format!(r"{dir}\Fonts\{s}"));
        if let (Ok(rb), Ok(sb)) = (std::fs::read(&rp), std::fs::read(&sp)) {
            return Fonts::from_bytes(&rb, &sb);
        }
    }
    Err("no Segoe UI or Arial font found".into())
}

unsafe fn register(
    class: &[u16],
    proc_: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
) {
    let mut wc: WNDCLASSEXW = zeroed();
    wc.cbSize = size_of::<WNDCLASSEXW>() as u32;
    wc.lpfnWndProc = Some(proc_);
    wc.hInstance = GetModuleHandleW(null());
    wc.lpszClassName = class.as_ptr();
    RegisterClassExW(&wc);
}

unsafe fn create(class: &[u16], click_through: bool) -> Result<HWND, String> {
    let mut ex = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
    if click_through {
        ex |= WS_EX_TRANSPARENT;
    }
    let h = CreateWindowExW(
        ex,
        class.as_ptr(),
        class.as_ptr(),
        WS_POPUP,
        0,
        0,
        1,
        1,
        null_mut(),
        null_mut(),
        GetModuleHandleW(null()),
        null(),
    );
    if h.is_null() {
        Err("could not create an overlay window".into())
    } else {
        Ok(h)
    }
}

unsafe extern "system" fn hud_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_MOUSEACTIVATE {
        return MA_NOACTIVATE as LRESULT;
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn picker_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        WM_SETCURSOR => {
            SetCursor(LoadCursorW(null_mut(), IDC_HAND));
            return 1;
        }
        WM_LBUTTONUP => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let main = MAIN_HWND.load(Ordering::Relaxed) as HWND;
            if !main.is_null() {
                PostMessageW(main, WM_APP_PICK, x as WPARAM, y as LPARAM);
            }
            return 0;
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

/// Work area and DPI scale of the monitor under the mouse pointer.
fn monitor_under_cursor() -> (i32, i32, i32, i32, f32) {
    // SAFETY: plain queries with properly sized out-structs.
    unsafe {
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = zeroed();
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(mon, &mut mi);
        let (mut dx, mut dy) = (96u32, 96u32);
        GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let r = mi.rcWork;
        (r.left, r.top, r.right, r.bottom, dx as f32 / 96.0)
    }
}

/// Copy a rendered image into a 32-bit DIB and hand it to the layered window.
unsafe fn present(hwnd: HWND, img: &Rendered, x: i32, y: i32, alpha: u8) {
    let screen = GetDC(null_mut());
    let mem = CreateCompatibleDC(screen);
    let mut bmi: BITMAPINFO = zeroed();
    bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = img.width as i32;
    bmi.bmiHeader.biHeight = -(img.height as i32); // negative = top-down rows
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;
    let mut bits: *mut c_void = null_mut();
    let dib = CreateDIBSection(mem, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    if dib.is_null() || bits.is_null() {
        DeleteDC(mem);
        ReleaseDC(null_mut(), screen);
        return;
    }
    // tiny-skia gives premultiplied RGBA; Windows wants premultiplied BGRA.
    let dst = std::slice::from_raw_parts_mut(bits as *mut u8, img.rgba.len());
    for (d, s) in dst.chunks_exact_mut(4).zip(img.rgba.chunks_exact(4)) {
        d[0] = s[2];
        d[1] = s[1];
        d[2] = s[0];
        d[3] = s[3];
    }
    let old = SelectObject(mem, dib);
    let size = SIZE {
        cx: img.width as i32,
        cy: img.height as i32,
    };
    let src = POINT { x: 0, y: 0 };
    let pos = POINT { x, y };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: alpha,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    UpdateLayeredWindow(hwnd, screen, &pos, &size, mem, &src, 0, &blend, ULW_ALPHA);
    SelectObject(mem, old);
    DeleteObject(dib);
    DeleteDC(mem);
    ReleaseDC(null_mut(), screen);
    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    SetWindowPos(
        hwnd,
        HWND_TOPMOST,
        0,
        0,
        0,
        0,
        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
    );
}

impl Overlay {
    pub fn new(main: HWND, theme: Theme, hud_enabled: bool) -> Result<Overlay, String> {
        MAIN_HWND.store(main as usize, Ordering::Relaxed);
        let fonts = load_fonts()?;
        let mut animations = 1i32;
        // SAFETY: window class registration/creation on the UI thread; SPI writes one BOOL.
        unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                &mut animations as *mut i32 as *mut c_void,
                0,
            );
            let hud_class = wide("knobTracHud");
            let picker_class = wide("knobTracPicker");
            register(&hud_class, hud_proc);
            register(&picker_class, picker_proc);
            Ok(Overlay {
                hud: create(&hud_class, true)?,
                picker: create(&picker_class, false)?,
                fonts,
                theme,
                hud_enabled,
                picker_img: None,
                panel_kind: None,
                hud_alpha: 0,
                reduced_motion: animations == 0,
            })
        }
    }

    /// Show the mode display at full opacity near the bottom of the screen.
    pub fn show_hud(&mut self, glyph: Glyph, title: &str, detail: Option<&str>, value: Option<u8>) {
        if !self.hud_enabled {
            return;
        }
        let (l, _t, r, b, scale) = monitor_under_cursor();
        let img = render::hud(glyph, title, detail, value, &self.theme, &self.fonts, scale);
        let x = l + (r - l - img.width as i32) / 2;
        let y = b - img.height as i32 - (64.0 * scale) as i32;
        self.hud_alpha = 255;
        // SAFETY: hwnd belongs to this thread; image buffer is valid for the call.
        unsafe { present(self.hud, &img, x, y, 255) }
    }

    /// Fade step. Returns true when fully hidden.
    pub fn fade_hud(&mut self, step: u8) -> bool {
        self.hud_alpha = self.hud_alpha.saturating_sub(step);
        // SAFETY: changing only the constant alpha of an existing layered window.
        unsafe {
            if self.hud_alpha == 0 {
                ShowWindow(self.hud, SW_HIDE);
                return true;
            }
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: self.hud_alpha,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            UpdateLayeredWindow(
                self.hud,
                null_mut(),
                null(),
                null(),
                null_mut(),
                null(),
                0,
                &blend,
                ULW_ALPHA,
            );
        }
        false
    }

    pub fn hide_hud(&mut self) {
        self.hud_alpha = 0;
        // SAFETY: hiding our own window.
        unsafe { ShowWindow(self.hud, SW_HIDE) };
    }

    fn present_panel(&mut self, img: Rendered, kind: PanelKind) {
        self.hide_hud();
        let (l, t, r, b, _) = monitor_under_cursor();
        let x = l + (r - l - img.width as i32) / 2;
        let y = t + (b - t - img.height as i32) / 2;
        // SAFETY: hwnd belongs to this thread; image buffer is valid for the call.
        unsafe { present(self.picker, &img, x, y, 255) };
        self.picker_img = Some(img);
        self.panel_kind = Some(kind);
    }

    /// Show or refresh the mode picker, centred on the monitor under the mouse pointer.
    pub fn show_picker(&mut self, view: &PickerView) {
        let scale = monitor_under_cursor().4;
        let img = render::picker(view, &self.theme, &self.fonts, scale);
        self.present_panel(img, PanelKind::Picker(view.modes.clone()));
    }

    /// Show or refresh a list panel (clipboard history, launcher) in the same window.
    pub fn show_list(&mut self, panel: &render::Panel, kind: ListKind) {
        let scale = monitor_under_cursor().4;
        let img = render::panel(panel, &self.theme, &self.fonts, scale);
        self.present_panel(img, PanelKind::List(kind));
    }

    pub fn hide_panel(&mut self) {
        self.picker_img = None;
        self.panel_kind = None;
        // SAFETY: hiding our own window.
        unsafe { ShowWindow(self.picker, SW_HIDE) };
    }

    /// What was clicked at (x, y) in panel window pixels?
    pub fn panel_hit(&self, x: i32, y: i32) -> Option<PanelHit> {
        let idx = self.picker_img.as_ref()?.hit(x as f32, y as f32)?;
        match self.panel_kind.as_ref()? {
            PanelKind::Picker(modes) => modes.get(idx).map(|&m| PanelHit::Mode(m)),
            PanelKind::List(kind) => Some(PanelHit::Item(*kind, idx)),
        }
    }

    pub fn set_hud_enabled(&mut self, on: bool) {
        self.hud_enabled = on;
        if !on {
            self.hide_hud();
        }
    }

    /// The tray icon and other code draw with the same accent colour.
    pub fn accent(&self) -> render::Rgb {
        self.theme.accent
    }
}

enum PanelKind {
    Picker(Vec<Mode>),
    List(ListKind),
}

pub enum PanelHit {
    Mode(Mode),
    Item(ListKind, usize),
}
