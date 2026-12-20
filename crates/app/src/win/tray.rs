//! The notification-area (tray) icon and its menu.

use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS,
};
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_INFO, NIM_ADD,
    NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos,
    PostMessageW, SetForegroundWindow, TrackPopupMenuEx, HICON, HMENU, ICONINFO, MF_CHECKED,
    MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, TPM_BOTTOMALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    WM_APP, WM_NULL,
};

use super::wide;
use crate::render::Thumb;

/// Tray icon callback message (lParam = mouse message).
pub const WM_TRAY: u32 = WM_APP + 10;

/// Build a Windows icon from straight-alpha RGBA.
pub fn make_icon(t: &Thumb) -> HICON {
    // SAFETY: the bitmaps are copied into the icon by CreateIconIndirect and then deleted.
    unsafe {
        let mut bmi: BITMAPINFO = zeroed();
        bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = t.width as i32;
        bmi.bmiHeader.biHeight = -(t.height as i32);
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;
        let mut bits: *mut c_void = null_mut();
        let color = CreateDIBSection(null_mut(), &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if color.is_null() || bits.is_null() {
            return null_mut();
        }
        let dst = std::slice::from_raw_parts_mut(bits as *mut u8, t.rgba.len());
        for (d, s) in dst.chunks_exact_mut(4).zip(t.rgba.chunks_exact(4)) {
            d.copy_from_slice(&[s[2], s[1], s[0], s[3]]);
        }
        let mask = CreateBitmap(t.width as i32, t.height as i32, 1, 1, null_mut());
        let info = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        };
        let icon = CreateIconIndirect(&info);
        DeleteObject(color);
        DeleteObject(mask);
        icon
    }
}

fn copy_into(dst: &mut [u16], s: &str) {
    let w: Vec<u16> = s.encode_utf16().take(dst.len() - 1).collect();
    dst[..w.len()].copy_from_slice(&w);
    dst[w.len()] = 0;
}

pub struct Tray {
    hwnd: HWND,
}

impl Tray {
    fn data(&self) -> NOTIFYICONDATAW {
        // SAFETY: plain data.
        let mut d: NOTIFYICONDATAW = unsafe { zeroed() };
        d.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        d.hWnd = self.hwnd;
        d.uID = 1;
        d
    }

    pub fn add(hwnd: HWND, icon: HICON, tip: &str) -> Option<Tray> {
        let t = Tray { hwnd };
        if t.show(icon, tip) {
            Some(t)
        } else {
            None
        }
    }

    /// Add (or re-add after Explorer restarts) the icon.
    pub fn show(&self, icon: HICON, tip: &str) -> bool {
        let mut d = self.data();
        d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        d.uCallbackMessage = WM_TRAY;
        d.hIcon = icon;
        copy_into(&mut d.szTip, tip);
        // SAFETY: d is fully initialised.
        unsafe { Shell_NotifyIconW(NIM_ADD, &d) != 0 }
    }

    pub fn update(&self, icon: HICON, tip: &str) {
        let mut d = self.data();
        d.uFlags = NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        d.hIcon = icon;
        copy_into(&mut d.szTip, tip);
        // SAFETY: d is fully initialised.
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &d) };
    }

    /// A Windows notification from the tray icon.
    pub fn notify(&self, title: &str, text: &str) {
        let mut d = self.data();
        d.uFlags = NIF_INFO;
        copy_into(&mut d.szInfoTitle, title);
        copy_into(&mut d.szInfo, text);
        d.dwInfoFlags = NIIF_INFO;
        // SAFETY: d is fully initialised.
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &d) };
    }

    pub fn remove(&self) {
        let d = self.data();
        // SAFETY: d identifies our icon.
        unsafe { Shell_NotifyIconW(NIM_DELETE, &d) };
    }
}

pub fn destroy_icon(icon: HICON) {
    if !icon.is_null() {
        // SAFETY: icons we created.
        unsafe { DestroyIcon(icon) };
    }
}

/// A popup menu under construction.
pub struct Menu {
    h: HMENU,
}

impl Menu {
    pub fn new() -> Menu {
        // SAFETY: plain call.
        Menu {
            h: unsafe { CreatePopupMenu() },
        }
    }

    pub fn item(self, id: u32, text: &str, checked: bool, enabled: bool) -> Menu {
        let mut flags = MF_STRING;
        if checked {
            flags |= MF_CHECKED;
        }
        if !enabled {
            flags |= MF_GRAYED;
        }
        let t = wide(text);
        // SAFETY: text is NUL-terminated.
        unsafe { AppendMenuW(self.h, flags, id as usize, t.as_ptr()) };
        self
    }

    pub fn separator(self) -> Menu {
        // SAFETY: plain call.
        unsafe { AppendMenuW(self.h, MF_SEPARATOR, 0, null_mut()) };
        self
    }

    /// Attach a submenu (it is owned and destroyed with this menu).
    pub fn submenu(self, text: &str, sub: Menu) -> Menu {
        let t = wide(text);
        // SAFETY: ownership of sub.h passes to this menu.
        unsafe { AppendMenuW(self.h, MF_POPUP | MF_STRING, sub.h as usize, t.as_ptr()) };
        std::mem::forget(sub);
        self
    }

    /// Show at the mouse pointer and return the chosen id (0 = dismissed).
    pub fn show(self, owner: HWND) -> u32 {
        // SAFETY: the documented tray-menu sequence: foreground, track, then a dummy message
        // so the menu closes properly when clicking elsewhere.
        unsafe {
            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            SetForegroundWindow(owner);
            let id = TrackPopupMenuEx(
                self.h,
                TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
                pt.x,
                pt.y,
                owner,
                null_mut(),
            );
            PostMessageW(owner, WM_NULL, 0, 0);
            id as u32
        }
    }
}

impl Default for Menu {
    fn default() -> Self {
        Menu::new()
    }
}

impl Drop for Menu {
    fn drop(&mut self) {
        // SAFETY: destroys the menu and its submenus.
        unsafe { DestroyMenu(self.h) };
    }
}
