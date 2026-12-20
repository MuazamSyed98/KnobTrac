//! Command-line front end for the diagnostic (Windows only).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::{self, BufRead, Write};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::time::Duration;

use crate::analysis::{analyze, table, Recording, StageResult, STAGES};
use crate::events::{DeviceInfo, DeviceKind, Event, Handle};
use crate::win::{device_info, list_devices, start_monitor, MonitorConfig};

const USAGE: &str = "knobtrac-diag — read-only Raw Input diagnostic for the knobTrac dial

USAGE:
  knobtrac-diag list [--all]                 List input devices (mice hidden unless --all)
  knobtrac-diag identify                     Find the knob by unplugging and reconnecting it
  knobtrac-diag monitor [--device VID:PID] [--usage PAGE:USAGE]...
                                             Live log of volume/media/F13–F24 keys and HID reports
  knobtrac-diag guided  [--device VID:PID] [--usage PAGE:USAGE]... [--out FILE]
                                             Step-by-step test; writes a capability report

Nothing here changes settings or blocks input. Volume and mute will still change while testing.
Ordinary typing is never recorded.";

struct Opts {
    all: bool,
    device: Option<(u16, u16)>,
    usages: Vec<(u16, u16)>,
    out: String,
}

fn parse_pair(s: &str) -> Option<(u16, u16)> {
    let (a, b) = s.split_once(':')?;
    let p = |x: &str| {
        u16::from_str_radix(
            x.trim().trim_start_matches("0x").trim_start_matches("0X"),
            16,
        )
        .ok()
    };
    Some((p(a)?, p(b)?))
}

fn parse_opts(args: &[String]) -> Result<Opts, String> {
    let mut o = Opts {
        all: false,
        device: None,
        usages: Vec::new(),
        out: "knobtrac-diag-report.md".into(),
    };
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--all" => o.all = true,
            "--device" => {
                i += 1;
                o.device = Some(
                    args.get(i)
                        .and_then(|s| parse_pair(s))
                        .ok_or("--device expects VID:PID in hex, e.g. 1A2B:00C3")?,
                );
            }
            "--usage" => {
                i += 1;
                o.usages.push(
                    args.get(i)
                        .and_then(|s| parse_pair(s))
                        .ok_or("--usage expects PAGE:USAGE in hex, e.g. FF00:01")?,
                );
            }
            "--out" => {
                i += 1;
                o.out = args.get(i).cloned().ok_or("--out expects a file name")?;
            }
            other => return Err(format!("unknown option {other}")),
        }
        i += 1;
    }
    Ok(o)
}

pub fn run() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first() else {
        println!("{USAGE}");
        return 0;
    };
    let opts = match parse_opts(&args[1..]) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("error: {e}\n\n{USAGE}");
            return 2;
        }
    };
    match cmd.as_str() {
        "list" => cmd_list(&opts),
        "identify" => cmd_identify(),
        "monitor" => cmd_monitor(&opts),
        "guided" => cmd_guided(&opts),
        "-h" | "--help" | "help" => {
            println!("{USAGE}");
            0
        }
        other => {
            eprintln!("unknown command {other}\n\n{USAGE}");
            2
        }
    }
}

fn print_grouped(devices: &[DeviceInfo]) {
    let mut last = String::new();
    for d in devices {
        let key = d.physical_key();
        if key != last {
            println!("\n● {}", d.label());
            last = key;
        }
        println!(
            "    {:?} — {}{}{}",
            d.kind,
            d.collection_label(),
            d.interface
                .as_ref()
                .map(|i| format!("  {i}"))
                .unwrap_or_default(),
            d.collection
                .as_ref()
                .map(|c| format!("  {c}"))
                .unwrap_or_default()
        );
        println!("      handle 0x{:X}  {}", d.handle, d.path);
    }
}

fn cmd_list(o: &Opts) -> i32 {
    let devs: Vec<DeviceInfo> = list_devices()
        .into_iter()
        .filter(|d| o.all || d.kind != DeviceKind::Mouse)
        .collect();
    println!(
        "{} Raw Input device collections{}:",
        devs.len(),
        if o.all {
            ""
        } else {
            " (mice hidden; --all to show)"
        }
    );
    print_grouped(&devs);
    println!("\nOne physical device can appear several times: one line per USB interface (MI_xx) and HID collection (Colxx).");
    0
}

fn wait_enter(prompt: &str) {
    print!("{prompt}");
    io::stdout().flush().ok();
    let mut s = String::new();
    io::stdin().lock().read_line(&mut s).ok();
}

