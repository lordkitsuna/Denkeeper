//! Dry run's two processes (D178). Landlock can't be lifted, not even
//! by `exec`, so a sandboxed server can't restart into a normal one
//! itself. While dry run mode is chosen, the process started stays
//! outside the sandbox and only supervises: it starts this program again
//! from a sandboxed thread, passes on SIGTERM and SIGINT, and ends as its
//! child ends. A child that restarts exits with [`RESTART_EXIT_CODE`];
//! the supervisor then starts over with `exec` (D59), outside the
//! sandbox, and reads the setting again.

use std::ffi::OsString;
use std::io;
use std::process::Child;
use std::process::ExitStatus;

use crate::dry_run::Enforcement;
use crate::write_sandbox::WritableFolders;

/// Set in the sandboxed child's environment: the sandbox it runs in, as
/// [`Enforcement::to_env`] writes it.
pub const SANDBOX_VARIABLE: &str = "DENKEEPER_DRY_RUN_SANDBOX";

/// Set beside [`SANDBOX_VARIABLE`]: the supervisor's process id. The
/// sandbox counts only in that process's child, so a variable left in a
/// service's environment doesn't pass for one.
pub const SUPERVISOR_VARIABLE: &str = "DENKEEPER_DRY_RUN_SUPERVISOR";

/// A sandboxed child's exit code asking its supervisor to restart.
/// `EX_TEMPFAIL`.
pub const RESTART_EXIT_CODE: u8 = 75;

/// How the sandboxed child ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Supervised {
    Stopped,
    /// It asked for a restart.
    Restart,
    /// It failed with this exit code (1 when a signal ended it).
    Failed(u8),
}

/// The sandbox this process was started in by a supervisor; `None`
/// outside one, and when the variables don't name this process's parent.
#[must_use]
pub fn sandboxed() -> Option<Enforcement> {
    let parent = rustix::process::Pid::as_raw(rustix::process::getppid());
    let supervisor: i32 = std::env::var(SUPERVISOR_VARIABLE).ok()?.parse().ok()?;
    if supervisor != parent {
        return None;
    }
    std::env::var(SANDBOX_VARIABLE)
        .ok()
        .map(|text| Enforcement::from_env(&text))
}

/// This program, to start again. After an upgrade replaced the binary,
/// `/proc/self/exe` names the deleted file; the name it was started by
/// finds the new one.
#[must_use]
pub fn own_program() -> OsString {
    std::env::current_exe()
        .ok()
        .filter(|path| path.exists())
        .map(OsString::from)
        .or_else(|| std::env::args_os().next())
        .unwrap_or_else(|| "denkeeper".into())
}

/// Runs this program again, with the same arguments, in a sandbox that
/// lets it write only to `writable`, and waits for it.
///
/// # Errors
/// When the child can't be started or waited for.
pub fn supervise(writable: &WritableFolders) -> io::Result<Supervised> {
    // The child can't remove a socket (D178): one left by the last child,
    // or a crash, goes here.
    if let Some(path) = &writable.socket_path {
        remove_stale_socket(path);
    }
    let socket_path = writable.socket_path.clone();
    // Made here, outside the sandbox, for the restricted thread to fail
    // to write in (step 22a); removed once the child has started.
    let probe = match crate::write_sandbox::ProbeFolder::make(writable) {
        Ok(probe) => Some(probe),
        Err(error) => {
            eprintln!(
                "Denkeeper: the dry run's sandbox can't be test-written ({error}); going by \
                 the kernel's answer"
            );
            None
        }
    };
    let probe_path = probe.as_ref().map(|probe| probe.path().to_path_buf());
    let writable = writable.clone();
    // The sandbox is per thread: this one is restricted, starts the
    // child (which inherits it) and ends; the supervisor isn't.
    let child = std::thread::spawn(move || {
        let enforcement = crate::write_sandbox::restrict_writes(&writable);
        let enforcement = match &probe_path {
            Some(path) => crate::write_sandbox::prove(enforcement, path),
            None => enforcement,
        };
        std::process::Command::new(own_program())
            .args(std::env::args_os().skip(1))
            .env(SANDBOX_VARIABLE, enforcement.to_env())
            .env(SUPERVISOR_VARIABLE, std::process::id().to_string())
            .spawn()
    })
    .join()
    .map_err(|_| io::Error::other("the sandboxed thread panicked"))??;
    drop(probe);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let status = runtime.block_on(wait_passing_signals(child))?;
    if let Some(path) = &socket_path {
        remove_stale_socket(path);
    }
    Ok(match status.code() {
        Some(0) => Supervised::Stopped,
        Some(code) if code == i32::from(RESTART_EXIT_CODE) => Supervised::Restart,
        Some(code) => Supervised::Failed(u8::try_from(code).unwrap_or(1)),
        None => Supervised::Failed(1),
    })
}

/// Removes the socket at `path` when it is one and nothing listens on it,
/// as `listen::bind_unix` does.
fn remove_stale_socket(path: &std::path::Path) {
    use std::os::unix::fs::FileTypeExt;

    let is_socket =
        std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_socket());
    if is_socket
        && std::os::unix::net::UnixStream::connect(path).is_err()
        && let Err(error) = std::fs::remove_file(path)
    {
        eprintln!(
            "Denkeeper: removing the stale socket {} failed: {error}",
            path.display()
        );
    }
}

/// Waits for `child`, passing it SIGTERM and SIGINT.
async fn wait_passing_signals(mut child: Child) -> io::Result<ExitStatus> {
    use rustix::process::Pid;
    use rustix::process::Signal;
    use tokio::signal::unix::SignalKind;

    let pid = i32::try_from(child.id())
        .ok()
        .and_then(Pid::from_raw)
        .ok_or_else(|| io::Error::other("the child has no process id"))?;
    let mut terminate = tokio::signal::unix::signal(SignalKind::terminate())?;
    let mut interrupt = tokio::signal::unix::signal(SignalKind::interrupt())?;
    let mut waiting = tokio::task::spawn_blocking(move || child.wait());
    loop {
        let signal = tokio::select! {
            waited = &mut waiting => return waited.map_err(io::Error::other)?,
            _ = terminate.recv() => Signal::TERM,
            _ = interrupt.recv() => Signal::INT,
        };
        if let Err(error) = rustix::process::kill_process(pid, signal) {
            eprintln!("Denkeeper: passing a signal to the dry run's server failed: {error}");
        }
    }
}
