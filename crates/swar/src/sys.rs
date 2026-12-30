use std::fs::{self, Permissions};
use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::io::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::process::ChildStdin;
use std::time::{Duration, Instant};
use swar_core::{Config, SwarError, SwarPaths};

pub fn resolve_paths() -> SwarPaths {
    let uid = unsafe { libc::geteuid() };
    SwarPaths::resolve(
        std::env::var("HOME").ok().as_deref(),
        std::env::var("XDG_CONFIG_HOME").ok().as_deref(),
        std::env::var("XDG_DATA_HOME").ok().as_deref(),
        std::env::var("XDG_STATE_HOME").ok().as_deref(),
        std::env::var("XDG_RUNTIME_DIR").ok().as_deref(),
        uid,
    )
}

pub fn load_config(paths: &SwarPaths) -> Config {
    match fs::read_to_string(paths.config_file()) {
        Ok(raw) => Config::from_toml_str(&raw).unwrap_or_default(),
        Err(_) => Config::default(),
    }
}

pub fn save_config(paths: &SwarPaths, cfg: &Config) -> Result<(), SwarError> {
    fs::create_dir_all(&paths.config_dir)
        .map_err(|e| SwarError::Storage(format!("cannot create config dir: {e}")))?;
    let body = cfg.to_toml_string()?;
    let tmp = paths.config_dir.join("config.toml.tmp");
    fs::write(&tmp, body)
        .map_err(|e| SwarError::Storage(format!("cannot write config temp file: {e}")))?;
    fs::rename(&tmp, paths.config_file())
        .map_err(|e| SwarError::Storage(format!("cannot replace config file: {e}")))?;
    Ok(())
}

/// Bind the Unix domain socket inside a `0700` directory, removing stale sockets safely.
pub fn bind_secure_socket(socket_path: &Path) -> Result<UnixListener, SwarError> {
    let parent = socket_path
        .parent()
        .ok_or_else(|| SwarError::Storage("socket path has no parent directory".into()))?;
    fs::create_dir_all(parent)
        .map_err(|e| SwarError::Storage(format!("cannot create runtime dir: {e}")))?;
    fs::set_permissions(parent, Permissions::from_mode(0o700))
        .map_err(|e| SwarError::Storage(format!("cannot chmod runtime dir to 0700: {e}")))?;

    if socket_path.exists() {
        // Only remove stale socket if nothing is actively listening on it.
        if UnixStream::connect(socket_path).is_ok() {
            return Err(SwarError::Platform(
                "swar daemon is already running on this socket".into(),
            ));
        }
        let _ = fs::remove_file(socket_path);
    }

    let listener = UnixListener::bind(socket_path)
        .map_err(|e| SwarError::Storage(format!("cannot bind daemon socket: {e}")))?;
    let _ = fs::set_permissions(socket_path, Permissions::from_mode(0o600));
    Ok(listener)
}

/// Verify via `SO_PEERCRED` that the connecting client runs under the same UID as the daemon.
pub fn verify_peer_uid(stream: &UnixStream) -> Result<(), SwarError> {
    let expected_uid = unsafe { libc::geteuid() };
    let mut cred = libc::ucred {
        pid: 0,
        uid: u32::MAX,
        gid: u32::MAX,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let rc = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    };
    if rc != 0 {
        return Err(SwarError::Protocol("failed to read SO_PEERCRED".into()));
    }
    if cred.uid != expected_uid {
        return Err(SwarError::Protocol(format!(
            "rejected peer uid {} (expected {})",
            cred.uid, expected_uid
        )));
    }
    Ok(())
}

/// Lower current process CPU priority slightly for background file transcription jobs.
pub fn lower_process_priority() {
    unsafe {
        libc::nice(10);
    }
}

/// Binary pipe framing between daemon and worker:
/// `[u8 tag][u32 BE len][payload]`
pub const TAG_CONTROL_JSON: u8 = 1;
pub const TAG_PCM_F32_LE: u8 = 2;
pub const MAX_PIPE_FRAME: usize = 4 * 1024 * 1024;

/// Bounds writes to a worker that stops reading its stdin. This runs only on
/// the daemon control thread, never in the microphone callback.
pub struct TimedWorkerStdin {
    inner: ChildStdin,
    timeout: Duration,
}