fn cmd_identify() -> i32 {
    println!("Identify the knob by unplugging it.\n");
    wait_enter("1. Make sure the knob is PLUGGED IN, then press Enter… ");
    let before = list_devices();
    wait_enter("2. UNPLUG the knob, wait two seconds, then press Enter… ");
    let unplugged = list_devices();
    wait_enter("3. PLUG the knob back in, wait two seconds, then press Enter… ");
    std::thread::sleep(Duration::from_millis(500));
    let after = list_devices();

    let paths = |v: &[DeviceInfo]| v.iter().map(|d| d.path.clone()).collect::<HashSet<_>>();
    let (pb, pu) = (paths(&before), paths(&unplugged));
    let removed: Vec<DeviceInfo> = before
        .iter()
        .filter(|d| !pu.contains(&d.path))
        .cloned()
        .collect();
    let returned: Vec<DeviceInfo> = after
        .iter()
        .filter(|d| !pu.contains(&d.path))
        .cloned()
        .collect();
    let new_path: Vec<&DeviceInfo> = returned.iter().filter(|d| !pb.contains(&d.path)).collect();

    if removed.is_empty() {
        println!("\nNo device disappeared. Is the knob plugged into this PC, and not through a dock that stays connected?");
        return 1;
    }
    println!("\nThese collections disappeared when unplugged (this is the knob):");
    print_grouped(&removed);
    println!(
        "\nAfter reconnecting, {} of them came back.",
        returned.len()
    );
    if !new_path.is_empty() {
        println!(
            "{} came back with a different path (different USB port?).",
            new_path.len()
        );
    }
    let ids: BTreeSet<String> = removed.iter().map(|d| d.physical_key()).collect();
    if let Some(id) = ids.iter().find(|k| k.len() == 9) {
        println!("\nNext step:\n  cargo run -p knobtrac-diag -- guided --device {id}");
    }
    0
}

fn monitor_config(o: &Opts) -> (MonitorConfig, BTreeSet<Handle>, Vec<DeviceInfo>) {
    let mut cfg = MonitorConfig {
        extra_usages: o.usages.clone(),
        wheel_from: HashSet::new(),
        all_keys_from: HashSet::new(),
    };
    let mut targets = BTreeSet::new();
    let mut target_devs = Vec::new();
    if let Some((vid, pid)) = o.device {
        for d in list_devices() {
            if d.vendor_id == Some(vid) && d.product_id == Some(pid) {
                targets.insert(d.handle);
                match d.kind {
                    DeviceKind::Mouse => {
                        cfg.wheel_from.insert(d.handle);
                    }
                    DeviceKind::Hid => {
                        if let (Some(p), Some(u)) = (d.usage_page, d.usage) {
                            if !cfg.extra_usages.contains(&(p, u)) {
                                cfg.extra_usages.push((p, u));
                            }
                        }
                    }
                    DeviceKind::Keyboard => {
                        cfg.all_keys_from.insert(d.handle);
                    }
                }
                target_devs.push(d);
            }
        }
        if targets.is_empty() {
            eprintln!("warning: no device with VID:PID {vid:04X}:{pid:04X} is plugged in; recording everything relevant instead.");
        } else {
            println!(
                "Watching {} collection(s) of {vid:04X}:{pid:04X}:",
                targets.len()
            );
            for d in &target_devs {
                println!("  - {:?} {}", d.kind, d.collection_label());
            }
        }
    }
    (cfg, targets, target_devs)
}

struct Names(HashMap<Handle, DeviceInfo>);

impl Names {
    fn get(&mut self, h: Handle) -> String {
        if h == 0 {
            return "(no source device)".into();
        }
        if let std::collections::hash_map::Entry::Vacant(slot) = self.0.entry(h) {
            if let Some(d) = device_info(h) {
                slot.insert(d);
            }
        }
        self.0
            .get(&h)
            .map(|d| d.label())
            .unwrap_or_else(|| format!("handle 0x{h:X}"))
    }
}

fn line(e: &Event, names: &mut Names, targets: &BTreeSet<Handle>) -> String {
    let mark = if targets.contains(&e.device) {
        "*"
    } else {
        " "
    };
    format!(
        "  +{:>9.1} ms  {:<8} {mark} {:<34} {}",
        e.t_ms,
        e.path(),
        names.get(e.device),
        e.describe()
    )
}

fn cmd_monitor(o: &Opts) -> i32 {
    let (cfg, targets, _) = monitor_config(o);
    let rx = match start_monitor(cfg) {
        Ok(rx) => rx,
        Err(e) => {
            eprintln!("could not start Raw Input monitor: {e}");
            return 1;
        }
    };
    println!(
        "Monitoring (read-only). Turn and click the knob. Ctrl+C to stop. * = chosen device.\n"
    );
    let mut names = Names(HashMap::new());
    for e in rx {
        println!("{}", line(&e, &mut names, &targets));
    }
    0
}

