use pretty_assertions::assert_eq;

use super::WorktreeCommand;

// Covers: `git.worktree_command` names its program as a forge adapter's
// is, never relative to a working directory a repository could supply, and
// saves as it loads.
// Owner: worktree command config.
#[test]
fn a_worktree_commands_program_is_never_relative() {
    // Windows reads a path as absolute only with its drive.
    const ABSOLUTE: &str = if cfg!(windows) {
        r"C:\bin\make-worktree"
    } else {
        "/opt/bin/make-worktree"
    };
    let cases: [(&[&str], bool); 6] = [
        (&[], false),
        (&["bin/make-worktree"], false),
        (&["./make-worktree"], false),
        (&["make-worktree", "--for", "rho"], true),
        (&["~/bin/make-worktree"], true),
        (&[ABSOLUTE], true),
    ];
    for (words, takes) in cases {
        let words: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
        let saved = WorktreeCommand::try_from(words.clone()).map(Vec::from);
        assert_eq!(saved.ok(), takes.then_some(words.clone()), "{words:?}");
    }
}

/// Commands that are shell scripts, which only Unix runs as they are.
#[cfg(unix)]
mod scripts {
    use std::path::{Path, PathBuf};

    use pretty_assertions::assert_eq;
    use tempfile::TempDir;

    use super::WorktreeCommand;
    use crate::{
        git::test_git::git,
        session_environment::Ambient,
        worktree::{make, Maker, WorktreeError},
    };

    /// What a session gets from a worktree command, or whether it is refused.
    #[derive(Debug, PartialEq, Eq)]
    enum Outcome {
        /// Its branch, and its directory from the folder.
        Made { branch: String, cwd: PathBuf },
        /// Refused, saying this when the row says what.
        Refused(Option<String>),
    }

    /// The script's start: it reads the request into `$workspace`, `$name`
    /// and `$path`.
    const READ_REQUEST: &str = r#"#!/bin/sh
read -r request
field() { printf '%s' "$request" | sed -n "s/.*\"$1\":\"\([^\"]*\)\".*/\1/p"; }
workspace=$(field workspace); name=$(field name); path=$(field path)
answer() { printf '{"path":"%s","cwd":"%s","repos":[%s]}' "$1" "$2" "$3"; }
"#;

    // Covers: a session works in what the command made only once it checks
    // out: the folder asked for, a directory in it, and git worktrees on a
    // branch there, the session taking the branch of the one its directory is
    // in; anything else, or a command that fails, is refused, saying the
    // command's own last line of stderr.
    // Owner: worktree command.
    #[tokio::test]
    async fn a_worktree_commands_answer_is_checked() {
        let home = TempDir::new().unwrap();
        let workspace = crate::paths::canonicalize(home.path()).unwrap().join("ws");
        for repository in ["a", "b"] {
            let repository = workspace.join(repository);
            std::fs::create_dir_all(&repository).unwrap();
            git(&repository, &["init", "--quiet", "--initial-branch=main"]);
            git(
                &repository,
                &["commit", "--quiet", "--allow-empty", "-m", "base"],
            );
        }
        let add_a = r#"git -C "$workspace/a" worktree add -q -b "rho/$name" "$path""#;
        let both = r#"mkdir "$path" &&
    git -C "$workspace/a" worktree add -q -b "a/$name" "$path/a" &&
    git -C "$workspace/b" worktree add -q -b "b/$name" "$path/b""#;
        let made = |branch: &str, cwd: &str| Outcome::Made {
            branch: branch.to_owned(),
            cwd: PathBuf::from(cwd),
        };
        let rows: [(&str, String, Outcome); 8] = [
            (
                "one worktree is the folder",
                format!(r#"{add_a} && answer "$path" "$path" "\"$path\"""#),
                made("rho/", ""),
            ),
            (
                "the directory's repository gives the branch",
                format!(r#"{both} && answer "$path" "$path/b" "\"$path/a\",\"$path/b\"""#),
                made("b/", "b"),
            ),
            (
                "another folder",
                format!(r#"{add_a} && mkdir "$path-2" && answer "$path-2" "$path" "\"$path\"""#),
                Outcome::Refused(None),
            ),
            (
                "a directory outside the folder",
                format!(r#"{add_a} && answer "$path" "$workspace" "\"$path\"""#),
                Outcome::Refused(None),
            ),
            (
                "a relative directory",
                format!(r#"{add_a} && answer "$path" "." "\"$path\"""#),
                Outcome::Refused(None),
            ),
            (
                "no git worktree",
                r#"mkdir "$path" && answer "$path" "$path" "\"$path\"""#.to_owned(),
                Outcome::Refused(None),
            ),
            (
                "no repository listed",
                format!(r#"{add_a} && answer "$path" "$path" """#),
                Outcome::Refused(None),
            ),
            (
                "a failure",
                "echo checking >&2; echo 'no workspace like that' >&2; exit 3".to_owned(),
                Outcome::Refused(Some("no workspace like that".to_owned())),
            ),
        ];
        let path = std::env::var("PATH").unwrap();
        let environment =
            Ambient::client(&[("PATH", &path), ("HOME", &home.path().to_string_lossy())]);
        for (index, (row, script, expected)) in rows.into_iter().enumerate() {
            let program = home.path().join(format!("make-worktree-{index}"));
            write_script(&program, &format!("{READ_REQUEST}{script}\n"));
            let command = WorktreeCommand::try_from(vec![program.to_string_lossy().into_owned()]);
            let maker = Maker::Command(command.unwrap(), environment.clone());
            let root = home.path().join(format!("worktrees-{index}"));

            let outcome = match make(&root, &workspace, &maker).await {
                Ok(added) => {
                    let folder = &added.worktree.path;
                    let name = folder.file_name().unwrap().to_string_lossy().into_owned();
                    assert_eq!(
                        (folder.parent(), added.worktree.origin.as_path()),
                        (
                            Some(crate::paths::canonicalize(&root).unwrap().as_path()),
                            workspace.as_path()
                        ),
                        "{row}"
                    );
                    Outcome::Made {
                        branch: added.worktree.branch.replace(&name, ""),
                        cwd: added.cwd.strip_prefix(folder).unwrap().to_path_buf(),
                    }
                }
                Err(WorktreeError::Command { detail, .. }) => Outcome::Refused(
                    matches!(expected, Outcome::Refused(Some(_))).then_some(detail),
                ),
                Err(error) => panic!("{row}: {error}"),
            };
            assert_eq!(outcome, expected, "{row}");
        }
    }

    fn write_script(path: &Path, text: &str) {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::write(path, text).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}
