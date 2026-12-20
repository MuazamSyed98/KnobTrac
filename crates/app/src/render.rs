//! Draws the overlay panels into pixel buffers. Pure Rust (tiny-skia shapes + fontdue text),
//! no Windows calls, so the design can be previewed and tested on any machine:
//!
//!   cargo run -p knobtrac --example preview -- out-dir
//!
//! Visual direction: charcoal panel, crisp type, restrained cyan accent, small instrument-panel
//! details (corner brackets, tick-marked divider). Sizes are in logical pixels × `scale` (DPI).

use fontdue::Font;
use tiny_skia::{Color, FillRule, LineCap, Paint, PathBuilder, Pixmap, Rect, Stroke, Transform};

use knobtrac_core::controller::PickerView;
use knobtrac_core::Mode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    /// `#RRGGBB`
    pub fn parse(hex: &str) -> Option<Rgb> {
        let h = hex.strip_prefix('#')?;
        if h.len() != 6 {
            return None;
        }
        let p = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
        Some(Rgb(p(0)?, p(2)?, p(4)?))
    }
}

const BG: Rgb = Rgb(0x0E, 0x10, 0x13);
const BORDER: Rgb = Rgb(0x27, 0x2C, 0x34);
const ROW: Rgb = Rgb(0x14, 0x17, 0x1C);
const TILE: Rgb = Rgb(0x1A, 0x1E, 0x24);
const TEXT: Rgb = Rgb(0xE8, 0xEC, 0xF1);
const MUTED: Rgb = Rgb(0x8A, 0x93, 0xA0);
const DIM: Rgb = Rgb(0x5B, 0x63, 0x70);
const ICON: Rgb = Rgb(0xAE, 0xB6, 0xC2);

pub struct Theme {
    pub accent: Rgb,
}

pub struct Fonts {
    pub regular: Font,
    pub semibold: Font,
}

impl Fonts {
    pub fn from_bytes(regular: &[u8], semibold: &[u8]) -> Result<Fonts, String> {
        let load = |b: &[u8]| {
            Font::from_bytes(b, fontdue::FontSettings::default()).map_err(|e| e.to_string())
        };
        Ok(Fonts {
            regular: load(regular)?,
            semibold: load(semibold)?,
        })
    }
}

/// A rendered panel: premultiplied RGBA pixels plus clickable regions (physical pixels).
pub struct Rendered {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// Clickable rows: (row index, [x0, y0, x1, y1]).
    pub hits: Vec<(usize, [f32; 4])>,
}

impl Rendered {
    /// Index of the row at (x, y), if any.
    pub fn hit(&self, x: f32, y: f32) -> Option<usize> {
        self.hits
            .iter()
            .find(|(_, r)| x >= r[0] && x < r[2] && y >= r[1] && y < r[3])
            .map(|(m, _)| *m)
    }
}

fn paint(c: Rgb, alpha: f32) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(Color::from_rgba8(
        c.0,
        c.1,
        c.2,
        (alpha.clamp(0.0, 1.0) * 255.0).round() as u8,
    ));
    p.anti_alias = true;
    p
}

fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w / 2.0).min(h / 2.0);
    let k = 0.552_284_8 * r; // circle approximation constant
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}

struct Canvas {
    px: Pixmap,
    s: f32,
}

// Drawing primitives naturally take position, size, colour and alpha together.
#[allow(clippy::too_many_arguments)]
impl Canvas {
    fn new(w: f32, h: f32, s: f32) -> Canvas {
        let px = Pixmap::new((w * s).ceil() as u32, (h * s).ceil() as u32).expect("non-zero size");
        Canvas { px, s }
    }

