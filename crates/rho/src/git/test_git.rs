//! `git` for tests that build repositories of their own.

use std::{
    path::Path,
    process::Command,
    time::{Duration, SystemTime},
};

/// Runs `git args` in `dir` with an identity and no signing, with none of
/// the machine's config, outside any repository the caller's environment
/// names, and returns its trimmed stdout; a failure fails the test.
pub(crate) fn git(dir: &Path, args: &[&str]) -> String {
    let mut command = Command::new("git");
    for name in super::LOCATION_ENV {
        command.env_remove(name);
    }
    // None of the machine's own config, such as `branch.autoSetupMerge`.
    let output = command
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=rho",
            "-c",
            "user.email=rho@example.com",
            "-c",
            "commit.gpgsign=false",
            // A commit may start it detached: a process still at work in
            // `dir` after this returns.
            "-c",
            "maintenance.auto=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Hides an edit to the tracked file `name` of `worktree` with `mark`, such as
/// `--assume-unchanged`, that everything the index records of the file still
/// fits: its size, and its times, which git takes as whole seconds, as when
/// both happen within one and the index is written again after it.
pub(crate) fn hide_edit_git_records_as_none(worktree: &Path, name: &str, mark: &str) {
    let file = worktree.join(name);
    let recorded = SystemTime::now() - Duration::from_secs(60 * 60);
    let set_time = || {
        let file = std::fs::File::options().write(true).open(&file).unwrap();
        file.set_modified(recorded).unwrap();
    };
    // Nothing sets when a file's metadata changed.
    git(worktree, &["config", "core.trustctime", "false"]);
    set_time();
    git(worktree, &["update-index", "--refresh"]);
    git(worktree, &["update-index", mark, name]);
    let mut text = std::fs::read(&file).unwrap();
    text.reverse();
    std::fs::write(&file, text).unwrap();
    set_time();
}
