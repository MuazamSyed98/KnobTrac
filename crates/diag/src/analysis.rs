//! Guided-test stages and the capability table. Pure logic, unit-tested on any OS.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;

use crate::events::{DeviceInfo, Event, Handle, Signal};

pub struct Stage {
    pub id: &'static str,
    pub prompt: &'static str,
}

pub const STAGES: &[Stage] = &[
    Stage { id: "slow_cw", prompt: "Turn the knob CLOCKWISE five slow, distinct steps (count the clicks of the detents)." },
    Stage { id: "slow_ccw", prompt: "Turn the knob COUNTERCLOCKWISE five slow, distinct steps." },
    Stage { id: "fast", prompt: "Give the knob one FAST spin clockwise (about half a turn). Volume will jump — that's expected." },
    Stage { id: "click1", prompt: "CLICK the knob ONCE. (It will probably mute. That's fine; we'll restore it at the end.)" },
    Stage { id: "click2", prompt: "Double-click: CLICK TWICE quickly." },
    Stage { id: "hold", prompt: "PRESS AND HOLD the knob for about two seconds, then release." },
    Stage { id: "pressed_cw", prompt: "Keep the knob PRESSED and turn CLOCKWISE three steps, then release." },
    Stage { id: "pressed_ccw", prompt: "Keep the knob PRESSED and turn COUNTERCLOCKWISE three steps, then release." },
    Stage { id: "keyboard", prompt: "If your KEYBOARD has volume keys, press Volume Up once and Volume Down once. If not, type s to skip." },
];

pub const KNOB_STAGES: &[&str] = &[
    "slow_cw",
    "slow_ccw",
    "fast",
    "click1",
    "click2",
    "hold",
    "pressed_cw",
    "pressed_ccw",
];

