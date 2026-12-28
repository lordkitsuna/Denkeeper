//! Stand-in programs for the unit tests: the scripts they run in place of
//! PostgreSQL's tools or a user's import script. The same as
//! `denkeeper-test-support`'s, which depends on this crate, so its tests
//! can't use it.

use std::path::Path;
use std::process::{Command, Stdio};

/// Writes `contents` (the whole script, its `#!` line included) to `path`
/// and makes it executable. A child process writes it: a file this
/// process held open for writing could be inherited by another test's
/// fork, and running it would then fail as busy (ETXTBSY).
///
/// # Panics
/// When `sh` can't write the file or it can't be made executable.
pub(crate) fn stand_in_program(path: &Path, contents: &str) {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;

    let mut writer = Command::new("sh")
        .arg("-c")
        .arg("cat > \"$1\"")
        .arg("sh")
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .expect("sh runs");
    writer
        .stdin
        .take()
        .expect("its input is piped")
        .write_all(contents.as_bytes())
        .expect("the stand-in is written");
    let status = writer.wait().expect("sh finishes");
    assert!(
        status.success(),
        "the stand-in {} is written: {status}",
        path.display()
    );
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
        .expect("the stand-in is made executable");
}
