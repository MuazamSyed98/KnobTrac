# Developing knobTrac

## Layout

```
crates/
  core/   knobtrac-core   pure Rust: modes, engine, input normalizer, double-click, devices, settings
  app/    knobtrac        the Windows tray app (+ a portable overlay renderer)
  sim/    knobtrac-sim    simulated knob → real engine → dry-run log (any OS)
  diag/   knobtrac-diag   read-only Raw Input diagnostic for new knobs
docs/
  DEVELOPMENT.md          this file
  HARDWARE_CHECKLIST.md   checks that need a real knob
```

## Pipeline

```
Raw Input report ─► Normalizer ─► ClickResolver ─► Engine ─► Commands ─► Windows layer
 (knob only)        (clean Click/Turn) (double-click)  (modes)   (actions,   (SendInput, overlay,
                                                                  overlays)   clipboard, tray…)
```

- **`knobtrac-core` never calls Windows.** The engine decides *what* should happen and returns requests such as `SwitchTab { Next, 1 }` or `List(Opened(Clipboard))`. That makes nearly everything testable on any machine (`cargo test --workspace`).
- **`controller.rs`** ties device routing, normalizing, double-click timing and the engine together, and computes the `BlockPolicy`: which Windows media keys the keyboard hook must swallow right now.
- **`crates/app/src/win/`** is thin Windows glue, one file per concern:

  | File | Job |
  |---|---|
  | `run.rs` | main loop, tray app wiring |
  | `hook.rs` | keyboard hook |
  | `inject.rs` | SendInput |
  | `overlay.rs` | layered windows |
  | `tray.rs` | tray icon and menu |
  | `clipboard.rs` | clipboard history |
  | `launcher.rs` | launcher apps |
  | `brightness.rs` | WMI brightness |
  | `rawinput.rs` | Raw Input |
  | `system.rs` | autostart, log, single instance |

- **`render.rs`** draws every overlay into pixels with tiny-skia and fontdue. It's portable, so the design can be previewed anywhere:

  ```
  cargo run -p knobtrac --example preview -- out-dir [regular.ttf semibold.ttf]
  ```

The Windows code can be type-checked on other OSes:

```
cargo check -p knobtrac --features wincheck
cargo clippy -p knobtrac-diag --features wincheck
```

## Hardware findings (AIMOS AM-U002, `0925:1234`, 2026-12-19)

Recorded with `knobtrac-diag guided` on Windows 11:

| Behaviour | Result |
|---|---|
| Turn one step | One Consumer report (Volume Increment `0xE9` / Decrement `0xEA`), then a neutral report. Fast spins still give one report per step. |
| Click | One Mute (`0xE2`) report, apparently sent on release. |
| Fast double press | Nothing is reported. The knob switches to its built-in **zoom layer** (2026-12-20 capture). Another double press switches back. Unplugging also resets it. |
| Zoom layer | Sent from the knob's **keyboard** collection: right turn = Ctrl+`=`, left turn = Ctrl+`-`, click = **Ctrl+S**. Ctrl down → key down takes 0.2–0.6 ms. |
| Long press | Nothing is reported. Per the listing, an 8 s hold toggles a night-light. |
| Press + turn | Next Track (`0xB5`) / Previous Track (`0xB6`). |
| Attribution | Every report comes from the knob's own Consumer Control handle. |
| Windows' copies | Windows also synthesizes VK_VOLUME_* keys with no source device. These are what change the volume. |
| Onboard remapping | None. The hidden setup mode of older AIMOS/iWit knobs doesn't exist on this model. |

Consequences for the design:

- Actions come from the knob's attributed HID reports.
- A low-level keyboard hook blocks the synthesized volume keys only while they'd do the wrong thing. This was verified on hardware: the volume stays put in Tabs and Scroll mode.
- The hook can't tell devices apart, which is why knob control is opt-in and documented.
- The zoom layer is treated as the same knob (`Controller::zoom_key`). The hook recognises its shortcuts by timing (`core/src/zoomkeys.rs`): the key must follow a *fresh* Ctrl press within 8 ms by the hook's clock and one Windows tick, with nothing in between. People's Ctrl+=/-/S always pass. Ctrl itself always passes, so apps only see a harmless bare Ctrl tap.
- The double press is invisible, so a change of layer between two events is reported as `Input::DoubleClick`, which opens or closes the picker. The event that reveals it is used up. If you double-press twice before touching the knob again, the layers match and nothing is seen.

## Adding a mode

1. Add the variant to `Mode` (`core/src/mode.rs`), with its label and its position in `Mode::ALL`.
2. Decide what a turn does in `Engine::turn` and the default click in `ClickAction::default_for` (`core/src/engine.rs`). Add an `Action` variant if needed.
3. Perform the action in `win/inject.rs` (or the executor in `win/run.rs` for anything slow).
4. Draw an icon for it in `icon()` in `render.rs`.
5. Add engine tests. The compiler will point at every `match` that needs the new case.

Settings files written by older versions gain new modes automatically (see `Settings::from_json`).

## Safety rules the code keeps

- Emergency pause and quit hotkeys are registered **before** any interception. knobTrac refuses to start without them.
- The hook only ever blocks Volume Up, Volume Down and Mute, Next/Previous Track when press-and-turn opens the picker, and the knob's machine-timed `=`/`-`/`S` (never Ctrl, never a person's typing). It never blocks keys knobTrac or another program injected.
- The window switcher's held Alt is released on click, timeout, pause, picker, mode change, unplug and quit.
- Nothing is blocked while paused, while the knob is unplugged, or before it's recognised.
- Overlays are no-activate tool windows, so they never take focus.

## Rust notes for TypeScript developers

- **The workspace is like a monorepo**: four packages, with `core` free of OS dependencies.
- **Enums carry data** (`Output::List(ListEvent::Moved(kind, 1))`), much like discriminated unions. `match` must handle every case, so adding a mode or action is a compile error until every place that uses it handles it.
- **`Result` instead of exceptions:** an invalid config can't reach the engine unhandled.
- **`unsafe`** appears only around Windows calls, with buffers sized as Windows reports and a `SAFETY:` comment on each block.
