//! Clipboard history for Clipboard mode.
//!
//! * Listens with AddClipboardFormatListener and snapshots every copy: all memory-based
//!   formats (text, images as DIB, files as HDROP, rich text, app-specific formats), so an
//!   entry can be put back exactly as it was copied.
//! * Kept in memory only, never written to disk, and gone when knobTrac exits.
//! * Respects privacy markers: copies flagged by password managers and other apps
//!   ("ExcludeClipboardContentFromMonitorProcessing", "CanIncludeInClipboardHistory" = 0,
//!   "Clipboard Viewer Ignore") are never recorded.
//! * Copying the same thing again moves it to the top instead of adding a duplicate.

use std::collections::hash_map::DefaultHasher;
use std::collections::VecDeque;
use std::hash::{Hash, Hasher};
use std::ptr::copy_nonoverlapping;
use std::time::Instant;

use windows_sys::Win32::Foundation::{GlobalFree, HANDLE, HWND};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
    GetClipboardFormatNameW, IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW,
    SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};

use super::wide;
use crate::clipdata::{
    dib_thumb, hdrop_names, skip_format, text_preview, utf16_text, CF_DIB, CF_DIBV5, CF_HDROP,
    CF_UNICODETEXT,
};
use crate::render::Thumb;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipKind {
    Text,
    Image,
    Files,
    Other,
}

pub struct ClipEntry {
    formats: Vec<(u32, Vec<u8>)>,
    pub kind: ClipKind,
    pub preview: String,
    pub thumb: Option<Thumb>,
    hash: u64,
    pub copied_at: Instant,
}

impl ClipEntry {
    pub fn describe_kind(&self) -> &'static str {
        match self.kind {
            ClipKind::Text => "Text",
            ClipKind::Image => "Picture",
            ClipKind::Files => "Files",
            ClipKind::Other => "Data",
        }
    }

    pub fn age(&self) -> String {
        let s = self.copied_at.elapsed().as_secs();
        match s {
            0..=59 => "just now".into(),
            60..=3599 => format!("{} min ago", s / 60),
            _ => format!("{} h ago", s / 3600),
        }
    }
}

pub struct ClipHistory {
    pub entries: VecDeque<ClipEntry>,
    pub highlight: usize,
    cap: usize,
    max_bytes: usize,
    privacy_formats: Vec<u32>,
    can_include_format: u32,
}

fn register(name: &str) -> u32 {
    // SAFETY: NUL-terminated name.
    unsafe { RegisterClipboardFormatW(wide(name).as_ptr()) }
}

fn format_name(id: u32) -> String {
    let mut buf = [0u16; 128];
    // SAFETY: buffer length passed in characters.
    let n = unsafe { GetClipboardFormatNameW(id, buf.as_mut_ptr(), buf.len() as i32) };
    if n > 0 {
        String::from_utf16_lossy(&buf[..n as usize])
    } else {
        format!("format {id}")
    }
}

