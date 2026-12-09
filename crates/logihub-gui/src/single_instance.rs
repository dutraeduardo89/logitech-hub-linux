//! Native Unix-socket single-instance guard for `logihub-gui`.
//!
//! Binds a `0600` Unix domain socket in `$XDG_RUNTIME_DIR` so secondary GUI
//! launches signal the active window to focus and exit immediately without
//! spawning a second WebKitGTK process.

use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

/// Returns the default GUI single-instance socket path
/// (`$XDG_RUNTIME_DIR/logitech-hub-linux-gui.sock`).
pub fn default_gui_socket_path() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR")
        && !xdg.is_empty()
    {
        return PathBuf::from(xdg).join("logitech-hub-linux-gui.sock");
    }
    PathBuf::from("/tmp/logitech-hub-linux-gui.sock")
}

/// Holds the active single-instance Unix socket and removes it on drop.
#[derive(Debug)]
pub struct SingleInstanceGuard {
    listener: UnixListener,
    socket_path: PathBuf,
}

/// Outcome of attempting to acquire the GUI single-instance lock.
#[derive(Debug)]
pub enum AcquireOutcome {
    /// This process is the primary GUI instance.
    Primary(SingleInstanceGuard),
    /// An active GUI instance was notified to focus; this process should exit.
    SecondaryNotified,
}

impl SingleInstanceGuard {
    /// Clones the underlying [`UnixListener`] for the background focus thread.
    pub fn try_clone_listener(&self) -> io::Result<UnixListener> {
        self.listener.try_clone()
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.socket_path);
    }
}

fn bind_with_0600(socket_path: &Path) -> io::Result<SingleInstanceGuard> {
    let listener = UnixListener::bind(socket_path)?;
    let mut perms = fs::metadata(socket_path)?.permissions();
    perms.set_mode(0o600);
    fs::set_permissions(socket_path, perms)?;
    Ok(SingleInstanceGuard {
        listener,
        socket_path: socket_path.to_path_buf(),
    })
}

/// Acquires the single-instance socket or signals the running instance to focus.
///
/// If a stale socket file remains from an abrupt crash, it is removed and
/// rebound cleanly.
pub fn acquire(socket_path: &Path) -> io::Result<AcquireOutcome> {
    if let Some(parent) = socket_path.parent() {
        fs::create_dir_all(parent)?;
    }

    match bind_with_0600(socket_path) {
        Ok(guard) => Ok(AcquireOutcome::Primary(guard)),
        Err(err) if err.kind() == io::ErrorKind::AddrInUse => {
            match UnixStream::connect(socket_path) {
                Ok(mut stream) => {
                    stream.set_write_timeout(Some(Duration::from_millis(200)))?;
                    stream.write_all(b"FOCUS\n")?;
                    stream.flush()?;
                    Ok(AcquireOutcome::SecondaryNotified)
                }
                Err(conn_err)
                    if matches!(
                        conn_err.kind(),
                        io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
                    ) =>
                {
                    let _ = fs::remove_file(socket_path);
                    Ok(AcquireOutcome::Primary(bind_with_0600(socket_path)?))
                }
                Err(conn_err) => Err(conn_err),
            }
        }
        Err(err) => Err(err),
    }
}

/// Listens on `listener` in a background thread and invokes `on_focus` on `FOCUS`.
pub fn spawn_focus_listener<F>(listener: UnixListener, on_focus: F)
where
    F: Fn() + Send + 'static,
{
    thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            if stream
                .set_read_timeout(Some(Duration::from_millis(200)))
                .is_err()
            {
                continue;
            }
            let mut buf = [0u8; 32];
            if let Ok(n) = stream.read(&mut buf)
                && n > 0
            {
                let msg = &buf[..n];
                if msg.trim_ascii() == b"FOCUS" || msg.starts_with(b"FOCUS") {
                    on_focus();
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;

    fn unique_socket_path() -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let pid = std::process::id();
        let count = COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("logihub-gui-test-{pid}-{count}.sock"))
    }

    struct CleanupPath(PathBuf);

    impl Drop for CleanupPath {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    #[test]
    fn acquires_primary_with_0600_permissions() {
        let path = unique_socket_path();
        let _cleanup = CleanupPath(path.clone());

        match acquire(&path).expect("acquire failed") {
            AcquireOutcome::Primary(guard) => {
                assert!(path.exists(), "socket file should exist");
                let mode = fs::metadata(&path)
                    .expect("metadata failed")
                    .permissions()
                    .mode()
                    & 0o777;
                assert_eq!(mode, 0o600, "permissions should be 0o600, got {mode:o}");
                drop(guard);
            }
            AcquireOutcome::SecondaryNotified => panic!("expected Primary"),
        }
    }

    #[test]
    fn detects_active_instance_and_triggers_focus_callback() {
        let path = unique_socket_path();
        let _cleanup = CleanupPath(path.clone());

        let guard = match acquire(&path).expect("first acquire failed") {
            AcquireOutcome::Primary(g) => g,
            AcquireOutcome::SecondaryNotified => panic!("expected Primary"),
        };

        let listener = guard.try_clone_listener().expect("clone listener failed");
        let (tx, rx) = mpsc::channel();
        spawn_focus_listener(listener, move || {
            let _ = tx.send(());
        });

        match acquire(&path).expect("second acquire failed") {
            AcquireOutcome::SecondaryNotified => {}
            AcquireOutcome::Primary(_) => panic!("expected SecondaryNotified"),
        }

        rx.recv_timeout(Duration::from_secs(1))
            .expect("focus callback should have fired");
        drop(guard);
    }

    #[test]
    fn cleans_up_stale_socket_and_acquires_primary() {
        let path = unique_socket_path();
        let _cleanup = CleanupPath(path.clone());

        let stale_listener = UnixListener::bind(&path).expect("bind stale listener");
        drop(stale_listener);
        assert!(path.exists(), "stale socket file should exist");

        match acquire(&path).expect("acquire after stale socket failed") {
            AcquireOutcome::Primary(guard) => {
                let mode = fs::metadata(&path)
                    .expect("metadata failed")
                    .permissions()
                    .mode()
                    & 0o777;
                assert_eq!(mode, 0o600, "permissions should be 0o600, got {mode:o}");
                drop(guard);
            }
            AcquireOutcome::SecondaryNotified => panic!("expected Primary after stale cleanup"),
        }
    }

    #[test]
    fn releases_socket_on_drop_and_allows_reacquire() {
        let path = unique_socket_path();
        let _cleanup = CleanupPath(path.clone());

        let guard = match acquire(&path).expect("first acquire failed") {
            AcquireOutcome::Primary(g) => g,
            AcquireOutcome::SecondaryNotified => panic!("expected Primary"),
        };
        assert!(path.exists(), "socket should exist while guard alive");
        drop(guard);

        assert!(!path.exists(), "socket file should be removed after drop");

        match acquire(&path).expect("reacquire failed") {
            AcquireOutcome::Primary(_) => {}
            AcquireOutcome::SecondaryNotified => panic!("expected Primary on reacquire"),
        }
    }
}
