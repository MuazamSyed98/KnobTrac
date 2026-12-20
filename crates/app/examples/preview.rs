//! Render the overlay designs to PNG files so they can be reviewed without the knob.
//!
//!   cargo run -p knobtrac --example preview -- <out-dir> [regular.ttf semibold.ttf]
//!
//! Without font paths it uses Segoe UI on Windows.

use knobtrac::render::{
    hud, panel, picker, tray_icon, Fonts, Glyph, Panel, Rendered, Rgb, Row, RowIcon, Theme, Thumb,
};
use knobtrac_core::controller::PickerView;
use knobtrac_core::Mode;

fn save(r: &Rendered, path: &std::path::Path) {
    let mut px = tiny_skia::Pixmap::new(r.width, r.height).unwrap();
    px.data_mut().copy_from_slice(&r.rgba);
    px.save_png(path).unwrap();
    println!("wrote {}", path.display());
}

/// A made-up gradient "photo" so the image thumbnail can be seen.
fn sample_thumb() -> Thumb {
    let (w, h) = (64u32, 40u32);
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            rgba.extend_from_slice(&[(60 + x * 3) as u8, (90 + y * 3) as u8, 200, 255]);
        }
    }
    Thumb {
        width: w,
        height: h,
        rgba,
    }
}

fn app_thumb(r: u8, g: u8, b: u8) -> Thumb {
    let n = 32u32;
    let mut rgba = Vec::new();
    for y in 0..n {
        for x in 0..n {
            let d = ((x as i32 - 16).pow(2) + (y as i32 - 16).pow(2)) as f32;
            let a = if d < 196.0 { 255 } else { 0 };
            rgba.extend_from_slice(&[r, g, b, a]);
        }
    }
    Thumb {
        width: n,
        height: n,
        rgba,
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = std::path::PathBuf::from(args.first().cloned().unwrap_or_else(|| "preview".into()));
    std::fs::create_dir_all(&out).unwrap();
    let (reg, semi) = match (args.get(1), args.get(2)) {
        (Some(r), Some(s)) => (r.clone(), s.clone()),
        _ => (
            r"C:\Windows\Fonts\segoeui.ttf".into(),
            r"C:\Windows\Fonts\seguisb.ttf".into(),
        ),
    };
    let fonts = Fonts::from_bytes(
        &std::fs::read(&reg).unwrap(),
        &std::fs::read(&semi).unwrap(),
    )
    .unwrap();
    let t = Theme {
        accent: Rgb(0x22, 0xD3, 0xEE),
    };
    let s = 1.5;

    let view = PickerView {
        modes: Mode::ALL.to_vec(),
        highlight: Mode::Clipboard,
        current: Mode::Volume,
    };
    save(&picker(&view, &t, &fonts, s), &out.join("picker.png"));

    let photo = sample_thumb();
    let clip = Panel {
        title: "CLIPBOARD",
        subtitle: "HISTORY",
        rows: vec![
            Row {
                icon: RowIcon::Glyph(Glyph::Text),
                label: "cargo run -p knobtrac -- --live".into(),
                detail: Some("Text · just now".into()),
                tag: None,
            },
            Row {
                icon: RowIcon::Thumb(&photo),
                label: "Image 1920 × 1080".into(),
                detail: Some("Picture · 1 min ago".into()),
                tag: None,
            },
            Row {
                icon: RowIcon::Glyph(Glyph::Files),
                label: "report.pdf, notes.txt".into(),
                detail: Some("2 files · 4 min ago".into()),
                tag: None,
            },
            Row {
                icon: RowIcon::Glyph(Glyph::Text),
                label: "https://github.com/".into(),
                detail: Some("Text · 9 min ago".into()),
                tag: None,
            },
        ],
        highlight: 1,
        footer: "TURN TO BROWSE  ·  CLICK TO PASTE",
        empty: None,
        max_rows: 7,
    };
    save(&panel(&clip, &t, &fonts, s), &out.join("clipboard.png"));

    let (terminal, notes, music) = (
        app_thumb(34, 211, 238),
        app_thumb(168, 85, 247),
        app_thumb(100, 116, 139),
    );
    let launch = Panel {
        title: "LAUNCHER",
        subtitle: "APPS",
        rows: vec![
            Row {
                icon: RowIcon::Thumb(&notes),
                label: "Notes".into(),
                detail: None,
                tag: None,
            },
            Row {
                icon: RowIcon::Thumb(&music),
                label: "Music player".into(),
                detail: None,
                tag: None,
            },
            Row {
                icon: RowIcon::Thumb(&terminal),
                label: "Terminal".into(),
                detail: None,
                tag: None,
            },
        ],
        highlight: 0,
        footer: "TURN TO CHOOSE  ·  CLICK TO OPEN",
        empty: None,
        max_rows: 7,
    };
    save(&panel(&launch, &t, &fonts, s), &out.join("launcher.png"));
    let empty = Panel {
        rows: vec![],
        empty: Some(("No apps yet", "Tray icon › Launcher apps › Add app…")),
        ..launch
    };
    save(
        &panel(&empty, &t, &fonts, s),
        &out.join("launcher-empty.png"),
    );

    type HudSample<'a> = (&'a str, Glyph, &'a str, Option<&'a str>, Option<u8>);
    let huds: [HudSample; 3] = [
        (
            "hud-mode",
            Glyph::Mode(Mode::Clipboard),
            "Clipboard",
            None,
            None,
        ),
        (
            "hud-brightness",
            Glyph::Mode(Mode::Brightness),
            "Brightness",
            Some("65%"),
            Some(65),
        ),
        (
            "hud-paused",
            Glyph::Paused,
            "Paused",
            Some("Knob works normally"),
            None,
        ),
    ];
    for (name, g, title, detail, value) in huds {
        save(
            &hud(g, title, detail, value, &t, &fonts, s),
            &out.join(format!("{name}.png")),
        );
    }

    let ti = tray_icon(64, t.accent, false);
    let mut px = tiny_skia::Pixmap::new(ti.width, ti.height).unwrap();
    px.data_mut().copy_from_slice(&ti.rgba);
    px.save_png(out.join("tray-icon.png")).unwrap();
}