#[derive(Debug, Clone)]
pub enum StageResult {
    Skipped,
    Done(Vec<Event>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Observed,
    NotObserved,
    Untested,
    Unsupported,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::Observed => "Observed",
            Status::NotObserved => "Not observed",
            Status::Untested => "Untested",
            Status::Unsupported => "Unsupported (this method)",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Capability {
    pub name: &'static str,
    pub status: Status,
    pub detail: String,
}

pub struct Recording {
    pub results: Vec<(&'static str, StageResult)>,
    /// Handles chosen with --device. Empty = consider every recorded device.
    pub targets: BTreeSet<Handle>,
}

impl Recording {
    fn stage(&self, id: &str) -> Option<&[Event]> {
        self.results
            .iter()
            .find(|(s, _)| *s == id)
            .and_then(|(_, r)| match r {
                StageResult::Done(ev) => Some(ev.as_slice()),
                StageResult::Skipped => None,
            })
    }

    fn knob_events(&self, id: &str) -> Option<Vec<&Event>> {
        self.stage(id).map(|evs| {
            evs.iter()
                .filter(|e| self.targets.is_empty() || self.targets.contains(&e.device))
                .collect()
        })
    }
}

/// Per-stage digest.
#[derive(Debug, Default)]
struct Digest {
    presses: BTreeMap<String, usize>,
    releases: usize,
    neutrals: usize,
    relative: BTreeMap<String, Vec<i32>>,
    paths: BTreeSet<&'static str>,
    devices: BTreeSet<Handle>,
}

impl Digest {
    fn of(events: &[&Event]) -> Digest {
        let mut d = Digest::default();
        for e in events {
            let sigs = e.signals();
            if sigs.is_empty() {
                continue;
            }
            for s in sigs {
                match s {
                    Signal::Press(c) => {
                        *d.presses.entry(c).or_default() += 1;
                        d.paths.insert(e.path());
                        d.devices.insert(e.device);
                    }
                    Signal::Relative(c, v) => {
                        d.relative.entry(c).or_default().push(v);
                        d.paths.insert(e.path());
                        d.devices.insert(e.device);
                    }
                    Signal::Release(_) => d.releases += 1,
                    Signal::Neutral => d.neutrals += 1,
                }
            }
        }
        d
    }

    fn total_presses(&self) -> usize {
        self.presses.values().sum()
    }

    fn total_relative(&self) -> i32 {
        self.relative.values().flatten().sum()
    }

    fn active(&self) -> bool {
        self.total_presses() > 0 || !self.relative.is_empty()
    }

    fn codes(&self) -> BTreeSet<String> {
        self.presses
            .keys()
            .chain(self.relative.keys())
            .cloned()
            .collect()
    }

    fn summary(&self) -> String {
        let mut parts: Vec<String> = self
            .presses
            .iter()
            .map(|(c, n)| format!("{c} ×{n}"))
            .collect();
        for (c, v) in &self.relative {
            parts.push(format!(
                "{c} Σ{} in {} reports",
                v.iter().sum::<i32>(),
                v.len()
            ));
        }
        format!(
            "{} via {}",
            parts.join(", "),
            self.paths.iter().cloned().collect::<Vec<_>>().join("+")
        )
    }
}

fn turn_capability(name: &'static str, rec: &Recording, id: &str, expected: usize) -> Capability {
    match rec.knob_events(id) {
        None => Capability {
            name,
            status: Status::Untested,
            detail: "stage skipped".into(),
        },
        Some(ev) => {
            let d = Digest::of(&ev);
            if !d.active() {
                Capability {
                    name,
                    status: Status::NotObserved,
                    detail: "no events recorded. The knob may report on a collection not registered; rerun with --device VID:PID".into(),
                }
            } else {
                let reports = if d.total_presses() > 0 {
                    d.total_presses()
                } else {
                    d.total_relative().unsigned_abs() as usize
                };
                Capability {
                    name,
                    status: Status::Observed,
                    detail: format!(
                        "{reports} for {expected} steps (≈{:.1} per step): {}",
                        reports as f64 / expected as f64,
                        d.summary()
                    ),
                }
            }
        }
    }
}

/// Time from the first press to the next release/neutral report from the same device.
fn hold_duration(events: &[&Event]) -> Option<f64> {
    let (i, first) = events
        .iter()
        .enumerate()
        .find(|(_, e)| e.signals().iter().any(|s| matches!(s, Signal::Press(_))))?;
    events[i + 1..]
        .iter()
        .find(|e| {
            e.device == first.device
                && e.signals()
                    .iter()
                    .any(|s| matches!(s, Signal::Release(_) | Signal::Neutral))
        })
        .map(|e| (e.t_ms - first.t_ms) / 1000.0)
}

pub fn analyze(rec: &Recording, devices: &HashMap<Handle, DeviceInfo>) -> Vec<Capability> {
    let mut caps = vec![
        turn_capability("Clockwise step", rec, "slow_cw", 5),
        turn_capability("Counterclockwise step", rec, "slow_ccw", 5),
    ];

    // Fast turn
    caps.push(match rec.knob_events("fast") {
        None => Capability {
            name: "Fast turn",
            status: Status::Untested,
            detail: "stage skipped".into(),
        },
        Some(ev) => {
            let d = Digest::of(&ev);
            if !d.active() {
                Capability {
                    name: "Fast turn",
                    status: Status::NotObserved,
                    detail: "no events".into(),
                }
            } else {
                let big = d.relative.values().flatten().any(|v| v.abs() > 1);
                Capability {
                    name: "Fast turn",
                    status: Status::Observed,
                    detail: format!(
                        "{} ({})",
                        d.summary(),
                        if big {
                            "reports carry deltas larger than 1"
                        } else {
                            "one report per step"
                        }
                    ),
                }
            }
        }
    });

    // Click
    let click_codes = rec.knob_events("click1").map(|ev| Digest::of(&ev));
    caps.push(match &click_codes {
        None => Capability {
            name: "Click",
            status: Status::Untested,
            detail: "stage skipped".into(),
        },
        Some(d) if d.total_presses() == 0 => Capability {
            name: "Click",
            status: Status::NotObserved,
            detail: "no press recorded".into(),
        },
        Some(d) => Capability {
            name: "Click",
            status: Status::Observed,
            detail: d.summary(),
        },
    });

    // Release signal
    let mut rel_events = Vec::new();
    for id in ["click1", "hold"] {
        if let Some(ev) = rec.knob_events(id) {
            rel_events.extend(ev);
        }
    }
    caps.push(if rel_events.is_empty() {
        Capability {
            name: "Separate release signal",
            status: Status::Untested,
            detail: "click/hold stages skipped".into(),
        }
    } else {
        let d = Digest::of(&rel_events);
        if d.releases + d.neutrals > 0 {
            Capability {
                name: "Separate release signal",
                status: Status::Observed,
                detail: format!(
                    "{} key-up and {} neutral HID reports after presses",
                    d.releases, d.neutrals
                ),
            }
        } else if d.total_presses() > 0 {
            Capability {
                name: "Separate release signal",
                status: Status::NotObserved,
                detail: "presses arrive with no release; count each press as one click".into(),
            }
        } else {
            Capability {
                name: "Separate release signal",
                status: Status::Untested,
                detail: "no presses recorded".into(),
            }
        }
    });

    // Double click
    caps.push(match (rec.knob_events("click2"), &click_codes) {
        (None, _) => Capability {
            name: "Distinct double-click code",
            status: Status::Untested,
            detail: "stage skipped".into(),
        },
        (Some(ev), single) => {
            let d = Digest::of(&ev);
            let known = single.as_ref().map(|s| s.codes()).unwrap_or_default();
            let new: Vec<String> = d.codes().difference(&known).cloned().collect();
            if !new.is_empty() {
                Capability {
                    name: "Distinct double-click code",
                    status: Status::Observed,
                    detail: format!("new codes {new:?}: {}", d.summary()),
                }
            } else if d.active() {
                Capability {
                    name: "Distinct double-click code",
                    status: Status::NotObserved,
                    detail: format!(
                        "arrives as {} ordinary clicks: {}",
                        d.total_presses(),
                        d.summary()
                    ),
                }
            } else {
                Capability {
                    name: "Distinct double-click code",
                    status: Status::NotObserved,
                    detail: "no events".into(),
                }
            }
        }
    });

    // Long press
    caps.push(match rec.knob_events("hold") {
        None => Capability { name: "Distinguishable long press", status: Status::Untested, detail: "stage skipped".into() },
        Some(ev) => {
            let d = Digest::of(&ev);
            let known = click_codes.as_ref().map(|s| s.codes()).unwrap_or_default();
            let new: Vec<String> = d.codes().difference(&known).cloned().collect();
            match hold_duration(&ev) {
                _ if !known.is_empty() && !new.is_empty() => Capability {
                    name: "Distinguishable long press",
                    status: Status::Observed,
                    detail: format!("device sends a different code when held: {new:?}"),
                },
                Some(secs) if secs >= 1.2 => Capability {
                    name: "Distinguishable long press",
                    status: Status::Observed,
                    detail: format!("release arrived {secs:.2}s after press, so a hold can be timed in software"),
                },
                Some(secs) => Capability {
                    name: "Distinguishable long press",
                    status: Status::NotObserved,
                    detail: format!("release arrived {secs:.2}s after press while you held it: the device reports a click instantly"),
                },
                None if d.total_presses() > 0 => Capability {
                    name: "Distinguishable long press",
                    status: Status::NotObserved,
                    detail: format!("no release seen; {}", d.summary()),
                },
                None => Capability {
                    name: "Distinguishable long press",
                    status: Status::NotObserved,
                    detail: "the knob sent nothing during the hold, so a long press cannot be seen (the click seems to be sent on release, and only when the knob was not turned)".into(),
                },
            }
        }
    });

    // Turn while pressed
    let mut normal_codes = BTreeSet::new();
    for id in ["slow_cw", "slow_ccw", "click1"] {
        if let Some(ev) = rec.knob_events(id) {
            normal_codes.extend(Digest::of(&ev).codes());
        }
    }
    let mut pressed = Vec::new();
    let mut pressed_tested = false;
    for id in ["pressed_cw", "pressed_ccw"] {
        if let Some(ev) = rec.knob_events(id) {
            pressed_tested = true;
            pressed.extend(ev);
        }
    }
    caps.push(if !pressed_tested {
        Capability {
            name: "Distinct turn-while-pressed",
            status: Status::Untested,
            detail: "stages skipped".into(),
        }
    } else {
        let d = Digest::of(&pressed);
        let new: Vec<String> = d.codes().difference(&normal_codes).cloned().collect();
        if !new.is_empty() {
            Capability {
                name: "Distinct turn-while-pressed",
                status: Status::Observed,
                detail: format!("new codes {new:?}: {}", d.summary()),
            }
        } else if d.active() {
            Capability {
                name: "Distinct turn-while-pressed",
                status: Status::NotObserved,
                detail: format!("same codes as normal turns/clicks: {}", d.summary()),
            }
        } else {
            Capability {
                name: "Distinct turn-while-pressed",
                status: Status::NotObserved,
                detail: "no events".into(),
            }
        }
    });

    // Multiple paths / attribution.
    // Windows turns Consumer Control usages into matching virtual keys (VK_VOLUME_UP etc.)
    // and delivers them with no source device (handle 0). Those are Windows' own copies of the
    // same press, not a second report from the knob, so they are counted separately.
    let mut multi = Vec::new();
    let mut all_knob: Vec<&Event> = Vec::new();
    let mut echoes = 0usize;
    for id in KNOB_STAGES {
        // Use every device here, not only targets, so duplicates on other handles show up.
        if let Some(ev) = rec.stage(id) {
            let sourced: Vec<&Event> = ev.iter().filter(|e| e.device != 0).collect();
            echoes += ev
                .iter()
                .filter(|e| e.device == 0 && !e.signals().is_empty())
                .count();
            let d = Digest::of(&sourced);
            if d.paths.len() > 1 || d.devices.len() > 1 {
                multi.push(format!(
                    "{id}: {} on {} device(s)",
                    d.paths.iter().cloned().collect::<Vec<_>>().join("+"),
                    d.devices.len()
                ));
            }
            all_knob.extend(sourced.into_iter().filter(|e| !e.signals().is_empty()));
        }
    }
    let echo_note = if echoes > 0 {
        format!(
            "; Windows also synthesized {echoes} matching virtual-key events with no source device (expected translation of media keys, ignored by knobTrac)"
        )
    } else {
        String::new()
    };
    caps.push(if all_knob.is_empty() {
        Capability {
            name: "One action on several event paths",
            status: Status::Untested,
            detail: format!("no knob events with a source device{echo_note}"),
        }
    } else if multi.is_empty() {
        Capability {
            name: "One action on several event paths",
            status: Status::NotObserved,
            detail: format!("each action arrived as one report from one device{echo_note}"),
        }
    } else {
        Capability {
            name: "One action on several event paths",
            status: Status::Observed,
            detail: format!("{}{echo_note}", multi.join("; ")),
        }
    });

    caps.push(if all_knob.is_empty() {
        Capability {
            name: "Events attributable to this knob",
            status: Status::NotObserved,
            detail: "no events carried a source device, so none can be tied to the knob".into(),
        }
    } else {
        let handles: BTreeSet<Handle> = all_knob.iter().map(|e| e.device).collect();
        let physical: BTreeSet<String> =
            handles.iter().map(|h| devices.get(h).map(|d| d.physical_key()).unwrap_or_else(|| format!("handle 0x{h:X}"))).collect();
        if physical.len() == 1 {
            let label = handles.iter().next().and_then(|h| devices.get(h)).map(|d| d.label()).unwrap_or_default();
            Capability {
                name: "Events attributable to this knob",
                status: Status::Observed,
                detail: format!("every knob report carries one device: {label} (Windows' synthesized copies have none and are not used)"),
            }
        } else {
            Capability {
                name: "Events attributable to this knob",
                status: Status::NotObserved,
                detail: format!("events came from {} physical devices: {:?}. Rerun with --device VID:PID", physical.len(), physical),
            }
        }
    });

    // Keyboard comparison
    caps.push(match rec.stage("keyboard") {
        None => Capability {
            name: "Same codes as keyboard volume keys",
            status: Status::Untested,
            detail: "skipped (no keyboard volume keys?)".into(),
        },
        Some(ev) => {
            let kb: Vec<&Event> = ev.iter().collect();
            let kbd = Digest::of(&kb);
            let mut knob_codes = BTreeSet::new();
            for e in &all_knob {
                knob_codes.extend(Digest::of(&[*e]).codes());
            }
            let shared: Vec<String> = kbd.codes().intersection(&knob_codes).cloned().collect();
            let same_device = !kbd
                .devices
                .is_disjoint(&all_knob.iter().map(|e| e.device).collect());
            if !kbd.active() {
                Capability {
                    name: "Same codes as keyboard volume keys",
                    status: Status::Untested,
                    detail: "no keyboard events recorded".into(),
                }
            } else if shared.is_empty() {
                Capability {
                    name: "Same codes as keyboard volume keys",
                    status: Status::NotObserved,
                    detail: format!("keyboard sent {}", kbd.summary()),
                }
            } else {
                Capability {
                    name: "Same codes as keyboard volume keys",
                    status: Status::Observed,
                    detail: format!(
                        "shared codes {shared:?}; {}",
                        if same_device {
                            "and the SAME device handle — they cannot be told apart"
                        } else {
                            "different device handles, so Raw Input can tell them apart"
                        }
                    ),
                }
            }
        }
    });

    caps.push(Capability {
        name: "Block the knob's own action, knob only",
        status: Status::Unsupported,
        detail: "Raw Input only observes; volume/mute still reached Windows during this test. Isolation needs onboard remapping (e.g. F13–F15) or an opt-in global media-key mode that also affects the keyboard.".into(),
    });
    caps.push(Capability {
        name: "Onboard remapping",
        status: Status::Untested,
        detail: "not probed by this tool (read-only). Check for a vendor config tool; see README."
            .into(),
    });
    caps
}

pub fn table(caps: &[Capability]) -> String {
    let mut s = String::from("| Capability | Status | Evidence |\n|---|---|---|\n");
    for c in caps {
        let _ = writeln!(
            s,
            "| {} | {} | {} |",
            c.name,
            c.status.label(),
            c.detail.replace('|', "\\|")
        );
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::EventKind;

    fn hid(t: f64, dev: Handle, usages: &[(u16, u16)]) -> Event {
        Event {
            t_ms: t,
            device: dev,
            kind: EventKind::Hid {
                usages: usages.to_vec(),
                values: vec![],
                raw: vec![],
            },
        }
    }
    fn tap(t: f64, u: u16) -> Vec<Event> {
        vec![hid(t, 5, &[(0x0C, u)]), hid(t + 30.0, 5, &[])]
    }
    fn taps(u: u16, n: usize) -> Vec<Event> {
        (0..n).flat_map(|i| tap(i as f64 * 400.0, u)).collect()
    }
    fn find<'a>(caps: &'a [Capability], name: &str) -> &'a Capability {
        caps.iter().find(|c| c.name == name).unwrap()
    }

    fn typical() -> Recording {
        Recording {
            results: vec![
                ("slow_cw", StageResult::Done(taps(0xE9, 5))),
                ("slow_ccw", StageResult::Done(taps(0xEA, 5))),
                ("fast", StageResult::Done(taps(0xE9, 12))),
                ("click1", StageResult::Done(taps(0xE2, 1))),
                ("click2", StageResult::Done(taps(0xE2, 2))),
                (
                    "hold",
                    StageResult::Done(vec![hid(0.0, 5, &[(0x0C, 0xE2)]), hid(25.0, 5, &[])]),
                ),
                ("pressed_cw", StageResult::Done(taps(0xE9, 3))),
                ("pressed_ccw", StageResult::Skipped),
                (
                    "keyboard",
                    StageResult::Done(vec![hid(0.0, 9, &[(0x0C, 0xE9)]), hid(20.0, 9, &[])]),
                ),
            ],
            targets: BTreeSet::new(),
        }
    }

    #[test]
    fn typical_media_key_knob() {
        let caps = analyze(&typical(), &HashMap::new());
        assert_eq!(find(&caps, "Clockwise step").status, Status::Observed);
        assert!(find(&caps, "Clockwise step")
            .detail
            .contains("≈1.0 per step"));
        assert_eq!(
            find(&caps, "Separate release signal").status,
            Status::Observed
        );
        assert_eq!(
            find(&caps, "Distinct double-click code").status,
            Status::NotObserved
        );
        assert_eq!(
            find(&caps, "Distinguishable long press").status,
            Status::NotObserved
        );
        assert_eq!(
            find(&caps, "Distinct turn-while-pressed").status,
            Status::NotObserved
        );
        assert_eq!(
            find(&caps, "One action on several event paths").status,
            Status::NotObserved
        );
        assert_eq!(
            find(&caps, "Events attributable to this knob").status,
            Status::Observed
        );
        let kb = find(&caps, "Same codes as keyboard volume keys");
        assert_eq!(kb.status, Status::Observed);
        assert!(kb.detail.contains("different device handles"));
        assert_eq!(
            find(&caps, "Block the knob's own action, knob only").status,
            Status::Unsupported
        );
    }

    #[test]
    fn skipped_and_silent_stages() {
        let mut rec = typical();
        rec.results[0].1 = StageResult::Skipped;
        rec.results[1].1 = StageResult::Done(vec![]);
        let caps = analyze(&rec, &HashMap::new());
        assert_eq!(find(&caps, "Clockwise step").status, Status::Untested);
        assert_eq!(
            find(&caps, "Counterclockwise step").status,
            Status::NotObserved
        );
    }

    #[test]
    fn detects_duplicate_paths_and_long_press() {
        let mut rec = typical();
        let mut cw = taps(0xE9, 5);
        cw.push(Event {
            t_ms: 1.0,
            device: 5,
            kind: EventKind::Key {
                vk: 0xAF,
                make: 0,
                down: true,
            },
        });
        rec.results[0].1 = StageResult::Done(cw);
        rec.results[5].1 =
            StageResult::Done(vec![hid(0.0, 5, &[(0x0C, 0xE2)]), hid(2000.0, 5, &[])]);
        let caps = analyze(&rec, &HashMap::new());
        assert_eq!(
            find(&caps, "One action on several event paths").status,
            Status::Observed
        );
        assert_eq!(
            find(&caps, "Distinguishable long press").status,
            Status::Observed
        );
    }

    #[test]
    fn windows_echoes_are_not_a_second_path() {
        let mut rec = typical();
        let mut cw = taps(0xE9, 5);
        cw.push(Event {
            t_ms: 1.0,
            device: 0,
            kind: EventKind::Key {
                vk: 0xAF,
                make: 0,
                down: true,
            },
        });
        rec.results[0].1 = StageResult::Done(cw);
        let caps = analyze(&rec, &HashMap::new());
        let multi = find(&caps, "One action on several event paths");
        assert_eq!(multi.status, Status::NotObserved);
        assert!(multi.detail.contains("synthesized 1"));
        assert_eq!(
            find(&caps, "Events attributable to this knob").status,
            Status::Observed
        );
    }

    #[test]
    fn table_renders() {
        let t = table(&analyze(&typical(), &HashMap::new()));
        assert!(t.starts_with("| Capability |"));
        assert!(t.contains("| Clockwise step | Observed |"));
    }
}
