use std::{
    fs,
    os::unix::process::ExitStatusExt,
    process::{Command, Output},
};

use pretty_assertions::assert_eq;

use super::{remote_command, ssh_failure};

fn exited(code: i32, stderr: &str) -> Output {
    Output {
        status: std::process::ExitStatus::from_raw(code << 8),
        stdout: Vec::new(),
        stderr: stderr.as_bytes().to_vec(),
    }
}

// Covers: ssh failure, absent rho, outdated rho and a refusal from rho
// each call for a different next step.
// Owner: the machines CLI's ssh link.
#[test]
fn a_failed_ssh_link_says_which_side_failed_and_what_to_do() {
    let cases = [
        (
            exited(127, "bash: line 1: rho: command not found\n"),
            "Rho isn't installed on lab; run `curl -fsSL https://matthewyjiang.github.io/rho/install.sh | sh` there, then try again",
        ),
        (
            exited(255, "ssh: connect to host lab port 22: Connection timed out\n"),
            "can't reach lab; check that it's awake and online",
        ),
        (
            exited(255, "ssh: connect to host lab port 22: Connection refused\n"),
            "ssh to lab failed: ssh: connect to host lab port 22: Connection refused",
        ),
        (
            exited(
                2,
                "error: unrecognized subcommand 'machines'\n\nUsage: rho [OPTIONS] [COMMAND]\n\nFor more information, try '--help'.\n",
            ),
            "Rho on lab is too old to link machines; run `rho update` there",
        ),
        (
            exited(1, "Error: could not offer a link: no Tailscale or NetBird address found on lab\n"),
            "on lab: could not offer a link: no Tailscale or NetBird address found on lab",
        ),
    ];
    for (output, expected) in cases {
        assert_eq!(ssh_failure("lab", None, &output), expected);
    }
}

// Covers: ssh's short PATH hides installed copies, but an explicit --rho
// (even a missing one) must never run another copy.
// Owner: the machines CLI's remote shell command.
#[test]
fn the_far_shell_finds_rho_unless_given_a_path() {
    use std::os::unix::fs::{symlink, PermissionsExt as _};

    let home = tempfile::tempdir().unwrap();
    let bin = home.path().join("bin");
    fs::create_dir(&bin).unwrap();
    symlink("/bin/sh", bin.join("sh")).unwrap();
    let run = |rho| {
        let result = Command::new("/bin/sh")
            .args(["-c", &remote_command(rho)])
            .env_clear()
            .env("HOME", home.path())
            .env("PATH", &bin)
            .output()
            .unwrap();
        (
            result.status.code(),
            String::from_utf8(result.stdout).unwrap(),
        )
    };
    assert_eq!(run(None), (Some(127), String::new()));
    for dir in [".local/share/mise/shims", ".local/bin", "bin"] {
        let path = home.path().join(dir);
        fs::create_dir_all(&path).unwrap();
        let rho = path.join("rho");
        fs::write(&rho, "#!/bin/sh\necho \"$0 $*\"\n").unwrap();
        fs::set_permissions(&rho, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            run(None),
            (Some(0), format!("{} machines link --json\n", rho.display()))
        );
    }
    symlink("/bin/echo", home.path().join("my rho")).unwrap();
    assert_eq!(
        run(Some("~/my rho")),
        (Some(0), "machines link --json\n".to_owned())
    );
    assert_eq!(run(Some("~/missing")), (Some(127), String::new()));
}
