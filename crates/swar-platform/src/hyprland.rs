use crate::delivery::{PasteChord, Platform};
use serde::Deserialize;
use std::env;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};
use swar_core::SwarError;

const TERMINAL_CLASSES: &[&str] = &[
    "kitty",
    "alacritty",
    "foot",
    "footclient",
    "wezterm",
    "org.wezfurlong.wezterm",
    "ghostty",
    "com.mitchellh.ghostty",
    "konsole",
    "org.kde.konsole",
    "gnome-terminal",
    "org.gnome.terminal",
    "org.gnome.console",
    "xfce4-terminal",
    "terminator",
    "tilix",
    "urxvt",
    "rxvt",
    "xterm",
    "st",
    "st-256color",
    "rio",
    "warp",
];
const COMMAND_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_HYPRCTL_OUTPUT: u64 = 256 * 1024;

/// Focused window identity. Deliberately omits window title to obey privacy rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveWindow {
    pub address: String,
    pub class: String,
}

impl ActiveWindow {
    pub fn is_terminal(&self) -> bool {
        let lower = self.class.trim().to_ascii_lowercase();
        TERMINAL_CLASSES.iter().any(|&c| lower == c)
    }
}

#[derive(Debug, Deserialize)]
struct HyprActiveWindowJson {
    address: Option<String>,
    class: Option<String>,
}

#[derive(Debug, Deserialize)]
struct HyprVersionJson {
    version: Option<String>,
    tag: Option<String>,
}

#[derive(Debug, Default, Clone)]
pub struct HyprlandPlatform;

impl HyprlandPlatform {
    pub fn new() -> Self {
        Self
    }

    pub fn parse_active_window_json(raw: &str) -> Result<ActiveWindow, SwarError> {
        let parsed: HyprActiveWindowJson = serde_json::from_str(raw)
            .map_err(|e| SwarError::Platform(format!("invalid hyprctl activewindow json: {e}")))?;
        let address = parsed
            .address
            .filter(|a| !a.is_empty() && a != "0x0")
            .ok_or_else(|| SwarError::Platform("no active Hyprland window".into()))?;
        let class = parsed.class.unwrap_or_default();
        Ok(ActiveWindow { address, class })
    }

    pub fn parse_version_json(raw: &str) -> Option<String> {
        let parsed: HyprVersionJson = serde_json::from_str(raw).ok()?;
        let v = parsed.version.or(parsed.tag)?;
        let cleaned = v.trim().trim_start_matches('v').to_string();
        if cleaned.is_empty() {
            None
        } else {
            Some(cleaned)
        }
    }
}

impl Platform for HyprlandPlatform {
    fn active_window(&self) -> Result<ActiveWindow, SwarError> {
        let output = run_hyprctl(&["activewindow", "-j"])?;
        let stdout = String::from_utf8_lossy(&output);
        Self::parse_active_window_json(&stdout)
    }

    fn copy_to_clipboard(&self, text: &str) -> Result<(), SwarError> {
        let mut command = Command::new("wl-copy");
        command.args(["--type", "text/plain;charset=utf-8"]);
        copy_with_command(&mut command, text)
    }

    fn send_paste_chord(&self, chord: PasteChord) -> Result<(), SwarError> {
        // Small settle delay so Wayland clipboard offer is registered before Ctrl+V arrives.
        std::thread::sleep(std::time::Duration::from_millis(40));

        // Strictly Ctrl+V or Ctrl+Shift+V. NEVER presses Enter.
        let args: &[&str] = match chord {
            PasteChord::CtrlV => &["-M", "ctrl", "-k", "v", "-m", "ctrl"],
            PasteChord::CtrlShiftV => &[
                "-M", "ctrl", "-M", "shift", "-k", "v", "-m", "shift", "-m", "ctrl",
            ],
        };

        let mut child = Command::new("wtype")
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| SwarError::PasteFailed(format!("failed to run wtype: {e}")))?;
        let status = wait_child_timeout(&mut child, COMMAND_TIMEOUT)
            .map_err(|e| SwarError::PasteFailed(format!("wtype failed: {e}")))?;

