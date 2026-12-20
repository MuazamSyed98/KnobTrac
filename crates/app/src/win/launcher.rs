//! Launcher mode: pick apps with a standard file dialog, show their icons, start them.

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_NODEREFERENCELINKS,
    OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows_sys::Win32::UI::Shell::{
    SHGetFileInfoW, ShellExecuteW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetIconInfo, HICON, ICONINFO, SW_SHOWNORMAL,
};

use super::{from_wide, wide};
use crate::render::Thumb;
use knobtrac_core::settings::LauncherApp;

/// Show the "Add app" dialog, starting in the Start menu so shortcuts for Store apps
/// (which have no plain .exe) can be picked too. Shortcuts are kept as shortcuts.
pub fn choose_app(owner: HWND) -> Option<LauncherApp> {
    let filter: Vec<u16> =
        "Apps and shortcuts (*.exe;*.lnk;*.url)\0*.exe;*.lnk;*.url\0All files\0*.*\0\0"
            .encode_utf16()
            .collect();
    let start = std::env::var("ProgramData")
        .map(|p| format!(r"{p}\Microsoft\Windows\Start Menu\Programs"))
        .unwrap_or_default();
    let start_w = wide(&start);
    let title = wide("Add an app to the knobTrac launcher");
    let mut file = vec![0u16; 1024];
    // SAFETY: OPENFILENAMEW is plain data; every pointer outlives the call.
    unsafe {
        let mut ofn: OPENFILENAMEW = zeroed();
        ofn.lStructSize = size_of::<OPENFILENAMEW>() as u32;
        ofn.hwndOwner = owner;
        ofn.lpstrFilter = filter.as_ptr();
        ofn.lpstrFile = file.as_mut_ptr();
        ofn.nMaxFile = file.len() as u32;
        ofn.lpstrInitialDir = start_w.as_ptr();
        ofn.lpstrTitle = title.as_ptr();
        ofn.Flags =
            OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | OFN_NODEREFERENCELINKS;
        if GetOpenFileNameW(&mut ofn) == 0 {
            return None;
        }
    }
    let path = from_wide(&file);
    let file_name = path.rsplit(['\\', '/']).next().unwrap_or(&path);
    let name = file_name
        .rsplit_once('.')
        .map(|(stem, _)| stem)
        .unwrap_or(file_name)
        .to_string();
    Some(LauncherApp { name, path })
}

/// Open an app, shortcut or document the way double-clicking it in Explorer would.
pub fn launch(app: &LauncherApp) -> Result<(), String> {
    let (verb, path) = (wide("open"), wide(&app.path));
    // SAFETY: NUL-terminated strings; ShellExecute returns a value > 32 on success.
    let r = unsafe {
        ShellExecuteW(
            null_mut(),
            verb.as_ptr(),
            path.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    };
    if r as usize > 32 {
        Ok(())
    } else {
        Err(format!(
            "Windows could not open {} (error {})",
            app.path, r as usize
        ))
    }
}

/// Convert an icon to straight-alpha RGBA.
unsafe fn icon_to_thumb(icon: HICON) -> Option<Thumb> {
    let mut info: ICONINFO = zeroed();
    if GetIconInfo(icon, &mut info) == 0 {
        return None;
    }
    let mut bm: BITMAP = zeroed();
    let ok = !info.hbmColor.is_null()
        && GetObjectW(
            info.hbmColor,
            size_of::<BITMAP>() as i32,
            &mut bm as *mut _ as *mut c_void,
        ) != 0;
    let mut result = None;
    if ok && bm.bmWidth > 0 && bm.bmHeight > 0 {
        let (w, h) = (bm.bmWidth, bm.bmHeight);
        let mut bmi: BITMAPINFO = zeroed();
        bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = w;
        bmi.bmiHeader.biHeight = -h;
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        let dc = CreateCompatibleDC(null_mut());
        let lines = GetDIBits(
            dc,
            info.hbmColor,
            0,
            h as u32,
            bgra.as_mut_ptr() as *mut c_void,
            &mut bmi,
            DIB_RGB_COLORS,
        );
        DeleteDC(dc);
        if lines > 0 {
            let any_alpha = bgra.chunks_exact(4).any(|p| p[3] != 0);
            let mut rgba = Vec::with_capacity(bgra.len());
            for p in bgra.chunks_exact(4) {
                rgba.extend_from_slice(&[p[2], p[1], p[0], if any_alpha { p[3] } else { 255 }]);
            }
            result = Some(Thumb {
                width: w as u32,
                height: h as u32,
                rgba,
            });
        }
    }
    if !info.hbmColor.is_null() {
        DeleteObject(info.hbmColor);
    }
    if !info.hbmMask.is_null() {
        DeleteObject(info.hbmMask);
    }
    result
}

/// The icon Explorer shows for a file, as a thumbnail.
pub fn app_icon(path: &str) -> Option<Thumb> {
    let p = wide(path);
    // SAFETY: SHFILEINFOW is plain data; the returned icon is destroyed after conversion.
    unsafe {
        let mut sfi: SHFILEINFOW = zeroed();
        let r = SHGetFileInfoW(
            p.as_ptr(),
            FILE_ATTRIBUTE_NORMAL,
            &mut sfi,
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        );
        if r == 0 || sfi.hIcon.is_null() {
            return None;
        }
        let thumb = icon_to_thumb(sfi.hIcon);
        DestroyIcon(sfi.hIcon);
        thumb
    }
}

/// Icons are looked up once per path.
#[derive(Default)]
pub struct IconCache(HashMap<String, Option<Thumb>>);

impl IconCache {
    /// Look up (and remember) the icon for each path.
    pub fn load(&mut self, path: &str) {
        self.0
            .entry(path.to_string())
            .or_insert_with(|| app_icon(path));
    }

    pub fn peek(&self, path: &str) -> Option<&Thumb> {
        self.0.get(path).and_then(|t| t.as_ref())
    }
}
