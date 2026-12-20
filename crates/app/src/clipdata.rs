//! Pure helpers for reading clipboard data: previews, file names, image thumbnails.
//! Kept free of Windows calls so they're tested on every machine.

use crate::render::Thumb;

// Standard clipboard format ids.
pub const CF_TEXT: u32 = 1;
pub const CF_BITMAP: u32 = 2;
pub const CF_METAFILEPICT: u32 = 3;
pub const CF_OEMTEXT: u32 = 7;
pub const CF_DIB: u32 = 8;
pub const CF_PALETTE: u32 = 9;
pub const CF_UNICODETEXT: u32 = 13;
pub const CF_ENHMETAFILE: u32 = 14;
pub const CF_HDROP: u32 = 15;
pub const CF_DIBV5: u32 = 17;
pub const CF_OWNERDISPLAY: u32 = 0x80;
pub const CF_DSPTEXT: u32 = 0x81;
pub const CF_DSPENHMETAFILE: u32 = 0x8E;

/// Formats that are GDI handles (not memory) or that Windows recreates by itself.
pub fn skip_format(id: u32) -> bool {
    matches!(
        id,
        CF_BITMAP
            | CF_METAFILEPICT
            | CF_PALETTE
            | CF_ENHMETAFILE
            | CF_OWNERDISPLAY
            | CF_TEXT
            | CF_OEMTEXT
    ) || (CF_DSPTEXT..=CF_DSPENHMETAFILE).contains(&id)
        || (0x0200..=0x03FF).contains(&id) // private and GDI-object ranges
}

pub fn utf16_text(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|&u| u != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

/// First non-empty line, tidied, for the overlay.
pub fn text_preview(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("(whitespace)");
    let mut s: String = line.chars().take(200).collect();
    let more_lines = text.trim().lines().count() > 1;
    if more_lines {
        s.push_str("  …");
    }
    s
}

/// File names from a DROPFILES block.
pub fn hdrop_names(bytes: &[u8]) -> Vec<String> {
    if bytes.len() < 20 {
        return Vec::new();
    }
    let offset = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    let wide_chars = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]) != 0;
    let mut names = Vec::new();
    if !wide_chars || offset >= bytes.len() {
        return names;
    }
    let units: Vec<u16> = bytes[offset..]
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    for part in units.split(|&u| u == 0) {
        if part.is_empty() {
            break;
        }
        let path = String::from_utf16_lossy(part);
        names.push(path.rsplit(['\\', '/']).next().unwrap_or(&path).to_string());
    }
    names
}

/// Size and a small thumbnail from a packed DIB (24- or 32-bit, uncompressed or bitfields).
pub fn dib_thumb(bytes: &[u8]) -> Option<(u32, u32, Thumb)> {
    let rd = |o: usize| -> Option<u32> {
        bytes
            .get(o..o + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let header = rd(0)? as usize;
    let w = rd(4)? as i32;
    let h = rd(8)? as i32;
    let bpp = u16::from_le_bytes([*bytes.get(14)?, *bytes.get(15)?]);
    let compression = rd(16)?;
    let colors_used = rd(32)? as usize;
    if w <= 0 || h == 0 || !(bpp == 24 || bpp == 32) || !(compression == 0 || compression == 3) {
        return None;
    }
    let (w, top_down, h) = (w as u32, h < 0, h.unsigned_abs());
    let mut pixels = header + colors_used * 4;
    if compression == 3 && header == 40 {
        pixels += 12; // three DWORD colour masks follow a plain BITMAPINFOHEADER
    }
    let stride = ((w * bpp as u32).div_ceil(32) * 4) as usize;
    if pixels + stride * h as usize > bytes.len() {
        return None;
    }
    let scale = (64.0 / w.max(h) as f32).min(1.0);
    let (tw, th) = (
        ((w as f32 * scale).round() as u32).max(1),
        ((h as f32 * scale).round() as u32).max(1),
    );
    let step = (bpp / 8) as usize;
    let mut rgba = Vec::with_capacity((tw * th * 4) as usize);
    let mut any_alpha = false;
    for ty in 0..th {
        let sy = (ty as f32 / scale) as u32;
        let row = if top_down { sy } else { h - 1 - sy.min(h - 1) };
        for tx in 0..tw {
            let sx = ((tx as f32 / scale) as u32).min(w - 1);
            let i = pixels + row as usize * stride + sx as usize * step;
            let (b, g, r) = (bytes[i], bytes[i + 1], bytes[i + 2]);
            let a = if step == 4 { bytes[i + 3] } else { 255 };
            any_alpha |= a != 0;
            rgba.extend_from_slice(&[r, g, b, a]);
        }
    }
    if !any_alpha {
        // Most 32-bit clipboard images leave alpha at 0: treat them as opaque.
        for px in rgba.chunks_exact_mut(4) {
            px[3] = 255;
        }
    }
    Some((
        w,
        h,
        Thumb {
            width: tw,
            height: th,
            rgba,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews() {
        assert_eq!(text_preview("\n  hello world \nsecond"), "hello world  …");
        assert_eq!(text_preview("one line"), "one line");
        let mut drop = vec![20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0];
        for s in [r"C:\a\report.pdf", r"C:\b\notes.txt"] {
            for u in s.encode_utf16() {
                drop.extend_from_slice(&u.to_le_bytes());
            }
            drop.extend_from_slice(&[0, 0]);
        }
        drop.extend_from_slice(&[0, 0]);
        assert_eq!(hdrop_names(&drop), vec!["report.pdf", "notes.txt"]);
    }

    #[test]
    fn dib_thumbnail_bottom_up_24bit() {
        // 2×2 image: bottom row blue, top row red.
        let mut dib = vec![0u8; 40];
        dib[0] = 40;
        dib[4] = 2;
        dib[8] = 2;
        dib[12] = 1;
        dib[14] = 24;
        let row_bottom = [255, 0, 0, 255, 0, 0, 0, 0]; // BGR blue ×2 + padding
        let row_top = [0, 0, 255, 0, 0, 255, 0, 0]; // BGR red ×2 + padding
        dib.extend_from_slice(&row_bottom);
        dib.extend_from_slice(&row_top);
        let (w, h, t) = dib_thumb(&dib).unwrap();
        assert_eq!((w, h, t.width, t.height), (2, 2, 2, 2));
        assert_eq!(&t.rgba[0..4], &[255, 0, 0, 255], "top-left is red");
        assert_eq!(&t.rgba[8..12], &[0, 0, 255, 255], "bottom-left is blue");
    }

    #[test]
    fn skips_gdi_and_synthesized_formats() {
        assert!(skip_format(CF_BITMAP) && skip_format(CF_TEXT) && skip_format(0x0300));
        assert!(!skip_format(CF_UNICODETEXT) && !skip_format(CF_DIB) && !skip_format(0xC123));
    }
}