        if !status.success() {
            return Err(SwarError::PasteFailed(format!(
                "wtype exited with {status}"
            )));
        }
        Ok(())
    }

    fn hyprland_version(&self) -> Option<String> {
        if let Ok(output) = run_hyprctl(&["version", "-j"]) {
            let stdout = String::from_utf8_lossy(&output);
            if let Some(v) = Self::parse_version_json(&stdout) {
                return Some(v);
            }
        }
        // Fallback: parse `hyprctl version` plain output or pacman package info.
        let plain = run_hyprctl(&["version"]).ok()?;
        let text = String::from_utf8_lossy(&plain);
        for line in text.lines() {
            if let Some(idx) = line.find("Hyprland ") {
                let rest = &line[idx + "Hyprland ".len()..];
                if let Some(tok) = rest.split_whitespace().next() {
                    let clean = tok.trim_start_matches('v');
                    if clean.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                        return Some(clean.to_string());
                    }
                }
            }
        }
        None
    }
}

fn run_hyprctl(args: &[&str]) -> Result<Vec<u8>, SwarError> {
    run_command_memfd("hyprctl", args)
}

fn run_command_memfd(program: &str, args: &[&str]) -> Result<Vec<u8>, SwarError> {
    // A memfd avoids pipe backpressure and never writes the active-window JSON
    // (which may contain a title) to disk or logs.
    let fd = unsafe { libc::memfd_create(c"swar-hyprctl".as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(SwarError::Platform(format!(
            "cannot allocate hyprctl output buffer: {}",
            io::Error::last_os_error()
        )));
    }
    let mut output = unsafe { File::from_raw_fd(fd) };
    let child_stdout = output
        .try_clone()
        .map_err(|e| SwarError::Platform(format!("cannot clone output buffer: {e}")))?;
    let mut child = Command::new(program)
        .args(args)
        .stdout(Stdio::from(child_stdout))
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| SwarError::Platform(format!("hyprctl failed to launch: {e}")))?;
    let status = wait_child_timeout(&mut child, COMMAND_TIMEOUT)
        .map_err(|e| SwarError::Platform(format!("hyprctl failed: {e}")))?;
    if !status.success() {
        return Err(SwarError::Platform(format!("hyprctl exited with {status}")));
    }
    let len = output
        .metadata()
        .map_err(|e| SwarError::Platform(format!("cannot read output size: {e}")))?
        .len();
    if len > MAX_HYPRCTL_OUTPUT {
        return Err(SwarError::Platform("hyprctl response is too large".into()));
    }
    output
        .seek(SeekFrom::Start(0))
        .map_err(|e| SwarError::Platform(format!("cannot rewind output: {e}")))?;
    let mut bytes = Vec::with_capacity(len as usize);
    output
        .read_to_end(&mut bytes)
        .map_err(|e| SwarError::Platform(format!("cannot read hyprctl output: {e}")))?;
    Ok(bytes)
}

/// The clipboard server forks. Its child can keep stderr open for the entire
/// clipboard lifetime, so captured output would block the daemon indefinitely.
fn copy_with_command(command: &mut Command, text: &str) -> Result<(), SwarError> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| SwarError::ClipboardFailed(format!("failed to run wl-copy: {e}")))?;

    if let Some(mut stdin) = child.stdin.take()
        && let Err(err) = write_all_timeout(&mut stdin, text.as_bytes(), COMMAND_TIMEOUT)
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err(SwarError::ClipboardFailed(format!(
            "wl-copy stdin write failed: {err}"
        )));
    }

    let status = wait_child_timeout(&mut child, COMMAND_TIMEOUT)
        .map_err(|e| SwarError::ClipboardFailed(format!("wl-copy failed: {e}")))?;
    if !status.success() {
        return Err(SwarError::ClipboardFailed(format!(
            "wl-copy exited with {status}"
        )));
    }
    Ok(())
}

fn write_all_timeout<W: Write + AsRawFd>(
    writer: &mut W,
    mut bytes: &[u8],
    timeout: Duration,
) -> io::Result<()> {
    let fd = writer.as_raw_fd();
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let deadline = Instant::now() + timeout;
    while !bytes.is_empty() {
        match writer.write(bytes) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "clipboard pipe closed",
                ));
            }
            Ok(n) => bytes = &bytes[n..],
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "clipboard pipe write timed out",
                    ));
                }
                let mut pollfd = libc::pollfd {
                    fd,
                    events: libc::POLLOUT,
                    revents: 0,
                };
                let timeout_ms = remaining.as_millis().min(i32::MAX as u128) as i32;
                let rc = unsafe { libc::poll(&mut pollfd, 1, timeout_ms.max(1)) };
                if rc < 0 {
                    let poll_err = io::Error::last_os_error();
                    if poll_err.kind() != io::ErrorKind::Interrupted {
                        return Err(poll_err);
                    }
                }
            }
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

