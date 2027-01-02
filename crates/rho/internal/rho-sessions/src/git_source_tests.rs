use std::collections::BTreeMap;

use pretty_assertions::assert_eq;

use super::{Git, SshCommand};

// Covers: the git a daemon fetch runs has no way left to ask anyone
// anything: no terminal prompt, no askpass program from the environment or
// `core.askPass` (which also stops git falling back to `SSH_ASKPASS`), no
// ssh askpass or display, no Git Credential Manager window, and ssh in
// batch mode unless the user chose the ssh command, which is kept. The CLI's
// git is left free to prompt.
// Owner: shared git checkout.
#[test]
fn a_git_that_may_not_prompt_has_nothing_to_prompt_with() {
    let path = std::path::Path::new("/plugins/repo");
    let removed = ["GIT_ASKPASS", "SSH_ASKPASS", "DISPLAY", "WAYLAND_DISPLAY"];
    let forbidding = |ssh_command: Option<&'static str>| {
        let mut env: BTreeMap<&str, Option<&str>> =
            removed.into_iter().map(|name| (name, None)).collect();
        env.extend([
            ("GIT_TERMINAL_PROMPT", Some("0")),
            ("SSH_ASKPASS_REQUIRE", Some("never")),
            ("GCM_INTERACTIVE", Some("never")),
        ]);
        if let Some(command) = ssh_command {
            env.insert("GIT_SSH_COMMAND", Some(command));
        }
        (env, vec!["-c", "core.askPass="])
    };
    let cases = [
        (None, (BTreeMap::new(), Vec::new())),
        (
            Some(SshCommand::Default),
            forbidding(Some("ssh -o BatchMode=yes")),
        ),
        (Some(SshCommand::UserConfigured), forbidding(None)),
    ];
    for (prompts, (env, before_subcommand)) in cases {
        let git = Git {
            repo: path,
            no_hooks: path,
            prompts,
        };
        let command = git.command(&["fetch"]);
        let actual_env: BTreeMap<&str, Option<&str>> = command
            .get_envs()
            .map(|(name, value)| (name.to_str().unwrap(), value.map(|v| v.to_str().unwrap())))
            .filter(|(name, _)| !crate::git::LOCATION_ENV.contains(name))
            .collect();
        let args: Vec<&str> = command
            .get_args()
            .map(|arg| arg.to_str().unwrap())
            .collect();
        let mut expected_args = before_subcommand;
        expected_args.extend(["-c", "core.hooksPath=/plugins/repo"]);
        if cfg!(windows) {
            expected_args.extend(["-c", "core.symlinks=false"]);
        }
        expected_args.extend(["-C", "/plugins/repo", "fetch"]);
        assert_eq!((actual_env, args), (env, expected_args), "{prompts:?}");
    }
}
