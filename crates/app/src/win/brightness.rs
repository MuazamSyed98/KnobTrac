//! Laptop screen brightness through Windows' WMI brightness interface.
//!
//! Rather than a large COM binding, one hidden PowerShell process is kept open and fed
//! one-line commands, so each change takes milliseconds instead of a fresh PowerShell start.
//! Fast turns are coalesced: the worker applies the latest target, never a backlog.
//!
//! External monitors usually don't expose this interface; the overlay then says
//! "Not supported on this screen".

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

/// Brightness change per knob step, in percent.
pub const STEP: i32 = 5;
/// "Dim" target for the click action.
pub const DIM_LEVEL: u8 = 10;

pub enum Cmd {
    Adjust(i32),
    ToggleDim,
}

/// What the worker reports back to the UI thread.
pub enum Report {
    Level(u8),
    Unsupported,
    Failed(String),
}

struct Shell {
    _child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
}

impl Shell {
    fn start() -> Result<Shell, String> {
        let mut cmd = Command::new("powershell.exe");
        cmd.args([
            "-NoProfile",
            "-NoLogo",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("could not start PowerShell: {e}"))?;
        let stdin = child.stdin.take().ok_or("no stdin")?;
        let stdout = child.stdout.take().ok_or("no stdout")?;
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(Shell {
            _child: child,
            stdin,
            lines,
        })
    }

    /// Run one line and wait for its `KT:` answer.
    fn ask(&mut self, script: &str) -> Result<String, String> {
        writeln!(self.stdin, "{script}").map_err(|e| e.to_string())?;
        self.stdin.flush().map_err(|e| e.to_string())?;
        loop {
            match self.lines.recv_timeout(Duration::from_secs(5)) {
                Ok(l) => {
                    if let Some(v) = l.trim().strip_prefix("KT:") {
                        return Ok(v.to_string());
                    }
                }
                Err(RecvTimeoutError::Timeout) => return Err("PowerShell did not answer".into()),
                Err(RecvTimeoutError::Disconnected) => return Err("PowerShell exited".into()),
            }
        }
    }

    fn read(&mut self) -> Result<Option<u8>, String> {
        let v = self.ask(
            "$kb=(Get-CimInstance -Namespace root/WMI -ClassName WmiMonitorBrightness -ErrorAction SilentlyContinue | Select-Object -First 1).CurrentBrightness; if ($kb -eq $null) { 'KT:NONE' } else { \"KT:$kb\" }",
        )?;
        Ok(v.parse().ok())
    }

    fn set(&mut self, level: u8) -> Result<bool, String> {
        let v = self.ask(&format!(
            "if (-not $km) {{ $km = Get-CimInstance -Namespace root/WMI -ClassName WmiMonitorBrightnessMethods -ErrorAction SilentlyContinue | Select-Object -First 1 }}; if ($km) {{ Invoke-CimMethod -InputObject $km -MethodName WmiSetBrightness -Arguments @{{Timeout=[uint32]1; Brightness=[byte]{level}}} | Out-Null; 'KT:OK' }} else {{ 'KT:NONE' }}"
        ))?;
        Ok(v == "OK")
    }
}

/// Start the worker. `report` is called on the worker thread after every change.
pub fn start(report: impl Fn(Report) + Send + 'static) -> Sender<Cmd> {
    let (tx, rx) = channel::<Cmd>();
    std::thread::spawn(move || {
        let mut shell: Option<Shell> = None;
        let mut current: Option<u8> = None;
        let mut saved_before_dim: Option<u8> = None;
        while let Ok(first) = rx.recv() {
            // Coalesce everything already queued into one change.
            let mut cmds = vec![first];
            cmds.extend(rx.try_iter());

            if shell.is_none() {
                match Shell::start() {
                    Ok(s) => shell = Some(s),
                    Err(e) => {
                        report(Report::Failed(e));
                        continue;
                    }
                }
            }
            let sh = shell.as_mut().expect("started above");
            let level = match current {
                Some(l) => l,
                None => match sh.read() {
                    Ok(Some(l)) => l,
                    Ok(None) => {
                        report(Report::Unsupported);
                        continue;
                    }
                    Err(e) => {
                        shell = None; // restart PowerShell next time
                        report(Report::Failed(e));
                        continue;
                    }
                },
            };
            let mut target = level as i32;
            for c in cmds {
                match c {
                    Cmd::Adjust(steps) => {
                        saved_before_dim = None;
                        target += steps * STEP;
                    }
                    Cmd::ToggleDim => match saved_before_dim.take() {
                        Some(prev) => target = prev as i32,
                        None => {
                            saved_before_dim = Some(target.clamp(0, 100) as u8);
                            target = DIM_LEVEL as i32;
                        }
                    },
                }
            }
            let target = target.clamp(0, 100) as u8;
            match sh.set(target) {
                Ok(true) => {
                    current = Some(target);
                    report(Report::Level(target));
                }
                Ok(false) => report(Report::Unsupported),
                Err(e) => {
                    shell = None;
                    current = None;
                    report(Report::Failed(e));
                }
            }
        }
    });
    tx
}