/// Read stdin on a helper thread so the main thread can print events while waiting.
fn stdin_lines() -> Receiver<String> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let stdin = io::stdin();
        for l in stdin.lock().lines() {
            match l {
                Ok(l) => {
                    if tx.send(l).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
    rx
}

fn cmd_guided(o: &Opts) -> i32 {
    println!("knobTrac guided hardware test — READ-ONLY. Volume and mute will change normally while you test.\n");
    let (cfg, targets, target_devs) = monitor_config(o);
    let rx = match start_monitor(cfg) {
        Ok(rx) => rx,
        Err(e) => {
            eprintln!("could not start Raw Input monitor: {e}");
            return 1;
        }
    };
    if o.device.is_none() {
        println!("Tip: run `identify` first and pass --device VID:PID so other devices are clearly separated.\n");
    }
    let lines = stdin_lines();
    let mut names = Names(target_devs.iter().map(|d| (d.handle, d.clone())).collect());
    let mut results = Vec::new();

    for (i, stage) in STAGES.iter().enumerate() {
        // Discard anything that happened between stages.
        while rx.try_recv().is_ok() {}
        println!("\nStep {}/{}: {}", i + 1, STAGES.len(), stage.prompt);
        println!("  Press Enter when done (or type s then Enter to skip).");
        let mut events = Vec::new();
        let answer = loop {
            match lines.recv_timeout(Duration::from_millis(30)) {
                Ok(l) => break l,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break "s".into(),
            }
            while let Ok(e) = rx.try_recv() {
                println!("{}", line(&e, &mut names, &targets));
                events.push(e);
            }
        };
        // Catch trailing release reports.
        std::thread::sleep(Duration::from_millis(250));
        while let Ok(e) = rx.try_recv() {
            println!("{}", line(&e, &mut names, &targets));
            events.push(e);
        }
        let skipped = answer.trim().eq_ignore_ascii_case("s");
        println!(
            "  → {}",
            if skipped {
                "skipped".to_string()
            } else {
                format!("{} events recorded", events.len())
            }
        );
        results.push((
            stage.id,
            if skipped {
                StageResult::Skipped
            } else {
                StageResult::Done(events)
            },
        ));
    }

    let rec = Recording {
        results,
        targets: targets.clone(),
    };
    // Make sure every handle that produced events has a name.
    for (_, r) in &rec.results {
        if let StageResult::Done(evs) = r {
            for e in evs {
                names.get(e.device);
            }
        }
    }
    let caps = analyze(&rec, &names.0);
    let t = table(&caps);
    println!("\n=== Capability table (recorded from real hardware) ===\n\n{t}");

    let report = render_report(o, &rec, &names, &t);
    match std::fs::write(&o.out, report) {
        Ok(()) => println!("Report written to {}. Send me that file.", o.out),
        Err(e) => eprintln!("could not write {}: {e}", o.out),
    }
    println!("\nIf the click steps left your PC muted, click the knob (or press Mute) once to restore sound.");
    0
}

fn render_report(o: &Opts, rec: &Recording, names: &Names, table: &str) -> String {
    let mut s = String::new();
    s.push_str("# knobTrac hardware diagnostic report\n\n");
    s.push_str(&format!(
        "- Tool: knobtrac-diag {}\n",
        env!("CARGO_PKG_VERSION")
    ));
    s.push_str(&format!(
        "- Source: real hardware via Windows Raw Input (read-only)\n- Device filter: {}\n\n",
        o.device
            .map(|(v, p)| format!("{v:04X}:{p:04X}"))
            .unwrap_or_else(|| "none".into())
    ));
    s.push_str("## Capability table\n\n");
    s.push_str(table);
    s.push_str("\n## Devices that produced events\n\n");
    let mut seen: Vec<&DeviceInfo> = names.0.values().collect();
    seen.sort_by_key(|d| d.handle);
    for d in seen {
        s.push_str(&format!("- {}\n", d.describe().replace('\n', "\n  ")));
    }
    s.push_str("\n## Event log by step\n\n");
    let mut n = Names(names.0.clone());
    for (id, r) in &rec.results {
        s.push_str(&format!("### {id}\n\n"));
        match r {
            StageResult::Skipped => s.push_str("_skipped_\n\n"),
            StageResult::Done(evs) if evs.is_empty() => s.push_str("_no events_\n\n"),
            StageResult::Done(evs) => {
                s.push_str("```\n");
                for e in evs.iter().take(120) {
                    s.push_str(&line(e, &mut n, &rec.targets));
                    s.push('\n');
                }
                if evs.len() > 120 {
                    s.push_str(&format!("  … {} more\n", evs.len() - 120));
                }
                s.push_str("```\n\n");
            }
        }
    }
    s
}
