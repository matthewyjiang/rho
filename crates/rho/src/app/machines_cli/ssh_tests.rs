use std::{
    fs,
    os::unix::process::ExitStatusExt,
    process::{Command, Output},
};

use pretty_assertions::assert_eq;

use super::{classify, find_rho, Asks, Remote};

const LINK: &str = "machines link --json";

fn lab(rho: Option<&str>) -> Remote<'_> {
    Remote {
        host: "lab",
        rho,
        asks: Asks::Terminal,
    }
}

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
            exited(127, "rho not found\n"),
            "couldn't find Rho on lab; pass --rho /path/to/rho or, if Rho isn't installed, run `curl -fsSL https://matthewyjiang.github.io/rho/install.sh | sh` there",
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
                "bash: warning: setlocale: LC_ALL: cannot change locale (C.UTF-8)\nerror: unrecognized subcommand 'machines'\n\nUsage: rho [OPTIONS] [COMMAND]\n\nFor more information, try '--help'.\n",
            ),
            "Rho on lab is too old to link machines; run `rho update` there",
        ),
        (
            exited(1, "Error: could not offer a link: no Tailscale or NetBird address found on lab\n"),
            "on lab: could not offer a link: no Tailscale or NetBird address found on lab",
        ),
    ];
    for (output, expected) in cases {
        assert_eq!(classify(&output).0.said(&lab(None), LINK), expected);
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
    let run = |command: &str| {
        let result = Command::new("/bin/sh")
            .args(["-c", command])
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
    assert_eq!(run(&find_rho(LINK)), (Some(127), String::new()));
    for dir in [".local/share/mise/shims", ".local/bin"] {
        let path = home.path().join(dir);
        fs::create_dir_all(&path).unwrap();
        let rho = path.join("rho");
        fs::write(&rho, "#!/bin/sh\necho \"$0 $*\"\n").unwrap();
        fs::set_permissions(&rho, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            run(&find_rho(LINK)),
            (Some(0), format!("{} machines link --json\n", rho.display()))
        );
    }
    let explicit = home.path().join("my rho");
    fs::copy(home.path().join(".local/bin/rho"), &explicit).unwrap();
    assert_eq!(
        run(&lab(Some("~/my rho")).command(LINK)),
        (
            Some(0),
            format!("{} machines link --json\n", explicit.display())
        )
    );
    assert_eq!(
        run(&lab(Some("~/missing")).command(LINK)),
        (Some(127), String::new())
    );
    symlink(explicit, bin.join("rho")).unwrap();
    assert_eq!(run(&find_rho(LINK)), (Some(127), String::new()));
}
