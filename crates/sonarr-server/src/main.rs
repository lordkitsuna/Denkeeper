//! sonarr-rs entry point.
//!
//! Placeholder until the server shell (PLAN.md step 1) lands: it only reports
//! its version so the workspace, lints and CI have something real to build.

fn version_line() -> String {
    format!("sonarr-rs {}", env!("CARGO_PKG_VERSION"))
}

fn main() {
    println!("{}", version_line());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_line_names_the_binary_and_version() {
        assert_eq!(
            version_line(),
            format!("sonarr-rs {}", env!("CARGO_PKG_VERSION"))
        );
    }
}
