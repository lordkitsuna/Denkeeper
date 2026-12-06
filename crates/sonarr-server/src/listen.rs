//! Binding the Unix socket and TCP listeners; [`SocketFile`] cleans up after.

use std::fs;
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use tokio::net::{TcpListener, UnixListener};

/// Why a listener couldn't be bound.
#[derive(Debug, thiserror::Error)]
pub enum ListenError {
    /// Something other than a socket is at the socket path.
    #[error("{0} exists and is not a socket; refusing to replace it")]
    NotASocket(PathBuf),
    /// Another process answers on the socket.
    #[error("{0} is in use by a running process")]
    SocketInUse(PathBuf),
    /// The operating system refused.
    #[error("cannot bind {what}: {source}")]
    Io {
        /// What was being bound or changed.
        what: String,
        /// The error it returned.
        source: io::Error,
    },
}

fn io_error(what: String) -> impl FnOnce(io::Error) -> ListenError {
    move |source| ListenError::Io { what, source }
}

/// Removes the socket file when dropped, so a clean exit leaves nothing behind.
/// Only created for a socket this process bound.
#[derive(Debug)]
pub struct SocketFile {
    path: PathBuf,
}

impl SocketFile {
    /// Where the socket file is.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for SocketFile {
    fn drop(&mut self) {
        match fs::remove_file(&self.path) {
            Ok(()) => tracing::debug!(path = %self.path.display(), "removed socket file"),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                tracing::warn!(path = %self.path.display(), %error, "could not remove socket file");
            }
        }
    }
}

/// A bound Unix socket and the guard that removes its file.
#[derive(Debug)]
pub struct UnixBinding {
    /// The listener to serve on.
    pub listener: UnixListener,
    /// Removes the socket file when dropped; keep it until serving stops.
    pub file: SocketFile,
}

/// Binds a Unix socket at `path` with file mode `mode`.
///
/// A socket file left behind by a crash is removed first, but only when nothing
/// answers on it; a live socket means another instance is running, and anything
/// that is not a socket is left alone.
///
/// Must be called inside a tokio runtime.
pub fn bind_unix(path: &Path, mode: u32) -> Result<UnixBinding, ListenError> {
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};

    match fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.file_type().is_socket() => {
            return Err(ListenError::NotASocket(path.to_path_buf()));
        }
        Ok(_) => match std::os::unix::net::UnixStream::connect(path) {
            Ok(_) => return Err(ListenError::SocketInUse(path.to_path_buf())),
            Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => {
                tracing::info!(path = %path.display(), "removing stale socket file");
                fs::remove_file(path)
                    .map_err(io_error(format!("stale socket {}", path.display())))?;
            }
            Err(error) => {
                return Err(io_error(format!("socket {}", path.display()))(error));
            }
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(io_error(format!("socket {}", path.display()))(error)),
    }

    let listener =
        UnixListener::bind(path).map_err(io_error(format!("socket {}", path.display())))?;
    let file = SocketFile {
        path: path.to_path_buf(),
    };
    // Until this runs the socket has umask permissions, which are never wider
    // than needed for connecting (connect needs write access), so the short
    // window is not a hole.
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .map_err(io_error(format!("permissions on {}", path.display())))?;
    Ok(UnixBinding { listener, file })
}

/// Binds the TCP fallback listener.
pub async fn bind_tcp(address: SocketAddr) -> Result<TcpListener, ListenError> {
    TcpListener::bind(address)
        .await
        .map_err(io_error(format!("tcp {address}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn binds_with_mode_and_removes_file_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sock");
        let UnixBinding { listener, file } = bind_unix(&path, 0o600).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "socket mode should be 0600, got {mode:o}");
        drop(listener);
        drop(file);
        assert!(!path.exists(), "socket file should be removed on drop");
    }

    #[tokio::test]
    async fn stale_socket_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sock");
        // A bound-then-dropped std listener leaves a socket file nobody answers on.
        drop(std::os::unix::net::UnixListener::bind(&path).unwrap());
        assert!(path.exists());
        let _binding = bind_unix(&path, 0o660).unwrap();
    }

    #[tokio::test]
    async fn live_socket_is_not_stolen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sock");
        let _other = std::os::unix::net::UnixListener::bind(&path).unwrap();
        assert!(matches!(
            bind_unix(&path, 0o660),
            Err(ListenError::SocketInUse(_))
        ));
        assert!(path.exists());
    }

    #[tokio::test]
    async fn regular_file_is_never_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sock");
        fs::write(&path, b"keep me").unwrap();
        assert!(matches!(
            bind_unix(&path, 0o660),
            Err(ListenError::NotASocket(_))
        ));
        assert_eq!(fs::read(&path).unwrap(), b"keep me");
    }
}