impl TimedWorkerStdin {
    pub fn new(inner: ChildStdin, timeout: Duration) -> io::Result<Self> {
        let fd = inner.as_raw_fd();
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 {
            return Err(io::Error::last_os_error());
        }
        if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { inner, timeout })
    }
}

impl Write for TimedWorkerStdin {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let deadline = Instant::now() + self.timeout;
        loop {
            match self.inner.write(buf) {
                Ok(n) => return Ok(n),
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "worker pipe write timed out",
                        ));
                    }
                    let mut pollfd = libc::pollfd {
                        fd: self.inner.as_raw_fd(),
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
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

pub fn write_pipe_frame<W: Write>(
    writer: &mut W,
    tag: u8,
    payload: &[u8],
) -> Result<(), SwarError> {
    if payload.len() > MAX_PIPE_FRAME {
        return Err(SwarError::Protocol("pipe frame exceeds limit".into()));
    }
    let mut header = [0u8; 5];
    header[0] = tag;
    header[1..5].copy_from_slice(&(payload.len() as u32).to_be_bytes());
    writer
        .write_all(&header)
        .map_err(|e| SwarError::WorkerFailed(format!("pipe header write failed: {e}")))?;
    writer
        .write_all(payload)
        .map_err(|e| SwarError::WorkerFailed(format!("pipe payload write failed: {e}")))?;
    writer
        .flush()
        .map_err(|e| SwarError::WorkerFailed(format!("pipe flush failed: {e}")))?;
    Ok(())
}

pub fn read_pipe_frame<R: Read>(reader: &mut R) -> Result<(u8, Vec<u8>), SwarError> {
    let mut header = [0u8; 5];
    reader
        .read_exact(&mut header)
        .map_err(|e| SwarError::WorkerFailed(format!("pipe header read failed: {e}")))?;
    let tag = header[0];
    let len = u32::from_be_bytes([header[1], header[2], header[3], header[4]]) as usize;
    if len > MAX_PIPE_FRAME {
        return Err(SwarError::Protocol("pipe frame too large".into()));
    }
    let mut payload = vec![0u8; len];
    reader
        .read_exact(&mut payload)
        .map_err(|e| SwarError::WorkerFailed(format!("pipe payload read failed: {e}")))?;
    Ok((tag, payload))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};
    use tempfile::tempdir;

    #[test]
    fn socket_directory_is_0700_and_peer_uid_matches() {
        let dir = tempdir().unwrap();
        let sock = dir.path().join("run/swar.sock");
        let listener = bind_secure_socket(&sock).unwrap();

        let mode = fs::metadata(sock.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700);

        let client = UnixStream::connect(&sock).unwrap();
        let (server_conn, _) = listener.accept().unwrap();
        assert!(verify_peer_uid(&server_conn).is_ok());
        drop(client);
    }

    #[test]
    fn pipe_frame_roundtrip() {
        let mut buf = Vec::new();
        write_pipe_frame(&mut buf, TAG_CONTROL_JSON, b"hello").unwrap();
        let (tag, payload) = read_pipe_frame(&mut buf.as_slice()).unwrap();
        assert_eq!(tag, TAG_CONTROL_JSON);
        assert_eq!(payload, b"hello");
    }

    #[test]
    fn worker_pipe_write_times_out_when_child_stops_reading() {
        let mut child = match Command::new("sleep")
            .arg("30")
            .stdin(Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(err) => panic!("test child failed to start: {err}"),
        };
        let Some(stdin) = child.stdin.take() else {
            let _ = child.kill();
            panic!("test child stdin missing");
        };
        let mut writer = match TimedWorkerStdin::new(stdin, Duration::from_millis(100)) {
            Ok(writer) => writer,
            Err(err) => {
                let _ = child.kill();
                panic!("test pipe could not be configured: {err}");
            }
        };
        let start = Instant::now();
        let result = writer.write_all(&vec![0u8; 1024 * 1024]);
        let _ = child.kill();
        let _ = child.wait();
        assert!(result.is_err_and(|err| err.kind() == io::ErrorKind::TimedOut));
        assert!(start.elapsed() < Duration::from_secs(2));
    }
}
