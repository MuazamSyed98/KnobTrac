//! knobtrac-sim — a pretend knob.
//!
//! Generates the reports the real dial is *expected* to send (usage press + neutral report)
//! and pushes them through the real Normalizer and Engine. Nothing is sent to the OS: every
//! action is printed as a dry-run line. Results here are SIMULATED and prove only the logic.
//!
//! Interactive:   cargo run -p knobtrac-sim
//! Scripted:      cargo run -p knobtrac-sim -- --script "c r r c l c"

use std::io::{self, BufRead, Write};

use knobtrac_core::engine::{Context, Engine, Foreground, Input, ListEvent, Output, PickerEvent};
use knobtrac_core::input::{
    usage, vk, BindingSet, ControlCode, InputPath, Normalizer, RawEvent, RawSignal, ReleaseTracking,
};
use knobtrac_core::settings::Settings;

const SIM_SOURCE: u64 = 1;

struct Sim {
    normalizer: Normalizer,
    engine: Engine,
    foreground: Foreground,
    profile: Profile,
}

#[derive(Clone, Copy, PartialEq)]
enum Profile {
    /// Factory behaviour: HID consumer Volume Up / Down / Mute.
    Media,
    /// Reprogrammed: F13 / F14 / F15 on the keyboard path.
    FKeys,
}

impl Sim {
    fn new(profile: Profile) -> Self {
        let settings = Settings::default();
        let mut bindings = match profile {
            Profile::Media => BindingSet::media_keys(),
            Profile::FKeys => BindingSet::function_keys(),
        };
        // The simulator's reports are tagged with the real path so the same bindings apply.
        bindings.path = path_for(profile);
        Sim {
            normalizer: Normalizer::new(bindings, ReleaseTracking::Auto),
            engine: Engine::new(settings.engine_config()).expect("default settings are valid"),
            foreground: Foreground::Browser,
            profile,
        }
    }

    fn ctx(&self) -> Context {
        Context {
            foreground: self.foreground,
        }
    }

    fn send(&mut self, ev: RawEvent) {
        let ctx = self.ctx();
        if let Some(input) = self.normalizer.feed(&ev) {
            for out in self.engine.handle(input, ctx) {
                print_output(out);
            }
        }
    }

    /// One physical action: press report followed by its release / neutral report.
    fn tap(&mut self, gesture: char) {
        let code = match (self.profile, gesture) {
            (Profile::Media, 'r') => ControlCode::Consumer {
                usage: usage::VOLUME_INCREMENT,
            },
            (Profile::Media, 'l') => ControlCode::Consumer {
                usage: usage::VOLUME_DECREMENT,
            },
            (Profile::Media, 'R') => ControlCode::Consumer {
                usage: usage::NEXT_TRACK,
            },
            (Profile::Media, 'L') => ControlCode::Consumer {
                usage: usage::PREVIOUS_TRACK,
            },
            (Profile::Media, _) => ControlCode::Consumer { usage: usage::MUTE },
            (Profile::FKeys, 'r') => ControlCode::VirtualKey { vk: vk::F14 },
            (Profile::FKeys, 'l') => ControlCode::VirtualKey { vk: vk::F13 },
            (Profile::FKeys, _) => ControlCode::VirtualKey { vk: vk::F15 },
        };
        let path = path_for(self.profile);
        self.send(RawEvent {
            source: SIM_SOURCE,
            path,
            signal: RawSignal::Button {
                code,
                pressed: true,
            },
            injected: false,
        });
        let release = match self.profile {
            Profile::Media => RawSignal::Neutral,
            Profile::FKeys => RawSignal::Button {
                code,
                pressed: false,
            },
        };
        self.send(RawEvent {
            source: SIM_SOURCE,
            path,
            signal: release,
            injected: false,
        });
    }

