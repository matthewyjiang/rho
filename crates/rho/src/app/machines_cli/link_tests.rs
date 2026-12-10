use std::{os::unix::process::ExitStatusExt, process::Output};

use pretty_assertions::assert_eq;

use super::{remote_program, ssh_failure};

fn exited(code: i32, stderr: &str) -> Output {
    Output {
        status: std::process::ExitStatus::from_raw(code << 8),
        stdout: Vec::new(),
        stderr: stderr.as_bytes().to_vec(),
    }
}

// Covers: a failed `ssh HOST rho machines link --json` says which of its
// failures it was, so a person knows what to do: no rho on the far PATH,
// ssh itself failing, naming its connect budget when it ran out, a rho
// there too old to link machines, or rho there refusing, in its own words.
// Owner: the machines CLI's ssh link.
#[test]
fn a_failed_ssh_link_says_which_side_failed_and_what_to_do() {
    let cases = [
        (
            exited(127, "bash: line 1: rho: command not found\n"),
            "no `rho` on lab's PATH over ssh; pass its full path there, such as --rho ~/.local/bin/rho",
        ),
        (
            exited(255, "ssh: connect to host lab port 22: Connection timed out\n"),
            "ssh to lab failed: ssh: connect to host lab port 22: Connection timed out (CONNECT_TIMEOUT 10s, as ssh's ConnectTimeout)",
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
            "the rho on lab can't link machines; update Rho on lab",
        ),
        (
            exited(1, "Error: could not offer a link: no Tailscale or NetBird address found on lab\n"),
            "on lab: could not offer a link: no Tailscale or NetBird address found on lab",
        ),
    ];
    let said: Vec<String> = cases
        .iter()
        .map(|(output, _)| ssh_failure("lab", "rho", output))
        .collect();
    let expected: Vec<String> = cases.iter().map(|(_, want)| (*want).to_owned()).collect();
    assert_eq!(said, expected);
}

// Covers: the far shell expands a `--rho` under `~/` to its own home, and
// runs any other path exactly as given, however it is spelled.
// Owner: the machines CLI's ssh link.
#[test]
fn the_far_rho_keeps_its_home_and_is_quoted() {
    assert_eq!(
        [
            remote_program("rho"),
            remote_program("~/.local/bin/rho"),
            remote_program("/opt/my rho/rho"),
        ],
        [
            "rho".to_owned(),
            "~/.local/bin/rho".to_owned(),
            "'/opt/my rho/rho'".to_owned(),
        ]
    );
}