    fn fill_round(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, c: Rgb, a: f32) {
        let s = self.s;
        if let Some(p) = rounded(x * s, y * s, w * s, h * s, r * s) {
            self.px.fill_path(
                &p,
                &paint(c, a),
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
    }

    fn stroke_round(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, c: Rgb, a: f32, width: f32) {
        let s = self.s;
        let half = width * s / 2.0;
        if let Some(p) = rounded(
            x * s + half,
            y * s + half,
            w * s - 2.0 * half,
            h * s - 2.0 * half,
            r * s,
        ) {
            let st = Stroke {
                width: width * s,
                ..Stroke::default()
            };
            self.px
                .stroke_path(&p, &paint(c, a), &st, Transform::identity(), None);
        }
    }

    fn fill_rect(&mut self, x: f32, y: f32, w: f32, h: f32, c: Rgb, a: f32) {
        let s = self.s;
        if let Some(r) = Rect::from_xywh(x * s, y * s, w * s, h * s) {
            self.px
                .fill_rect(r, &paint(c, a), Transform::identity(), None);
        }
    }

    /// Stroke a polyline given in logical coordinates relative to (ox, oy).
    fn lines(
        &mut self,
        ox: f32,
        oy: f32,
        pts: &[(f32, f32)],
        close: bool,
        c: Rgb,
        a: f32,
        width: f32,
    ) {
        let s = self.s;
        let mut pb = PathBuilder::new();
        for (i, &(x, y)) in pts.iter().enumerate() {
            let (x, y) = ((ox + x) * s, (oy + y) * s);
            if i == 0 {
                pb.move_to(x, y)
            } else {
                pb.line_to(x, y)
            }
        }
        if close {
            pb.close();
        }
        if let Some(p) = pb.finish() {
            let st = Stroke {
                width: width * s,
                line_cap: LineCap::Round,
                line_join: tiny_skia::LineJoin::Round,
                ..Stroke::default()
            };
            self.px
                .stroke_path(&p, &paint(c, a), &st, Transform::identity(), None);
        }
    }

    fn arc(&mut self, cx: f32, cy: f32, r: f32, a0: f32, a1: f32, c: Rgb, a: f32, width: f32) {
        let n = (((a1 - a0).abs() / 6.0).ceil() as usize).max(8);
        let pts: Vec<(f32, f32)> = (0..=n)
            .map(|i| {
                let t = (a0 + (a1 - a0) * i as f32 / n as f32).to_radians();
                (cx + r * t.cos(), cy + r * t.sin())
            })
            .collect();
        self.lines(0.0, 0.0, &pts, false, c, a, width);
    }

    /// Soft drop shadow made from stacked, slightly larger translucent rounded rects.
    fn shadow(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, spread: f32) {
        let steps = 14;
        for i in (1..=steps).rev() {
            let d = spread * i as f32 / steps as f32;
            let a = 0.028 * (1.0 - i as f32 / (steps as f32 + 1.0));
            self.fill_round(
                x - d,
                y - d + spread * 0.25,
                w + 2.0 * d,
                h + 2.0 * d,
                r + d,
                Rgb(0, 0, 0),
                a,
            );
        }
    }

    fn measure(&self, font: &Font, size: f32, tracking: f32, text: &str) -> f32 {
        let px = size * self.s;
        let mut w = 0.0;
        let mut prev: Option<char> = None;
        for ch in text.chars() {
            if let Some(p) = prev {
                w += font.horizontal_kern(p, ch, px).unwrap_or(0.0);
            }
            w += font.metrics(ch, px).advance_width + tracking * self.s;
            prev = Some(ch);
        }
        (w - if text.is_empty() {
            0.0
        } else {
            tracking * self.s
        }) / self.s
    }

    /// Draw text with its baseline at `y` (logical px). Returns the logical width.
    fn text(
        &mut self,
        font: &Font,
        size: f32,
        tracking: f32,
        x: f32,
        y: f32,
        text: &str,
        c: Rgb,
        a: f32,
    ) -> f32 {
        let s = self.s;
        let px = size * s;
        let (w, h) = (self.px.width() as i32, self.px.height() as i32);
        let mut pen = x * s;
        let base = y * s;
        let mut prev: Option<char> = None;
        let data = self.px.data_mut();
        for ch in text.chars() {
            if let Some(p) = prev {
                pen += font.horizontal_kern(p, ch, px).unwrap_or(0.0);
            }
            let (m, bmp) = font.rasterize(ch, px);
            let gx = (pen + m.xmin as f32).round() as i32;
            let gy = (base - m.height as f32 - m.ymin as f32).round() as i32;
            for row in 0..m.height as i32 {
                for col in 0..m.width as i32 {
                    let (tx, ty) = (gx + col, gy + row);
                    if tx < 0 || ty < 0 || tx >= w || ty >= h {
                        continue;
                    }
                    let cov = bmp[(row * m.width as i32 + col) as usize] as f32 / 255.0 * a;
                    if cov <= 0.0 {
                        continue;
                    }
                    let i = ((ty * w + tx) * 4) as usize;
                    // Premultiplied "source over" blend.
                    let inv = 1.0 - cov;
                    data[i] = (c.0 as f32 * cov + data[i] as f32 * inv).round() as u8;
                    data[i + 1] = (c.1 as f32 * cov + data[i + 1] as f32 * inv).round() as u8;
                    data[i + 2] = (c.2 as f32 * cov + data[i + 2] as f32 * inv).round() as u8;
                    data[i + 3] = (255.0 * cov + data[i + 3] as f32 * inv).round() as u8;
                }
            }
            pen += m.advance_width + tracking * s;
            prev = Some(ch);
        }
        pen / s - x
    }

    fn brackets(&mut self, x: f32, y: f32, w: f32, h: f32, c: Rgb, a: f32) {
        let (i, l) = (7.0, 9.0);
        let (x0, y0, x1, y1) = (x + i, y + i, x + w - i, y + h - i);
        self.lines(
            0.0,
            0.0,
            &[(x0, y0 + l), (x0, y0), (x0 + l, y0)],
            false,
            c,
            a,
            1.25,
        );
        self.lines(
            0.0,
            0.0,
            &[(x1 - l, y0), (x1, y0), (x1, y0 + l)],
            false,
            c,
            a,
            1.25,
        );
        self.lines(
            0.0,
            0.0,
            &[(x0, y1 - l), (x0, y1), (x0 + l, y1)],
            false,
            c,
            a,
            1.25,
        );
        self.lines(
            0.0,
            0.0,
            &[(x1 - l, y1), (x1, y1), (x1, y1 - l)],
            false,
            c,
            a,
            1.25,
        );
    }

    fn tick_divider(&mut self, x: f32, y: f32, w: f32) {
        self.fill_rect(x, y, w, 1.0, BORDER, 1.0);
        let mut t = x;
        while t <= x + w {
            self.fill_rect(t, y - 2.0, 1.0, 2.0, DIM, 0.55);
            t += 8.0;
        }
    }

    /// Draw an RGBA (straight alpha) thumbnail scaled to fit a box, clipped to rounded corners.
    fn image(&mut self, t: &Thumb, x: f32, y: f32, w: f32, h: f32, r: f32) {
        let Some(mut px) = Pixmap::new(t.width.max(1), t.height.max(1)) else {
            return;
        };
        for (d, src) in px
            .data_mut()
            .chunks_exact_mut(4)
            .zip(t.rgba.chunks_exact(4))
        {
            let a = src[3] as u16;
            d[0] = (src[0] as u16 * a / 255) as u8;
            d[1] = (src[1] as u16 * a / 255) as u8;
            d[2] = (src[2] as u16 * a / 255) as u8;
            d[3] = src[3];
        }
        let s = self.s;
        let k = (w / t.width as f32).min(h / t.height as f32) * s;
        let (dw, dh) = (t.width as f32 * k, t.height as f32 * k);
        let (ox, oy) = (x * s + (w * s - dw) / 2.0, y * s + (h * s - dh) / 2.0);
        let mask = rounded(x * s, y * s, w * s, h * s, r * s).and_then(|p| {
            let mut m = tiny_skia::Mask::new(self.px.width(), self.px.height())?;
            m.fill_path(&p, FillRule::Winding, true, Transform::identity());
            Some(m)
        });
        let paint = tiny_skia::PixmapPaint {
            quality: tiny_skia::FilterQuality::Bicubic,
            ..Default::default()
        };
        self.px.draw_pixmap(
            0,
            0,
            px.as_ref(),
            &paint,
            Transform::from_row(k, 0.0, 0.0, k, ox, oy),
            mask.as_ref(),
        );
    }

    fn finish(self, hits: Vec<(usize, [f32; 4])>) -> Rendered {
        Rendered {
            width: self.px.width(),
            height: self.px.height(),
            rgba: self.px.take(),
            hits,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glyph {
    Mode(Mode),
    Paused,
    /// Clipboard entry kinds.
    Text,
    Picture,
    Files,
    Data,
    /// A launcher entry without an icon.
    App,
}

/// A small RGBA picture (straight alpha): an app icon or an image thumbnail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thumb {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Draw an icon centred in a 20×20 box at (x, y).
fn icon(cv: &mut Canvas, g: Glyph, x: f32, y: f32, c: Rgb, bg: Rgb) {
    let w = 1.7;
    match g {
        Glyph::Mode(Mode::Volume) => {
            cv.lines(
                x,
                y,
                &[
                    (2.5, 7.5),
                    (6.0, 7.5),
                    (10.5, 3.8),
                    (10.5, 16.2),
                    (6.0, 12.5),
                    (2.5, 12.5),
                ],
                true,
                c,
                1.0,
                w,
            );
            cv.arc(x + 11.5, y + 10.0, 3.4, -50.0, 50.0, c, 1.0, w);
            cv.arc(x + 11.5, y + 10.0, 6.6, -52.0, 52.0, c, 1.0, w);
        }
        Glyph::Mode(Mode::BrowserTabs) => {
            cv.lines(
                x,
                y,
                &[
                    (6.5, 5.5),
                    (6.5, 2.0),
                    (19.0, 2.0),
                    (19.0, 13.5),
                    (15.5, 13.5),
                ],
                false,
                c,
                0.55,
                w,
            );
            cv.fill_round(x + 1.0, y + 5.5, 14.5, 13.0, 2.4, bg, 1.0);
            cv.stroke_round(x + 1.0, y + 5.5, 14.5, 13.0, 2.4, c, 1.0, w);
            cv.lines(x, y, &[(1.3, 9.4), (15.2, 9.4)], false, c, 1.0, w);
        }
        Glyph::Mode(Mode::Scroll) => {
            cv.stroke_round(x + 5.5, y + 1.5, 9.0, 17.0, 4.5, c, 1.0, w);
            cv.lines(x, y, &[(10.0, 5.0), (10.0, 8.0)], false, c, 1.0, w);
            cv.lines(
                x,
                y,
                &[(8.4, 12.6), (10.0, 14.4), (11.6, 12.6)],
                false,
                c,
                0.7,
                1.4,
            );
        }
        Glyph::Mode(Mode::WindowSwitcher) => {
            cv.fill_round(x + 2.0, y + 2.0, 7.0, 7.0, 1.8, c, 1.0);
            cv.stroke_round(x + 11.0, y + 2.0, 7.0, 7.0, 1.8, c, 0.8, 1.5);
            cv.stroke_round(x + 2.0, y + 11.0, 7.0, 7.0, 1.8, c, 0.8, 1.5);
            cv.stroke_round(x + 11.0, y + 11.0, 7.0, 7.0, 1.8, c, 0.8, 1.5);
        }
        Glyph::Mode(Mode::Brightness) => {
            cv.stroke_round(x + 6.2, y + 6.2, 7.6, 7.6, 3.8, c, 1.0, w);
            for k in 0..8 {
                let t = (k as f32 * 45.0).to_radians();
                let (c0, s0) = (t.cos(), t.sin());
                cv.lines(
                    x,
                    y,
                    &[
                        (10.0 + 6.4 * c0, 10.0 + 6.4 * s0),
                        (10.0 + 8.6 * c0, 10.0 + 8.6 * s0),
                    ],
                    false,
                    c,
                    1.0,
                    w,
                );
            }
        }
        Glyph::Mode(Mode::UndoRedo) => {
            // An arc over the top with an arrowhead on the left end: "undo".
            cv.arc(x + 10.5, y + 12.0, 6.5, 180.0, 360.0, c, 1.0, w);
            cv.lines(
                x,
                y,
                &[(1.6, 9.2), (4.0, 12.4), (7.0, 10.0)],
                false,
                c,
                1.0,
                w,
            );
            cv.lines(x, y, &[(17.0, 12.0), (17.0, 14.5)], false, c, 0.55, w);
        }
        Glyph::Mode(Mode::Arrows) => {
            cv.lines(
                x,
                y,
                &[(7.0, 5.5), (10.0, 2.5), (13.0, 5.5)],
                false,
                c,
                1.0,
                w,
            );
            cv.lines(
                x,
                y,
                &[(7.0, 14.5), (10.0, 17.5), (13.0, 14.5)],
                false,
                c,
                1.0,
                w,
            );
            cv.lines(
                x,
                y,
                &[(5.5, 7.0), (2.5, 10.0), (5.5, 13.0)],
                false,
                c,
                1.0,
                w,
            );
            cv.lines(
                x,
                y,
                &[(14.5, 7.0), (17.5, 10.0), (14.5, 13.0)],
                false,
                c,
                1.0,
                w,
            );
            cv.fill_round(x + 8.6, y + 8.6, 2.8, 2.8, 1.4, c, 1.0);
        }
        Glyph::Mode(Mode::Clipboard) => {
            cv.stroke_round(x + 3.5, y + 3.5, 13.0, 15.0, 2.4, c, 1.0, w);
            cv.fill_round(x + 6.5, y + 1.5, 7.0, 4.0, 1.4, bg, 1.0);
            cv.stroke_round(x + 6.5, y + 1.5, 7.0, 4.0, 1.4, c, 1.0, 1.5);
            cv.lines(x, y, &[(7.0, 10.0), (13.0, 10.0)], false, c, 0.75, 1.5);
            cv.lines(x, y, &[(7.0, 13.5), (11.5, 13.5)], false, c, 0.75, 1.5);
        }
        Glyph::Mode(Mode::Launcher) => {
            cv.stroke_round(x + 2.5, y + 4.5, 13.0, 13.0, 3.0, c, 0.7, w);
            cv.lines(x, y, &[(8.5, 11.5), (17.0, 3.0)], false, c, 1.0, w);
            cv.lines(
                x,
                y,
                &[(11.5, 3.0), (17.0, 3.0), (17.0, 8.5)],
                false,
                c,
                1.0,
                w,
            );
        }
        Glyph::Text => {
            for (i, l) in [12.0, 14.0, 9.0].iter().enumerate() {
                let yy = 5.5 + i as f32 * 4.5;
                cv.lines(x, y, &[(3.0, yy), (3.0 + l, yy)], false, c, 1.0, w);
            }
        }
        Glyph::Picture => {
            cv.stroke_round(x + 2.0, y + 3.5, 16.0, 13.0, 2.4, c, 1.0, w);
            cv.lines(
                x,
                y,
                &[
                    (3.0, 15.0),
                    (8.0, 10.0),
                    (11.5, 13.0),
                    (14.0, 11.0),
                    (17.0, 14.0),
                ],
                false,
                c,
                1.0,
                w,
            );
            cv.fill_round(x + 12.0, y + 6.0, 2.6, 2.6, 1.3, c, 1.0);
        }
        Glyph::Files => {
            cv.lines(
                x,
                y,
                &[
                    (5.0, 4.0),
                    (5.0, 2.5),
                    (13.0, 2.5),
                    (16.5, 6.0),
                    (16.5, 15.0),
                    (15.0, 15.0),
                ],
                false,
                c,
                0.55,
                w,
            );
            cv.fill_round(x + 2.5, y + 5.0, 11.5, 13.5, 1.8, bg, 1.0);
            cv.stroke_round(x + 2.5, y + 5.0, 11.5, 13.5, 1.8, c, 1.0, w);
        }
        Glyph::Data => {
            cv.stroke_round(x + 3.0, y + 3.0, 14.0, 14.0, 3.0, c, 1.0, w);
            cv.fill_round(x + 6.5, y + 9.0, 2.2, 2.2, 1.1, c, 1.0);
            cv.fill_round(x + 9.0, y + 9.0, 2.2, 2.2, 1.1, c, 1.0);
            cv.fill_round(x + 11.5, y + 9.0, 2.2, 2.2, 1.1, c, 1.0);
        }
        Glyph::App => {
            cv.stroke_round(x + 3.0, y + 3.0, 14.0, 14.0, 4.0, c, 1.0, w);
            cv.fill_round(x + 7.0, y + 7.0, 6.0, 6.0, 1.8, c, 0.8);
        }
        Glyph::Paused => {
            cv.fill_round(x + 5.0, y + 3.5, 3.4, 13.0, 1.2, c, 1.0);
            cv.fill_round(x + 11.6, y + 3.5, 3.4, 13.0, 1.2, c, 1.0);
        }
    }
}

const SHADOW: f32 = 18.0;

/// What a row shows on the left.
pub enum RowIcon<'a> {
    Glyph(Glyph),
    Thumb(&'a Thumb),
}

pub struct Row<'a> {
    pub icon: RowIcon<'a>,
    pub label: String,
    pub detail: Option<String>,
    /// A small outlined tag on the right, e.g. "ACTIVE".
    pub tag: Option<&'a str>,
}

pub struct Panel<'a> {
    pub title: &'a str,
    pub subtitle: &'a str,
    pub rows: Vec<Row<'a>>,
    pub highlight: usize,
    pub footer: &'a str,
    /// Shown instead of rows when there are none.
    pub empty: Option<(&'a str, &'a str)>,
    /// At most this many rows are drawn; the window follows the highlight.
    pub max_rows: usize,
}

fn truncate(cv: &Canvas, font: &Font, size: f32, text: &str, max_w: f32) -> String {
    if cv.measure(font, size, 0.0, text) <= max_w {
        return text.to_string();
    }
    let mut out: String = text.chars().collect();
    while !out.is_empty() && cv.measure(font, size, 0.0, &format!("{out}…")) > max_w {
        out.pop();
    }
    format!("{}…", out.trim_end())
}

/// A list panel: the mode picker, clipboard history and launcher all use this.
/// `hits` hold each drawn row's index (into `panel.rows`) and rectangle in physical pixels.
pub fn panel(p: &Panel, theme: &Theme, f: &Fonts, scale: f32) -> Rendered {
    let a = theme.accent;
    let has_detail = p.rows.iter().any(|r| r.detail.is_some());
    let (pw, row_h, gap) = (
        if has_detail || p.rows.is_empty() {
            360.0
        } else {
            304.0
        },
        if has_detail { 54.0 } else { 46.0 },
        4.0,
    );
    let tile = if has_detail { 36.0 } else { 32.0 };
    let header = 46.0;
    let total = p.rows.len();
    let shown = total.min(p.max_rows.max(1));
    let first = if total <= shown {
        0
    } else {
        p.highlight.saturating_sub(shown / 2).min(total - shown)
    };
    let body_h = if total == 0 {
        84.0
    } else {
        shown as f32 * (row_h + gap) - gap
    };
    let footer = 40.0;
    let ph = header + 10.0 + body_h + 10.0 + footer;
    let (x, y) = (SHADOW, SHADOW);
    let mut cv = Canvas::new(pw + 2.0 * SHADOW, ph + 2.0 * SHADOW, scale);

    cv.shadow(x, y, pw, ph, 16.0, SHADOW - 2.0);
    cv.fill_round(x, y, pw, ph, 16.0, BG, 0.97);
    cv.stroke_round(x, y, pw, ph, 16.0, BORDER, 1.0, 1.0);
    cv.brackets(x, y, pw, ph, a, 0.55);

    cv.text(&f.semibold, 10.5, 2.4, x + 20.0, y + 28.0, p.title, a, 0.9);
    let sub = if total > shown {
        format!("{} / {}", p.highlight + 1, total)
    } else {
        p.subtitle.to_string()
    };
    let lw = cv.measure(&f.semibold, 10.5, 2.4, &sub);
    cv.text(
        &f.semibold,
        10.5,
        2.4,
        x + pw - 20.0 - lw,
        y + 28.0,
        &sub,
        MUTED,
        1.0,
    );
    cv.tick_divider(x + 16.0, y + header, pw - 32.0);

    let mut hits = Vec::new();
    let mut ry = y + header + 10.0;
    if total == 0 {
        if let Some((line1, line2)) = p.empty {
            let line1 = truncate(&cv, &f.semibold, 14.0, line1, pw - 40.0);
            let w1 = cv.measure(&f.semibold, 14.0, 0.0, &line1);
            cv.text(
                &f.semibold,
                14.0,
                0.0,
                x + (pw - w1) / 2.0,
                ry + 36.0,
                &line1,
                TEXT,
                1.0,
            );
            let line2 = truncate(&cv, &f.regular, 12.0, line2, pw - 40.0);
            let w2 = cv.measure(&f.regular, 12.0, 0.0, &line2);
            cv.text(
                &f.regular,
                12.0,
                0.0,
                x + (pw - w2) / 2.0,
                ry + 58.0,
                &line2,
                MUTED,
                1.0,
            );
        }
    }
    for (idx, row) in p.rows.iter().enumerate().skip(first).take(shown) {
        let (rx, rw) = (x + 10.0, pw - 20.0);
        let hl = idx == p.highlight;
        if hl {
            cv.fill_round(rx, ry, rw, row_h, 11.0, a, 0.10);
            cv.stroke_round(rx, ry, rw, row_h, 11.0, a, 0.45, 1.0);
            cv.fill_round(rx + 4.0, ry + 14.0, 3.0, row_h - 28.0, 1.5, a, 1.0);
        } else {
            cv.fill_round(rx, ry, rw, row_h, 11.0, ROW, 0.9);
        }
        let (tx, ty) = (rx + 14.0, ry + (row_h - tile) / 2.0);
        cv.fill_round(tx, ty, tile, tile, 9.0, TILE, 1.0);
        match &row.icon {
            RowIcon::Glyph(g) => {
                if hl {
                    cv.fill_round(tx, ty, tile, tile, 9.0, a, 0.18);
                }
                let off = (tile - 20.0) / 2.0;
                icon(
                    &mut cv,
                    *g,
                    tx + off,
                    ty + off,
                    if hl { a } else { ICON },
                    TILE,
                );
            }
            RowIcon::Thumb(t) => cv.image(t, tx + 2.0, ty + 2.0, tile - 4.0, tile - 4.0, 7.0),
        }
        let lx = tx + tile + 14.0;
        let mut right = rx + rw - 14.0;
        if let Some(tag) = row.tag {
            let tw = cv.measure(&f.semibold, 9.0, 1.4, tag);
            let (bw, bh) = (tw + 14.0, 18.0);
            let bx = right - bw;
            let by = ry + (row_h - bh) / 2.0;
            cv.stroke_round(bx, by, bw, bh, 9.0, a, 0.6, 1.0);
            cv.text(&f.semibold, 9.0, 1.4, bx + 7.0, by + 12.6, tag, a, 0.95);
            right = bx - 10.0;
        }
        let label_c = if hl { TEXT } else { Rgb(0xC9, 0xCF, 0xD8) };
        match &row.detail {
            Some(d) => {
                let l = truncate(&cv, &f.semibold, 14.5, &row.label, right - lx);
                cv.text(&f.semibold, 14.5, 0.0, lx, ry + 23.0, &l, label_c, 1.0);
                let d = truncate(&cv, &f.regular, 11.5, d, right - lx);
                cv.text(&f.regular, 11.5, 0.0, lx, ry + 41.0, &d, MUTED, 1.0);
            }
            None => {
                let l = truncate(&cv, &f.semibold, 15.0, &row.label, right - lx);
                cv.text(
                    &f.semibold,
                    15.0,
                    0.0,
                    lx,
                    ry + row_h / 2.0 + 5.3,
                    &l,
                    label_c,
                    1.0,
                );
            }
        }
        let s = scale;
        hits.push((idx, [rx * s, ry * s, (rx + rw) * s, (ry + row_h) * s]));
        ry += row_h + gap;
    }

    let fy = y + header + 10.0 + body_h + 10.0;
    cv.fill_rect(x + 16.0, fy, pw - 32.0, 1.0, BORDER, 1.0);
    let hw = cv.measure(&f.semibold, 9.5, 1.5, p.footer);
    cv.text(
        &f.semibold,
        9.5,
        1.5,
        x + (pw - hw) / 2.0,
        fy + 25.0,
        p.footer,
        DIM,
        1.0,
    );

    cv.finish(hits)
}

/// The mode picker. Hit indices are positions in `view.modes`.
pub fn picker(view: &PickerView, theme: &Theme, f: &Fonts, scale: f32) -> Rendered {
    let rows = view
        .modes
        .iter()
        .map(|&m| Row {
            icon: RowIcon::Glyph(Glyph::Mode(m)),
            label: m.label().to_string(),
            detail: None,
            tag: (m == view.current).then_some("ACTIVE"),
        })
        .collect();
    let highlight = view
        .modes
        .iter()
        .position(|&m| m == view.highlight)
        .unwrap_or(0);
    panel(
        &Panel {
            title: "KNOBTRAC",
            subtitle: "SELECT MODE",
            rows,
            highlight,
            footer: "TURN TO CHOOSE  ·  CLICK TO SELECT",
            empty: None,
            max_rows: 12,
        },
        theme,
        f,
        scale,
    )
}

/// The tray icon: a knob ring with an indicator notch. Straight-alpha RGBA, `size`×`size`.
pub fn tray_icon(size: u32, accent: Rgb, paused: bool) -> Thumb {
    let s = size as f32 / 32.0;
    let mut cv = Canvas::new(32.0, 32.0, s);
    let c = if paused {
        Rgb(0x8A, 0x93, 0xA0)
    } else {
        accent
    };
    cv.fill_round(2.0, 2.0, 28.0, 28.0, 14.0, Rgb(0x12, 0x15, 0x19), 1.0);
    cv.arc(16.0, 16.0, 10.5, 0.0, 360.0, c, 1.0, 3.4);
    cv.lines(0.0, 0.0, &[(16.0, 9.0), (16.0, 14.0)], false, c, 1.0, 3.4);
    if paused {
        cv.fill_round(12.0, 17.0, 2.6, 7.0, 1.0, c, 1.0);
        cv.fill_round(17.4, 17.0, 2.6, 7.0, 1.0, c, 1.0);
    }
    let r = cv.finish(Vec::new());
    // Un-premultiply for Windows icon creation.
    let mut rgba = r.rgba;
    for px in rgba.chunks_exact_mut(4) {
        let a = px[3] as u16;
        for ch in &mut px[..3] {
            if let Some(v) = (*ch as u16 * 255 + a / 2).checked_div(a) {
                *ch = v.min(255) as u8;
            }
        }
    }
    Thumb {
        width: r.width,
        height: r.height,
        rgba,
    }
}

/// The small mode display that fades after a moment.
/// `value` (0–100) draws a progress ring around the icon, e.g. for brightness.
pub fn hud(
    glyph: Glyph,
    title: &str,
    detail: Option<&str>,
    value: Option<u8>,
    theme: &Theme,
    f: &Fonts,
    scale: f32,
) -> Rendered {
    let a = theme.accent;
    let (pw, ph) = (268.0, 72.0);
    let (x, y) = (SHADOW, SHADOW);
    let mut cv = Canvas::new(pw + 2.0 * SHADOW, ph + 2.0 * SHADOW, scale);

    cv.shadow(x, y, pw, ph, 18.0, SHADOW - 2.0);
    cv.fill_round(x, y, pw, ph, 18.0, BG, 0.97);
    cv.stroke_round(x, y, pw, ph, 18.0, BORDER, 1.0, 1.0);
    cv.brackets(x, y, pw, ph, a, 0.45);

    let (tx, ty) = (x + 14.0, y + 14.0);
    match value {
        Some(v) => {
            // Ring: a dim track with the value as an accent arc starting at 12 o'clock.
            let (cx, cy, r) = (tx + 22.0, ty + 22.0, 20.0);
            cv.fill_round(tx + 2.0, ty + 2.0, 40.0, 40.0, 20.0, TILE, 1.0);
            cv.arc(cx, cy, r, 0.0, 360.0, BORDER, 1.0, 3.0);
            let sweep = 360.0 * v.min(100) as f32 / 100.0;
            if sweep > 0.0 {
                cv.arc(cx, cy, r, -90.0, -90.0 + sweep, a, 1.0, 3.0);
            }
        }
        None => {
            cv.fill_round(tx, ty, 44.0, 44.0, 12.0, TILE, 1.0);
            cv.fill_round(tx, ty, 44.0, 44.0, 12.0, a, 0.16);
            cv.stroke_round(tx, ty, 44.0, 44.0, 12.0, a, 0.35, 1.0);
        }
    }
    icon(&mut cv, glyph, tx + 12.0, ty + 12.0, a, TILE);

    let lx = x + 72.0;
    match detail {
        Some(d) => {
            cv.text(&f.semibold, 17.0, 0.0, lx, y + 33.0, title, TEXT, 1.0);
            cv.text(&f.regular, 12.5, 0.0, lx, y + 53.0, d, MUTED, 1.0);
        }
        None => {
            cv.text(
                &f.semibold,
                9.0,
                2.0,
                lx,
                y + 28.0,
                "KNOBTRAC · MODE",
                DIM,
                1.0,
            );
            cv.text(&f.semibold, 17.0, 0.0, lx, y + 50.0, title, TEXT, 1.0);
        }
    }
    // A short accent hairline along the bottom edge.
    cv.fill_round(x + pw / 2.0 - 28.0, y + ph - 2.0, 56.0, 2.0, 1.0, a, 0.8);

    cv.finish(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fonts() -> Option<Fonts> {
        // Any TrueType/OpenType font works for layout tests; skip when none is installed.
        let candidates = [
            "/usr/share/fonts/opentype/inter/Inter-Regular.otf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            r"C:\Windows\Fonts\segoeui.ttf",
        ];
        let path = candidates
            .iter()
            .find(|p| std::path::Path::new(p).exists())?;
        let bytes = std::fs::read(path).ok()?;
        Fonts::from_bytes(&bytes, &bytes).ok()
    }

    #[test]
    fn parses_accent() {
        assert_eq!(Rgb::parse("#22D3EE"), Some(Rgb(0x22, 0xD3, 0xEE)));
        assert_eq!(Rgb::parse("22D3EE"), None);
    }

    #[test]
    fn picker_hit_regions_match_rows() {
        let Some(f) = fonts() else { return };
        let view = PickerView {
            modes: Mode::ALL.to_vec(),
            highlight: Mode::BrowserTabs,
            current: Mode::Volume,
        };
        for scale in [1.0, 1.5] {
            let r = picker(
                &view,
                &Theme {
                    accent: Rgb(0x22, 0xD3, 0xEE),
                },
                &f,
                scale,
            );
            assert_eq!(r.rgba.len(), (r.width * r.height * 4) as usize);
            assert_eq!(r.hits.len(), Mode::ALL.len());
            for (i, rect) in &r.hits {
                let (cx, cy) = ((rect[0] + rect[2]) / 2.0, (rect[1] + rect[3]) / 2.0);
                assert_eq!(r.hit(cx, cy), Some(*i));
            }
            assert_eq!(r.hit(0.0, 0.0), None, "shadow margin is not clickable");
        }
    }

    fn list_panel(n: usize, highlight: usize, thumb: &Thumb) -> Panel<'_> {
        Panel {
            title: "CLIPBOARD",
            subtitle: "HISTORY",
            rows: (0..n)
                .map(|i| Row {
                    icon: if i % 2 == 0 {
                        RowIcon::Glyph(Glyph::Text)
                    } else {
                        RowIcon::Thumb(thumb)
                    },
                    label: format!(
                        "A rather long clipboard entry number {i} that needs truncating to fit"
                    ),
                    detail: Some("Text · 2 min ago".into()),
                    tag: None,
                })
                .collect(),
            highlight,
            footer: "TURN TO BROWSE",
            empty: Some(("Nothing copied yet", "Copy something")),
            max_rows: 7,
        }
    }

    #[test]
    fn long_lists_show_a_window_around_the_highlight() {
        let Some(f) = fonts() else { return };
        let thumb = Thumb {
            width: 4,
            height: 2,
            rgba: vec![255; 32],
        };
        let t = Theme {
            accent: Rgb(0x22, 0xD3, 0xEE),
        };
        let r = panel(&list_panel(20, 15, &thumb), &t, &f, 1.0);
        let shown: Vec<usize> = r.hits.iter().map(|(i, _)| *i).collect();
        assert_eq!(shown.len(), 7);
        assert!(shown.contains(&15));
        assert_eq!(*shown.last().unwrap(), 18);
        let empty = panel(&list_panel(0, 0, &thumb), &t, &f, 1.0);
        assert!(empty.hits.is_empty());
    }

    #[test]
    fn tray_icon_is_square_and_visible() {
        let icon = tray_icon(32, Rgb(0x22, 0xD3, 0xEE), false);
        assert_eq!((icon.width, icon.height), (32, 32));
        assert_eq!(icon.rgba.len(), 32 * 32 * 4);
        assert!(icon.rgba[(16 * 32 + 16) * 4 + 3] > 200, "centre is opaque");
        assert_eq!(icon.rgba[3], 0, "corner is transparent");
    }

    #[test]
    fn hud_renders_opaque_panel_and_transparent_margin() {
        let Some(f) = fonts() else { return };
        let r = hud(
            Glyph::Mode(Mode::Scroll),
            "Scroll",
            None,
            None,
            &Theme {
                accent: Rgb(0x22, 0xD3, 0xEE),
            },
            &f,
            1.0,
        );
        let alpha = |x: u32, y: u32| r.rgba[((y * r.width + x) * 4 + 3) as usize];
        assert_eq!(alpha(0, 0), 0);
        assert!(alpha(r.width / 2, r.height / 2) > 200);
    }

    #[test]
    fn every_mode_has_an_icon_and_ring_renders() {
        let Some(f) = fonts() else { return };
        let t = Theme {
            accent: Rgb(0x22, 0xD3, 0xEE),
        };
        for m in Mode::ALL {
            let r = hud(Glyph::Mode(m), m.label(), Some("x"), Some(50), &t, &f, 1.0);
            assert!(r.rgba.iter().skip(3).step_by(4).any(|&a| a > 0));
        }
    }
}