    fn command(&mut self, line: &str) -> bool {
        let mut parts = line.split_whitespace();
        let Some(cmd) = parts.next() else { return true };
        let count: u32 = parts
            .clone()
            .next()
            .and_then(|n| n.parse().ok())
            .unwrap_or(1)
            .min(100);
        match cmd {
            "r" | "right" | "cw" => (0..count).for_each(|_| self.tap('r')),
            "l" | "left" | "ccw" => (0..count).for_each(|_| self.tap('l')),
            "c" | "click" => (0..count).for_each(|_| self.tap('c')),
            "pr" => (0..count).for_each(|_| self.tap('R')),
            "pl" => (0..count).for_each(|_| self.tap('L')),
            "dc" => {
                let ctx = self.ctx();
                for o in self.engine.handle(Input::DoubleClick, ctx) {
                    print_output(o);
                }
            }
            "k" | "hotkey" => {
                let ctx = self.ctx();
                for o in self.engine.handle(Input::TogglePicker, ctx) {
                    print_output(o);
                }
            }
            "dup" => {
                println!("  (one clockwise step arriving on BOTH the HID and keyboard paths)");
                let path = path_for(self.profile);
                let other = if path == InputPath::Keyboard {
                    InputPath::HidConsumer
                } else {
                    InputPath::Keyboard
                };
                self.tap('r');
                self.send(RawEvent {
                    source: SIM_SOURCE,
                    path: other,
                    signal: RawSignal::Button {
                        code: ControlCode::VirtualKey { vk: vk::VOLUME_UP },
                        pressed: true,
                    },
                    injected: false,
                });
                println!(
                    "  duplicates dropped so far: {}",
                    self.normalizer.stats().other_path_dropped
                );
            }
            "inj" => {
                println!("  (a click that knobTrac itself injected — must be ignored)");
                let code = ControlCode::Consumer { usage: usage::MUTE };
                self.send(RawEvent {
                    source: SIM_SOURCE,
                    path: path_for(self.profile),
                    signal: RawSignal::Button {
                        code,
                        pressed: true,
                    },
                    injected: true,
                });
                println!(
                    "  injected events dropped so far: {}",
                    self.normalizer.stats().injected_dropped
                );
            }
            "fg" => {
                self.foreground = match parts.next() {
                    Some("browser") => Foreground::Browser,
                    Some("other") => Foreground::Other,
                    _ => Foreground::Unknown,
                };
                println!("  foreground: {:?}", self.foreground);
            }
            "pause" => {
                for o in self.engine.pause() {
                    print_output(o);
                }
                println!("  [dry-run] paused — knob would behave normally");
            }
            "resume" => {
                self.engine.resume();
                println!("  [dry-run] resumed");
            }
            "reset" => {
                for o in self.engine.reset() {
                    print_output(o);
                }
                println!("  reset to {}", self.engine.mode());
            }
            "s" | "status" => self.status(),
            "h" | "help" | "?" => help(),
            "q" | "quit" | "exit" => return false,
            other => println!("  unknown command \"{other}\" (type help)"),
        }
        true
    }

    fn status(&self) {
        let s = self.normalizer.stats();
        println!(
            "  mode: {}{} | foreground: {:?} | accepted {} · neutral {} · repeats dropped {} · other-path dropped {} · injected dropped {}",
            self.engine.mode(),
            if self.engine.is_paused() { " (paused)" } else { "" },
            self.foreground,
            s.accepted,
            s.neutral,
            s.repeats_dropped,
            s.other_path_dropped,
            s.injected_dropped
        );
    }
}

fn path_for(p: Profile) -> InputPath {
    match p {
        Profile::Media => InputPath::HidConsumer,
        Profile::FKeys => InputPath::Keyboard,
    }
}

fn print_output(o: Output) {
    match o {
        Output::ModeChanged { to, .. } => println!("  [dry-run] overlay: \"{to}\""),
        Output::Action(a) => println!("  [dry-run] would send: {a}"),
        Output::Notice(n) => println!("  [dry-run] overlay: \"{}\" (nothing sent)", n.message()),
        Output::Picker(PickerEvent::Opened { highlight }) => {
            println!("  [dry-run] picker opened, highlight: {highlight}")
        }
        Output::Picker(PickerEvent::Moved { highlight }) => {
            println!("  [dry-run] picker highlight: {highlight}")
        }
        Output::Picker(PickerEvent::Closed) => println!("  [dry-run] picker closed"),
        Output::List(ListEvent::Opened(k)) => println!("  [dry-run] {k:?} list opened"),
        Output::List(ListEvent::Moved(k, n)) => {
            println!("  [dry-run] {k:?} list highlight moved {n:+}")
        }
        Output::List(ListEvent::Closed(k)) => println!("  [dry-run] {k:?} list closed"),
    }
}

fn help() {
    println!(
        "  r [n]      turn clockwise n steps         l [n]   turn counterclockwise
  c [n]      click (runs the mode's click action, or picks in the picker)
  k          picker shortcut (Ctrl+Alt+N)     s       status
  pr / pl    press-and-turn right / left (opens the picker only if enabled)
  dc         double press (the knob switching layers): opens or closes the picker
  fg browser|other|unknown   set the pretend foreground window
  dup        same step on two event paths (dedup demo)
  inj        an injected event (loop-protection demo)
  pause | resume | reset      q       quit"
    );
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut profile = Profile::Media;
    let mut script: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--fkeys" => profile = Profile::FKeys,
            "--script" => {
                i += 1;
                script = args.get(i).cloned();
            }
            "-h" | "--help" => {
                println!("knobtrac-sim [--fkeys] [--script \"c r r l\"]");
                help();
                return;
            }
            other => {
                eprintln!("unknown argument {other}");
                std::process::exit(2);
            }
        }
        i += 1;
    }

    println!("knobTrac simulator — SIMULATED input, dry-run output. Nothing is sent to Windows.");
    println!(
        "Profile: {}. Foreground starts as a browser. Mode: Volume.",
        if profile == Profile::Media {
            "factory media keys"
        } else {
            "F13/F14/F15"
        }
    );
    let mut sim = Sim::new(profile);

    if let Some(script) = script {
        // Scripts use spaces between commands; "fg other" style commands use ';' separators.
        let cmds: Vec<&str> = if script.contains(';') {
            script.split(';').collect()
        } else {
            script.split_whitespace().collect()
        };
        for c in cmds {
            println!("> {}", c.trim());
            sim.command(c.trim());
        }
        sim.status();
        return;
    }

    help();
    let stdin = io::stdin();
    loop {
        print!("> ");
        io::stdout().flush().ok();
        let mut line = String::new();
        if stdin.lock().read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        if !sim.command(line.trim()) {
            break;
        }
    }
}