/// Opening can fail briefly while another app holds the clipboard; retry a few times.
fn open(hwnd: HWND) -> bool {
    for _ in 0..10 {
        // SAFETY: plain call; balanced by CloseClipboard.
        if unsafe { OpenClipboard(hwnd) } != 0 {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    false
}

/// Copy the bytes behind a clipboard memory handle.
unsafe fn read_global(h: HANDLE) -> Option<Vec<u8>> {
    if h.is_null() {
        return None;
    }
    let size = GlobalSize(h as _);
    let p = GlobalLock(h as _) as *const u8;
    if p.is_null() {
        return None;
    }
    let mut v = vec![0u8; size];
    copy_nonoverlapping(p, v.as_mut_ptr(), size);
    GlobalUnlock(h as _);
    Some(v)
}

impl ClipHistory {
    pub fn new(cap: usize, max_mb: usize) -> ClipHistory {
        ClipHistory {
            entries: VecDeque::new(),
            highlight: 0,
            cap: cap.max(1),
            max_bytes: max_mb.max(1) * 1024 * 1024,
            privacy_formats: vec![
                register("ExcludeClipboardContentFromMonitorProcessing"),
                register("Clipboard Viewer Ignore"),
            ],
            can_include_format: register("CanIncludeInClipboardHistory"),
        }
    }

    pub fn set_limits(&mut self, cap: usize, max_mb: usize) {
        self.cap = cap.max(1);
        self.max_bytes = max_mb.max(1) * 1024 * 1024;
        self.entries.truncate(self.cap);
    }

    /// Called on WM_CLIPBOARDUPDATE. Returns a short log line describing what happened.
    pub fn capture(&mut self, hwnd: HWND) -> Option<String> {
        if !open(hwnd) {
            return Some("clipboard busy; copy not recorded".into());
        }
        // SAFETY: the clipboard is open for this block and closed before returning.
        let result = unsafe { self.snapshot() };
        // SAFETY: balanced with the successful OpenClipboard above.
        unsafe { CloseClipboard() };
        let entry = result?;
        if let Some(pos) = self.entries.iter().position(|e| e.hash == entry.hash) {
            let mut existing = self.entries.remove(pos).expect("position is valid");
            existing.copied_at = Instant::now();
            self.entries.push_front(existing);
            return None;
        }
        let line = format!(
            "clipboard: recorded {}",
            entry.describe_kind().to_lowercase()
        );
        self.entries.push_front(entry);
        self.entries.truncate(self.cap);
        Some(line)
    }

    unsafe fn snapshot(&self) -> Option<ClipEntry> {
        for &f in &self.privacy_formats {
            if f != 0 && IsClipboardFormatAvailable(f) != 0 {
                return None;
            }
        }
        if self.can_include_format != 0 && IsClipboardFormatAvailable(self.can_include_format) != 0
        {
            if let Some(v) = read_global(GetClipboardData(self.can_include_format)) {
                if v.len() >= 4 && u32::from_le_bytes([v[0], v[1], v[2], v[3]]) == 0 {
                    return None;
                }
            }
        }
        let mut formats = Vec::new();
        let mut total = 0usize;
        let has_dib = IsClipboardFormatAvailable(CF_DIB) != 0;
        let mut id = EnumClipboardFormats(0);
        while id != 0 {
            if !skip_format(id) && !(id == CF_DIBV5 && has_dib) {
                if let Some(bytes) = read_global(GetClipboardData(id)) {
                    total += bytes.len();
                    if total > self.max_bytes {
                        return None;
                    }
                    formats.push((id, bytes));
                }
            }
            id = EnumClipboardFormats(id);
        }
        if formats.is_empty() {
            return None;
        }
        let get = |id: u32| {
            formats
                .iter()
                .find(|(f, _)| *f == id)
                .map(|(_, b)| b.as_slice())
        };
        let (kind, preview, thumb) = if let Some(b) = get(CF_HDROP) {
            let names = hdrop_names(b);
            let preview = match names.len() {
                0 => "Files".to_string(),
                1 => names[0].clone(),
                n => format!("{}, {} (+{} more)", names[0], names[1], n.saturating_sub(2))
                    .replace(" (+0 more)", ""),
            };
            (ClipKind::Files, preview, None)
        } else if let Some(b) = get(CF_UNICODETEXT) {
            (ClipKind::Text, text_preview(&utf16_text(b)), None)
        } else if let Some(b) = get(CF_DIB).or_else(|| get(CF_DIBV5)) {
            match dib_thumb(b) {
                Some((w, h, t)) => (ClipKind::Image, format!("Image {w} × {h}"), Some(t)),
                None => (ClipKind::Image, "Image".into(), None),
            }
        } else {
            (
                ClipKind::Other,
                format!("Copied data ({})", format_name(formats[0].0)),
                None,
            )
        };
        let mut hasher = DefaultHasher::new();
        for (f, b) in &formats {
            f.hash(&mut hasher);
            b.hash(&mut hasher);
        }
        Some(ClipEntry {
            hash: hasher.finish(),
            formats,
            kind,
            preview,
            thumb,
            copied_at: Instant::now(),
        })
    }

    /// Put an entry back on the clipboard, exactly as it was copied.
    pub fn restore(&self, index: usize, hwnd: HWND) -> Result<(), String> {
        let entry = self.entries.get(index).ok_or("no such clipboard entry")?;
        if !open(hwnd) {
            return Err("clipboard busy".into());
        }
        // SAFETY: clipboard open; each allocation is handed to the system on success and
        // freed by us on failure.
        unsafe {
            EmptyClipboard();
            for (id, bytes) in &entry.formats {
                let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1));
                if h.is_null() {
                    continue;
                }
                let p = GlobalLock(h) as *mut u8;
                if !p.is_null() {
                    copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
                    GlobalUnlock(h);
                }
                if SetClipboardData(*id, h as HANDLE).is_null() {
                    GlobalFree(h);
                }
            }
            CloseClipboard();
        }
        Ok(())
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.highlight = 0;
    }

    /// Move the highlight; stays within the list (no wrap, so the newest is always "up").
    pub fn move_highlight(&mut self, steps: i32) {
        if self.entries.is_empty() {
            self.highlight = 0;
            return;
        }
        let max = self.entries.len() as i32 - 1;
        self.highlight = (self.highlight as i32 + steps).clamp(0, max) as usize;
    }
}