fn wait_child_timeout(child: &mut Child, timeout: Duration) -> io::Result<ExitStatus> {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(io::Error::new(io::ErrorKind::TimedOut, "command timed out"));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct PlatformDiagnostics {
    pub wayland_display: Option<String>,
    pub hyprland_signature: bool,
    pub hyprland_version: Option<String>,
    pub has_hyprctl: bool,
    pub has_wl_copy: bool,
    pub has_wtype: bool,
}

pub fn diagnose_platform() -> PlatformDiagnostics {
    let platform = HyprlandPlatform::new();
    PlatformDiagnostics {
        wayland_display: env::var("WAYLAND_DISPLAY").ok().filter(|s| !s.is_empty()),
        hyprland_signature: env::var("HYPRLAND_INSTANCE_SIGNATURE")
            .ok()
            .is_some_and(|s| !s.is_empty()),
        hyprland_version: platform.hyprland_version(),
        has_hyprctl: command_exists("hyprctl"),
        has_wl_copy: command_exists("wl-copy"),
        has_wtype: command_exists("wtype"),
    }
}

fn command_exists(bin: &str) -> bool {
    let Some(path_var) = env::var_os("PATH") else {
        return false;
    };
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(bin);
        if candidate.is_file() {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_input_times_out_if_child_stops_reading() {
        let mut child = match Command::new("sleep")
            .arg("10")
            .stdin(Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(err) => panic!("test child failed to start: {err}"),
        };
        let Some(mut stdin) = child.stdin.take() else {
            let _ = child.kill();
            panic!("test child stdin missing");
        };
        let start = Instant::now();
        let result = write_all_timeout(
            &mut stdin,
            &vec![b'x'; 1024 * 1024],
            Duration::from_millis(100),
        );
        let _ = child.kill();
        let _ = child.wait();
        assert!(result.is_err_and(|err| err.kind() == io::ErrorKind::TimedOut));
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn clipboard_command_does_not_wait_for_forked_descendant() {
        let mut command = Command::new("sh");
        command.args(["-c", "cat >/dev/null; sleep 3 &"]);
        let start = Instant::now();
        assert!(copy_with_command(&mut command, "বাংলা text").is_ok());
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "clipboard command waited for a background descendant"
        );
    }

    #[test]
    fn clipboard_command_times_out_if_parent_never_exits() {
        let mut command = Command::new("sh");
        command.args(["-c", "cat >/dev/null; sleep 10"]);
        let start = Instant::now();
        let err = copy_with_command(&mut command, "test").unwrap_err();
        assert!(matches!(err, SwarError::ClipboardFailed(_)));
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn bounded_command_output_stays_in_memory() {
        let output = run_command_memfd("sh", &["-c", "printf '{\"address\":\"0x123\"}'"]);
        assert_eq!(output.as_deref(), Ok(br#"{"address":"0x123"}"#.as_slice()));
    }

    #[test]
    fn parses_hyprctl_active_window_without_reading_title() {
        let json = r#"{
            "address": "0x55a12345",
            "class": "kitty",
            "title": "SECRET WINDOW TITLE MUST NOT BE STORED"
        }"#;
        let win = HyprlandPlatform::parse_active_window_json(json).unwrap();
        assert_eq!(win.address, "0x55a12345");
        assert_eq!(win.class, "kitty");
        assert!(win.is_terminal());
    }

    #[test]
    fn rejects_empty_active_window() {
        assert!(HyprlandPlatform::parse_active_window_json("{}").is_err());
        assert!(HyprlandPlatform::parse_active_window_json(r#"{"address":"0x0"}"#).is_err());
    }

    #[test]
    fn parses_hyprland_version_json() {
        let v = HyprlandPlatform::parse_version_json(r#"{"version":"0.57.2","tag":"v0.57.2"}"#);
        assert_eq!(v.as_deref(), Some("0.57.2"));
    }
}
