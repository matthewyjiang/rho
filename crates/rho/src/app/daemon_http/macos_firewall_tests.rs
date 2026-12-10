use std::{
    net::IpAddr,
    path::{Path, PathBuf},
};

use pretty_assertions::assert_eq;

use super::{parse_global_state, parse_listed, verdict, warning, GlobalState, Listed, Verdict};

// What macOS 26's `socketfilterfw --listapps` printed on GitHub's runner
// with the firewall on, after `--add` and then `--blockapp` of a listener
// built there, trailing spaces included. macOS 15 printed the same format.
const LISTAPPS_BLOCKED: &str = "Total number of apps = 9 \n\
1 : /usr/local/libexec/remotepairingdeviced \n             (Allow incoming connections)\n\
2 : /usr/libexec/remoted \n             (Allow incoming connections)\n\
3 : /usr/bin/python3 \n             (Allow incoming connections)\n\
4 : /usr/bin/ruby \n             (Allow incoming connections)\n\
5 : /usr/sbin/cupsd \n             (Allow incoming connections)\n\
6 : /usr/libexec/sharingd \n             (Allow incoming connections)\n\
7 : /usr/libexec/sshd-keygen-wrapper \n             (Allow incoming connections)\n\
8 : /usr/sbin/smbd \n             (Allow incoming connections)\n\
9 : /Users/runner/work/_temp/fw/fwlisten \n             (Block incoming connections)\n";

// Covers: each `--getglobalstate` line macOS 15 and 26 printed reads as its
// state, and a line in another format reads as none, not as off.
// Owner: macOS firewall parser (pure).
#[test]
fn global_states_read_as_printed() {
    let read: Vec<_> = [
        "Firewall is disabled. (State = 0)\n",
        "Firewall is enabled. (State = 1)\n",
        "Firewall is blocking all non-essential incoming connections. (State = 2)\n",
        "Firewall is enabled. (State = 3)\n",
        "Firewall is enabled.\n",
    ]
    .into_iter()
    .map(parse_global_state)
    .collect();
    assert_eq!(
        read,
        [
            Some(GlobalState::Off),
            Some(GlobalState::On),
            Some(GlobalState::BlockAll),
            None,
            None
        ]
    );
}

// Covers: `--listapps` reads as every listed program with its setting, the
// path without the trailing space, and a program line whose setting is not
// one measured reads as unrecognized rather than as allowed.
// Owner: macOS firewall parser (pure).
#[test]
fn listed_programs_read_with_their_setting() {
    let allowed = |path: &str| (PathBuf::from(path), Listed::Allow);
    assert_eq!(
        (
            parse_listed(LISTAPPS_BLOCKED),
            parse_listed("Total number of apps = 0 \n"),
            parse_listed("1 : /usr/bin/rho \n             (Ask about incoming connections)\n"),
        ),
        (
            Some(vec![
                allowed("/usr/local/libexec/remotepairingdeviced"),
                allowed("/usr/libexec/remoted"),
                allowed("/usr/bin/python3"),
                allowed("/usr/bin/ruby"),
                allowed("/usr/sbin/cupsd"),
                allowed("/usr/libexec/sharingd"),
                allowed("/usr/libexec/sshd-keygen-wrapper"),
                allowed("/usr/sbin/smbd"),
                (
                    PathBuf::from("/Users/runner/work/_temp/fw/fwlisten"),
                    Listed::Block
                ),
            ]),
            Some(Vec::new()),
            None,
        )
    );
}

// Covers: the verdict follows what the runner measured: off lets
// connections in; on lets in only a program listed as allowed (a program
// not listed got no answer); block-all drops even an allowed program's; and
// a bridge on loopback, which the firewall never filtered, is let in.
// Owner: macOS firewall verdict (pure).
#[test]
fn the_verdict_follows_what_was_measured() {
    let rho = Path::new("/opt/homebrew/bin/rho");
    let listing = |setting| vec![(rho.to_path_buf(), setting)];
    let is_rho = |path: &Path| path == rho;
    let overlay = IpAddr::from([100, 101, 102, 103]);
    let loopback = IpAddr::from([127, 0, 0, 1]);
    let cases = [
        (GlobalState::Off, Vec::new(), overlay, Verdict::Allows),
        (
            GlobalState::On,
            listing(Listed::Allow),
            overlay,
            Verdict::Allows,
        ),
        (
            GlobalState::On,
            listing(Listed::Block),
            overlay,
            Verdict::BlocksProgram,
        ),
        (GlobalState::On, Vec::new(), overlay, Verdict::BlocksProgram),
        (GlobalState::On, Vec::new(), loopback, Verdict::Allows),
        (GlobalState::BlockAll, Vec::new(), loopback, Verdict::Allows),
        (
            GlobalState::BlockAll,
            listing(Listed::Allow),
            overlay,
            Verdict::BlocksAll {
                program_allowed: true,
            },
        ),
        (
            GlobalState::BlockAll,
            Vec::new(),
            overlay,
            Verdict::BlocksAll {
                program_allowed: false,
            },
        ),
    ];
    for (state, listed, listen, expected) in cases {
        assert_eq!(
            verdict(state, &listed, is_rho, listen),
            expected,
            "{state:?} {listed:?} {listen}"
        );
    }
}

// Covers: each blocking verdict's warning holds the commands that fix it,
// in order, each one a person can paste as is, for a path a shell would
// split; a firewall that lets connections in says nothing.
// Owner: macOS firewall warning (pure).
#[test]
fn each_warning_names_commands_a_shell_runs_as_written() {
    let program = Path::new("/Users/me/my bin/rho");
    let socketfilterfw = |args: &[&str]| {
        ["sudo", "/usr/libexec/ApplicationFirewall/socketfilterfw"]
            .iter()
            .chain(args)
            .map(|arg| (*arg).to_owned())
            .collect::<Vec<_>>()
    };
    let add = socketfilterfw(&["--add", "/Users/me/my bin/rho"]);
    let unblock = socketfilterfw(&["--unblockapp", "/Users/me/my bin/rho"]);
    let block_all_off = socketfilterfw(&["--setblockall", "off"]);
    let cases = [
        (Verdict::Allows, None),
        (
            Verdict::BlocksProgram,
            Some(vec![add.clone(), unblock.clone()]),
        ),
        (
            Verdict::BlocksAll {
                program_allowed: true,
            },
            Some(vec![block_all_off.clone()]),
        ),
        (
            Verdict::BlocksAll {
                program_allowed: false,
            },
            Some(vec![block_all_off, add, unblock]),
        ),
    ];
    for (verdict, expected) in cases {
        let commands = warning(verdict, program).map(|warning| {
            warning
                .split('`')
                .skip(1)
                .step_by(2)
                .map(|command| shell_words::split(command).expect("a shell command"))
                .collect::<Vec<_>>()
        });
        assert_eq!(commands, expected, "{verdict:?}");
    }
}

// Covers: this Mac's firewall prints what the parser reads, so the check
// works on the macOS the tests run on, not only on the captured text.
// Owner: macOS firewall probe (macOS CI).
#[cfg(target_os = "macos")]
#[tokio::test]
async fn this_macs_firewall_reads() {
    use super::probe::socketfilterfw;

    let state = socketfilterfw("--getglobalstate")
        .await
        .expect("--getglobalstate runs");
    let listed = socketfilterfw("--listapps").await.expect("--listapps runs");
    assert_eq!(
        (
            parse_global_state(&state).is_some(),
            parse_listed(&listed).is_some()
        ),
        (true, true),
        "{state}\n{listed}"
    );
}
