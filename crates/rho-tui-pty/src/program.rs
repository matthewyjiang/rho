//! Programs a test puts in place and then runs.
//!
//! A child process writes them. A file this process holds open for writing
//! is inherited by any child a concurrent test forks meanwhile, until that
//! child runs its own program, and Linux refuses to run a file that is open
//! for writing (`ETXTBSY`, "Text file busy").

use std::path::Path;

/// Writes `script` to `path` and makes it executable.
#[cfg(unix)]
pub fn write_program(path: &Path, script: &str) {
    let written = std::process::Command::new("/bin/sh")
        .args(["-c", r#"printf '%s' "$1" > "$2" && chmod +x "$2""#, "sh"])
        .arg(script)
        .arg(path)
        .status()
        .unwrap();
    assert!(written.success(), "writing {}", path.display());
}

/// Copies the program at `from` to `to`.
pub fn copy_program(from: &Path, to: &Path) {
    #[cfg(unix)]
    {
        let copied = std::process::Command::new("/bin/cp")
            .args([from, to])
            .status()
            .unwrap();
        assert!(copied.success(), "copying to {}", to.display());
    }
    #[cfg(windows)]
    std::fs::copy(from, to).unwrap();
}
