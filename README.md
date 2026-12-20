# knobTrac

**Turn a $20 USB volume knob into a desktop controller.** Turn to switch browser tabs, scroll, flip between windows, step through your clipboard history, launch apps and more. A small overlay lets you pick the mode, and your current window never loses focus.

![The knobTrac mode picker, clipboard history and launcher overlays](docs/overlay-preview.png)

knobTrac is a lightweight Windows tray app written in Rust. It's free and open source (MIT) and runs entirely on your PC: no accounts, no cloud, no telemetry.

## Features

Open the **mode picker** with **Ctrl+Alt+N**, a left-click on the tray icon, or a **double press on the knob** (then turn or click once). Press-and-turn can open it too (optional). Turn to choose a mode, then click.

| Mode | Turn left / right | Click |
|---|---|---|
| **Volume** | Volume down / up | Mute |
| **Browser tabs** | Previous / next tab | New tab |
| **Scroll** | Scroll up / down (the window under the pointer) | Jump to top |
| **Window switcher** | Previous / next window (Alt+Tab) | Go to that window (or open Task View) |
| **Brightness** | Laptop screen 5% dimmer / brighter | Dim to 10% / restore |
| **Undo / Redo** | Undo / redo, one step at a time | Nothing (so a stray click can't change your work) |
| **Arrow keys** | ↑ / ↓ (or ← / →) | Switch between ↑↓ and ←→ |
| **Clipboard** | Browse your last 10 copies | Paste the highlighted copy |
| **Launcher** | Browse your favourite apps | Open the app |

**Also included:**
- A quiet on-screen display shows the mode you're in, and the brightness level when it changes. It never takes focus and is click-through.
- **Clipboard history** keeps any kind of copy (text, images, files) in memory only, never on disk. It skips anything a password manager marks as private.
- **Launcher apps** are added from the tray menu: pick any app, Start-menu shortcut (including Microsoft Store apps), or file.
- **Automatic knob setup:** turn the knob once and knobTrac recognises it.
- **Emergency keys:** **Ctrl+Alt+Shift+P** pauses knobTrac instantly and **Ctrl+Alt+Shift+Q** quits, giving the knob back its normal behaviour.

## Install

1. Download **`knobtrac.exe`** from the [latest release](https://github.com/MuazamSyed98/KnobTrac/releases/latest).
2. Run it. No installer and no admin rights are needed. Windows SmartScreen may warn about an unrecognised app. Click **More info**, then **Run anyway**. The source is all here if you'd like to build it yourself.
3. **Turn your knob once.** knobTrac recognises it and asks whether to turn on knob control (see [How it works](#how-it-works)).
4. Look for the knob icon next to the clock (you may need to click **^**). Right-click it for everything else, including **Options › Start with Windows**.

### Requirements

- Windows 10 or 11.
- A USB knob that works as a **media-key volume knob**, i.e. it changes the volume and mutes without any software. knobTrac is developed with the **AIMOS AM-U002** (USB-C, `0925:1234`). Most generic volume knobs work the same way. If yours doesn't, run the diagnostic tool (below) and open an issue with its report.
- Brightness mode needs a laptop's built-in screen.

## How it works

Most of these knobs can't be reprogrammed. They send Windows' standard **Volume Up / Volume Down / Mute** keys. knobTrac:

1. **Recognises the knob's own signals** (with Windows Raw Input), so your keyboard and other devices never trigger knobTrac.
2. **Blocks Windows' volume keys while it needs to.** In Volume mode the knob changes the volume as usual. In every other mode, knobTrac blocks the volume keys and does that mode's action instead.

> **Good to know:** Windows can't tell which device a volume key came from. So in modes other than Volume, volume keys on **any** device (a keyboard, a headset) are blocked too. Pause (Ctrl+Alt+Shift+P) or switch to Volume mode to use them. knobTrac asks before turning this on, and you can switch it off any time from the tray menu (**Knob control**).

The knob has four gestures: **turn**, **click**, **press-and-turn** and **double press**. It doesn't report a long press, so knobTrac doesn't offer one.

**About the double press:** on the AIMOS knob a fast double press is handled by the knob itself. It switches to a built-in "zoom" layer and sends nothing at the moment you press. In that layer, turning sends Ctrl+= / Ctrl+- (zoom in / out) and a click sends Ctrl+S (Save). knobTrac understands both layers: it blocks those shortcuts and does the mode's action instead, so the knob keeps working whichever layer it's in. Because the knob is silent when it switches, knobTrac notices the double press at your **next turn or click**, and opens the picker then. Ctrl+=, Ctrl+- and Ctrl+S typed on your keyboard are never blocked: the knob sends them within a millisecond of Ctrl, which no person can do.

## Tray menu

Right-click the tray icon for:

- **Mode:** jump straight to any mode.
- **Knob control:** turn the key blocking described above on or off.
- **Pause** knobTrac.
- **Launcher apps:** add or remove apps.
- **Options:** double press opens the picker, press-and-turn opens the picker, show the mode display, start with Windows, set up a different knob, clear clipboard history.
- **Open settings file** and **Open log**.
- **Quit**.

## Settings

Settings live in `%APPDATA%\knobTrac\settings.json`. Most can be changed from the tray menu. The rest can be edited by hand (restart knobTrac afterwards):

| Setting | Default | What it does |
|---|---|---|
| `picker.hotkey` | `"Ctrl+Alt+N"` | Shortcut that opens the mode picker. If another app has already registered it, knobTrac tries Ctrl+Alt+Shift+K, Ctrl+Alt+Shift+M, then Ctrl+Alt+F12. |
| `picker.double_press_opens` | `true` | A double press on the knob opens (and closes) the picker. |
| `picker.software_double_click` | `false` | For knobs that send two separate clicks instead of doing their own double press: detect the double-click by timing. Single clicks then wait `double_click_ms`. |
| `picker.double_click_ms` | `450` | How close two clicks must be to count as a software double-click. |
| `picker.auto_close_ms` | `5000` | Close the picker and lists after this long without input. |
| `modes[].enabled` | `true` | Hide modes you don't use. The order of `modes` is the picker order. |
| `modes[].steps_per_action` | `1` | Turn sensitivity: knob steps per action. |
| `modes[].click` | per mode | One of `nothing`, `mute`, `play_pause`, `new_tab`, `reopen_tab`, `jump_top`, `jump_bottom`, `middle_click`, `next_mode`, `select_window`, `toggle_dim`, `save`, `toggle_arrow_axis`, `enter`. |
| `overlay.accent` | `"#22D3EE"` | Accent colour. |
| `overlay.fade_ms` | `1500` | How long the mode display stays up. |
| `clipboard.history` | `10` | How many copies to keep (1–50). |
| `clipboard.max_item_mb` | `32` | Larger copies aren't kept. |
| `browsers` | Chrome, Edge, Firefox, Brave, Opera, Vivaldi, Arc | Programs where Browser tabs mode works. |

A file that can't be read is kept as `settings.json.bad-<time>` and defaults are used, so a typo never loses your setup.

## Uninstall

1. Right-click the tray icon. Turn off **Options › Start with Windows**, then **Quit**.
2. Delete `knobtrac.exe`, plus `%APPDATA%\knobTrac` (settings) and `%LOCALAPPDATA%\knobTrac` (log).

knobTrac changes nothing else on your PC. It doesn't install drivers or flash the knob, and it makes no registry changes besides the optional Start with Windows entry.

## Troubleshooting

- **Ctrl+Alt+N opens something else:** another app is using it. Set `picker.hotkey` in the settings file, or start knobTrac with `--hotkey "Ctrl+Alt+Shift+L"`.
- **The knob isn't recognised:** use **Options › Set up a different knob**, then turn it. To see exactly what your knob sends, run `knobtrac-diag.exe identify` and `knobtrac-diag.exe guided --device VID:PID` from the release zip, and attach the report it writes to an issue.
- **Volume still changes in other modes:** check that **Knob control** is ticked in the tray menu.
- **Tabs or scrolling don't reach one app:** Windows doesn't let normal apps send input to apps running as administrator.
- **Something else:** right-click the tray icon, choose **Open log**, and include the log in an issue.

## Build from source

You need [Rust](https://rustup.rs). On Windows, either the default MSVC toolchain (with Visual Studio Build Tools' C++ workload) or the GNU toolchain (`rustup default stable-x86_64-pc-windows-gnu`, nothing else to install) works.

```powershell
git clone https://github.com/MuazamSyed98/KnobTrac.git
cd KnobTrac
cargo test --workspace                 # runs on any OS
cargo run -p knobtrac                  # development build, with a console for the log
cargo build --release -p knobtrac      # target\release\knobtrac.exe, no console
```

Useful extras:

```powershell
cargo run -p knobtrac-sim                    # a simulated knob in the terminal (any OS)
cargo run -p knobtrac-diag -- identify       # find your knob (read-only)
cargo run -p knobtrac -- --console --dry-run # overlay only, log printed to the terminal
```

See [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md) for the architecture, the hardware findings behind the design, and how to add a mode.

## Contributing

Issues and pull requests are welcome, especially reports from other knob models (run `knobtrac-diag` and attach the report). Please run `cargo fmt`, `cargo clippy --workspace --all-targets` and `cargo test --workspace` before opening a pull request.

## License

[MIT](LICENSE) © 2026 Muazam Ali Syed
