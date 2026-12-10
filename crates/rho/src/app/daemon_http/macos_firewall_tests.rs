use std::path::{Path, PathBuf};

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
    let listed = parse_listed(LISTAPPS_BLOCKED).expect("the captured listing");
    assert_eq!(
        (
            listed.len(),
            listed.first().cloned(),
            listed.last().cloned(),
            parse_listed("Total number of apps = 0 \n"),
            parse_listed("1 : /usr/bin/rho \n             (Ask about incoming connections)\n"),
        ),
        (
            9,
            Some((
                PathBuf::from("/usr/local/libexec/remotepairingdeviced"),
                Listed::Allow
            )),
            Some((
                PathBuf::from("/Users/runner/work/_temp/fw/fwlisten"),
                Listed::Block
            )),
            Some(Vec::new()),
            None,
        )
    );
}

// Covers: the verdict follows what the runner measured: off lets
// connections in; on lets in only a program listed as allowed (a program
// not listed got no answer); block-all drops even an allowed program's.
// Owner: macOS firewall verdict (pure).
#[test]
fn the_verdict_follows_what_was_measured() {
    let rho = Path::new("/opt/homebrew/bin/rho");
    let listing = |setting| vec![(rho.to_path_buf(), setting)];
    let is_rho = |path: &Path| path == rho;
    let cases = [
        (GlobalState::Off, Vec::new(), Verdict::Allows),
        (GlobalState::On, listing(Listed::Allow), Verdict::Allows),
        (
            GlobalState::On,
            listing(Listed::Block),
            Verdict::BlocksProgram,
        ),
        (GlobalState::On, Vec::new(), Verdict::BlocksProgram),
        (
            GlobalState::BlockAll,
            listing(Listed::Allow),
            Verdict::BlocksAll {
                program_allowed: true,
            },
        ),
        (
            GlobalState::BlockAll,
            Vec::new(),
            Verdict::BlocksAll {
                program_allowed: false,
            },
        ),
    ];
    for (state, listed, expected) in cases {
        assert_eq!(
            verdict(state, &listed, is_rho),
            expected,
            "{state:?} {listed:?}"
        );
    }
}

// Covers: a blocked program's warning names the two commands with its path
// quoted for the shell, and a firewall that lets connections in says
// nothing.
// Owner: macOS firewall warning (pure).
#[test]
fn the_warning_names_the_commands_for_the_program() {
    let program = Path::new("/Users/me/my bin/rho");
    assert_eq!(
        (
            warning(Verdict::BlocksProgram, program),
            warning(Verdict::Allows, program)
        ),
        (
            Some(
                "the macOS firewall blocks incoming connections to /Users/me/my bin/rho, so other machines and devices reach this machine but get no answer; allow it with `sudo /usr/libexec/ApplicationFirewall/socketfilterfw --add '/Users/me/my bin/rho'` and `sudo /usr/libexec/ApplicationFirewall/socketfilterfw --unblockapp '/Users/me/my bin/rho'`. A rho update can make macOS block it again; linking or pairing checks again".to_owned()
            ),
            None
        )
    );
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
