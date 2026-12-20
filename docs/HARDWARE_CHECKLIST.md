# Hardware checklist

Everything below needs the real knob. Nothing here has been verified on hardware yet.

## Milestone 1: what does the knob send? (done 2026-12-19)

- [x] `list`, `identify` and `guided` ran on Windows 11. The knob is `0925:1234` (Keyboard Col01 + Consumer Control Col02).
- [x] One report per detent, with a neutral report after each.
- [x] Reports are attributable to the knob's Consumer Control handle. Windows adds its own synthesized VK copies.
- [x] Onboard remapping: none. The hold-while-plugging setup mode produced nothing.
- [ ] Keyboard volume keys comparison: skipped, because the keyboard has none.

## Global media-key mode (verified 2026-12-19)

- [ ] Dry run (`cargo run -p knobtrac -- --device 0925:1234`): turning logs nothing, a click logs a mode change, turning in Tabs/Scroll logs "would send".
- [ ] Live: in Volume mode, turning changes the volume and clicking does **not** mute.
- [x] Live: in Browser tabs with several tabs open, one step changes exactly one tab and the volume does **not** move.
- [ ] Live: Tabs mode with Notepad focused shows "Focus a browser" and sends nothing.
- [x] Live: in Scroll mode one step scrolls the window under the pointer and the volume does **not** move.
- [ ] `Ctrl+Alt+Shift+P` pauses (the knob changes volume and mutes again) and resumes.
- [ ] `Ctrl+Alt+Shift+Q` quits and the knob is a normal volume knob.
- [ ] Unplug while in Tabs mode: the log says the knob is not connected. Replug: blocking resumes.

## Mode picker overlay and click actions

- [ ] On start, a "knobTrac ready · Mode picker: Ctrl+Alt+N" panel appears and fades.
- [ ] `Ctrl+Alt+N` opens the picker in the middle of the screen with the mouse. The window you were typing in keeps focus (keep typing to check).
- [ ] Turning moves the highlight one row per step and wraps around. The volume does **not** move, even when the picker opens from Volume mode.
- [ ] A click selects the mode. The mode display appears near the bottom and fades. Nothing is muted.
- [ ] Clicking a mode row with the mouse selects it, and focus stays on your app.
- [ ] `Ctrl+Alt+N` again cancels. Leaving the picker alone for 5 s closes it.
- [ ] Volume mode click mutes and unmutes. Tabs click opens a new tab in a browser and shows "Focus a browser" elsewhere. Scroll click jumps to the top.
- [ ] `--press-turn-picker`: press-and-turn opens and moves the picker, and media players do **not** skip tracks.
- [ ] The overlay looks sharp on your display scaling (Settings > Display > Scale).

## New modes

- [ ] Window switcher: turning shows Windows' Alt+Tab view and moves through windows. A click (or stopping for 1.5 s) switches to the highlighted one. A click without turning opens Task View. Alt never stays stuck: type afterwards to check.
- [ ] Brightness: the laptop screen changes 5% per step, and the mode display shows a ring with the %. A click dims to 10%, and another click restores.
- [ ] Undo / Redo: in Notepad or Word, left undoes one step at a time and right redoes. A click does nothing.
- [ ] Arrow keys: turning moves up/down in a list or file. A click switches to left/right (good for slides or YouTube seeking), and the display says which.

## Tray app, clipboard, launcher, double-click

- [ ] `cargo build --release -p knobtrac`, then run `target\release\knobtrac.exe`. No console window appears, and the knob icon shows by the clock.
- [ ] Running it a second time says knobTrac is already running.
- [ ] With no settings file: a notification asks you to turn the knob. After one turn it reports the knob, then asks to turn on knob control.
- [ ] Left-click the tray icon to open the picker. Right-click it to open the menu, and check every item works.
- [ ] Clipboard: copy some text, an image (e.g. Win+Shift+S) and a file in Explorer. In Clipboard mode, turn to browse (the image shows a thumbnail). A click pastes into the focused app. A double press (then a turn) leaves the list for the picker. Clicking a row with the mouse pastes it.
- [ ] Clipboard privacy: copy a password from a password manager. It does **not** appear in the list.
- [ ] Launcher: use Launcher apps › Add app… to add Chrome, Steam and a Start-menu shortcut (e.g. Claude). Each shows its icon, and turn + click opens it.
- [ ] Double press: double-press the knob, then turn once. The picker opens (that turn doesn't move it). Turn to choose, click to pick. Single clicks act immediately.
- [ ] Zoom layer: after a double press, every mode still works (tabs, scroll, volume, clipboard), nothing zooms, and a click never saves. The log (tray › Open log) shows "knob double press".
- [ ] Double-press again, then turn: the picker opens again (back in the media layer). Unplugging is never needed.
- [ ] Typing Ctrl+= in a browser, and Ctrl+S in Notepad, on your real keyboard still zoom and save.
- [ ] Options › Double-press the knob opens the picker (off): a double press does nothing, but the knob keeps working in both layers.
- [ ] Options › Start with Windows: after signing out and back in, knobTrac is running.
- [ ] Ctrl+Alt+Shift+Q and tray › Quit both remove the icon, and the knob behaves normally.
- [ ] Restart Explorer (Task Manager › Windows Explorer › Restart): the tray icon comes back.
