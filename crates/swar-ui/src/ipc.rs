use gtk4::glib;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;
use swar_core::protocol::{read_frame, write_frame};
use swar_core::{ClientRequest, DaemonEvent, DaemonResponse, SwarError, SwarPaths};

pub fn send_request(paths: &SwarPaths, req: &ClientRequest) -> Result<DaemonResponse, SwarError> {
    let mut stream = UnixStream::connect(paths.socket_path())
        .map_err(|e| SwarError::Protocol(format!("cannot connect to swar daemon: {e}")))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    write_frame(&mut stream, req)?;
    read_frame(&mut stream)
}

/// Keep network/socket waits off GTK's main thread. The caller may poll the
/// receiver to display an error, or drop it when daemon events provide feedback.
pub fn send_request_background(
    paths: SwarPaths,
    req: ClientRequest,
) -> Receiver<Result<DaemonResponse, SwarError>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(send_request(&paths, &req));
    });
    rx
}

pub fn send_request_on_main(
    paths: SwarPaths,
    req: ClientRequest,
    on_result: impl FnOnce(Result<DaemonResponse, SwarError>) + 'static,
) {
    let rx = send_request_background(paths, req);
    let mut callback = Some(on_result);
    glib::timeout_add_local(Duration::from_millis(25), move || match rx.try_recv() {
        Ok(result) => {
            if let Some(cb) = callback.take() {
                cb(result);
            }
            glib::ControlFlow::Break
        }
        Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
        Err(mpsc::TryRecvError::Disconnected) => {
            if let Some(cb) = callback.take() {
                cb(Err(SwarError::Protocol(
                    "daemon request thread disconnected".into(),
                )));
            }
            glib::ControlFlow::Break
        }
    });
}

/// Spawn a background thread subscribing to daemon events and invoking `on_event` for each event.
pub fn spawn_event_subscriber(
    paths: SwarPaths,
    on_event: impl Fn(DaemonEvent) + Send + 'static,
    on_disconnect: impl Fn() + Send + 'static,
) {
    std::thread::spawn(move || {
        let Ok(mut stream) = UnixStream::connect(paths.socket_path()) else {
            on_disconnect();
            return;
        };
        if write_frame(&mut stream, &ClientRequest::Subscribe).is_err() {
            on_disconnect();
            return;
        }
        match read_frame::<_, DaemonResponse>(&mut stream) {
            Ok(DaemonResponse::Subscribed) => {}
            _ => {
                on_disconnect();
                return;
            }
        }
        loop {
            match read_frame::<_, DaemonEvent>(&mut stream) {
                Ok(evt) => on_event(evt),
                Err(_) => {
                    on_disconnect();
                    break;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::net::UnixListener;
    use std::time::{Instant, SystemTime, UNIX_EPOCH};

    #[test]
    fn background_request_does_not_block_gtk_on_slow_daemon() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("swar-ui-ipc-{}-{stamp}", std::process::id()));
        assert!(fs::create_dir_all(&dir).is_ok());
        let socket = dir.join("swar.sock");
        let listener = match UnixListener::bind(&socket) {
            Ok(listener) => listener,
            Err(err) => panic!("test socket bind failed: {err}"),
        };
        let paths = SwarPaths {
            config_dir: dir.clone(),
            data_dir: dir.clone(),
            state_dir: dir.clone(),
            runtime_dir: dir.clone(),
        };
        let server = std::thread::spawn(move || {
            if let Ok((stream, _)) = listener.accept() {
                std::thread::sleep(Duration::from_millis(300));
                drop(stream);
            }
        });
        let start = Instant::now();
        let result = send_request_background(paths, ClientRequest::Status);
        assert!(start.elapsed() < Duration::from_millis(100));
        assert!(result.recv_timeout(Duration::from_secs(2)).is_ok());
        assert!(server.join().is_ok());
        let _ = fs::remove_file(socket);
        let _ = fs::remove_dir(dir);
    }
}
