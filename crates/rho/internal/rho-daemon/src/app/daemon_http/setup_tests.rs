use std::net::{Ipv4Addr, SocketAddr};

use pretty_assertions::assert_eq;

use super::{plan, Listen, Plan};
#[cfg(unix)]
use super::{setup_service, state_of, Path, ServiceFiles, ServiceManager};
use crate::app::daemon_http::setup_overlay::Overlay;
#[cfg(unix)]
use crate::app::daemon_http::setup_service::tests::spec;

#[derive(Debug)]
struct Inputs {
    http: Option<SocketAddr>,
    url: Option<String>,
    allow_host: Vec<String>,
}

fn args(http: Option<&str>, url: Option<&str>, allow_host: &[&str]) -> Inputs {
    Inputs {
        http: http.map(|http| http.parse().expect("an address")),
        url: url.map(str::to_owned),
        allow_host: allow_host.iter().map(|host| (*host).to_owned()).collect(),
    }
}

fn tailnet() -> Result<Overlay, String> {
    Ok(Overlay {
        ip: Ipv4Addr::new(100, 101, 102, 103),
        fqdn: Some("devbox.tail1234.ts.net".to_owned()),
    })
}

/// What setup plans for `args` where finding the overlay gives `overlay`,
/// which is asked only when the flags want it.
fn plan_of(
    args: &Inputs,
    overlay: impl FnOnce() -> Result<Overlay, String>,
) -> anyhow::Result<Plan> {
    let listen = Listen::of(args.http, args.url.as_deref())?;
    let overlay = listen.wants_overlay().then(overlay);
    plan(listen, overlay, &args.allow_host)
}

fn expected(listen: &str, hosts: &[&str], url: &str) -> Plan {
    Plan {
        listen: listen.parse::<SocketAddr>().expect("an address"),
        allow_hosts: hosts.iter().map(|host| (*host).to_owned()).collect(),
        allow_origins: Vec::new(),
        url: url.parse().expect("a bridge URL"),
    }
}

// Covers: where setup has the bridge listen, which Host names it allows, and
// the address it pairs: the overlay's by default with its MagicDNS names,
// `--http` as given (with the names only on the overlay's own address), and
// `--url` through a TLS proxy on loopback.
// Owner: bridge setup plan (pure).
#[test]
fn setup_plans_the_address_hosts_and_pairing_url() {
    let cases = [
        (
            args(None, None, &[]),
            expected(
                "100.101.102.103:8766",
                &["devbox.tail1234.ts.net", "devbox"],
                "ws://100.101.102.103:8766/ws",
            ),
        ),
        (
            args(None, None, &["devbox", "rho.example.com:443"]),
            expected(
                "100.101.102.103:8766",
                &["devbox.tail1234.ts.net", "devbox", "rho.example.com:443"],
                "ws://100.101.102.103:8766/ws",
            ),
        ),
        (
            args(Some("100.101.102.103:9000"), None, &[]),
            expected(
                "100.101.102.103:9000",
                &["devbox.tail1234.ts.net", "devbox"],
                "ws://100.101.102.103:9000/ws",
            ),
        ),
        (
            args(Some("192.168.1.20:8766"), None, &[]),
            expected("192.168.1.20:8766", &[], "ws://192.168.1.20:8766/ws"),
        ),
        (
            args(Some("[fd00::20]:8766"), None, &[]),
            expected("[fd00::20]:8766", &[], "ws://[fd00::20]:8766/ws"),
        ),
        (
            args(None, Some("wss://devbox.example.com/rho/ws"), &[]),
            expected(
                "127.0.0.1:8766",
                &["devbox.example.com"],
                "wss://devbox.example.com/rho/ws",
            ),
        ),
        (
            args(
                Some("127.0.0.1:9100"),
                Some("wss://devbox.example.com"),
                &[],
            ),
            expected(
                "127.0.0.1:9100",
                &["devbox.example.com"],
                "wss://devbox.example.com/ws",
            ),
        ),
    ];
    for (args, expected) in cases {
        assert_eq!(
            plan_of(&args, tailnet).expect("a plan"),
            expected,
            "{args:?}"
        );
    }
}

// Covers: setup refuses, before installing anything, a bridge whose token
// would cross the internet in the clear (a public bind, a ws:// proxy
// address), a proxy that could not reach a non-loopback bind, a machine with
// no overlay and no address given, and a Host the bridge would refuse to
// start with.
// Owner: bridge setup plan (pure).
#[test]
fn setup_refuses_plans_that_would_leak_the_token_or_not_start() {
    let no_overlay = || Err("Tailscale: not installed; NetBird: not installed".to_owned());
    let cases = [
        args(Some("203.0.113.7:8766"), None, &[]),
        args(Some("0.0.0.0:8766"), None, &[]),
        args(None, Some("ws://devbox.example.com/ws"), &[]),
        args(None, Some("https://devbox.example.com/ws"), &[]),
        args(
            Some("192.168.1.20:8766"),
            Some("wss://devbox.example.com"),
            &[],
        ),
        args(None, None, &[]),
        args(Some("192.168.1.20:8766"), None, &["not a host"]),
    ];
    for args in cases {
        assert!(plan_of(&args, no_overlay).is_err(), "{args:?}");
    }
}

// Covers: a bridge service saved by hand, as `docs/daemon.md` shows, keeps
// its own settings (a provider key, a proxy's bind): setup refuses to
// replace it, before it stops it or asks the service manager anything.
// Owner: bridge setup install.
#[tokio::test]
async fn setup_leaves_a_service_saved_by_hand_alone() {
    let home = tempfile::tempdir().expect("a home");
    let service = rho_daemon_link::daemon::ServiceFiles::daemon_http(
        rho_daemon_link::daemon::ServiceManager::Systemd,
        home.path(),
        None,
    );
    let by_hand = "[Service]\nExecStart=/usr/bin/rho daemon serve --http 127.0.0.1:8766\nEnvironment=OPENAI_API_KEY=sk-mine\n";
    std::fs::create_dir_all(service.definition.parent().expect("a directory")).expect("mkdir");
    std::fs::write(&service.definition, by_hand).expect("a unit");

    let plan = expected("127.0.0.1:0", &[], "ws://127.0.0.1:0/ws");
    let turned_on = super::turn_on(&service, home.path(), &plan, /*store*/ None).await;

    assert!(matches!(turned_on, Err(super::InstallFailed::ByHand(_))));
    assert_eq!(
        std::fs::read_to_string(&service.definition).expect("the unit"),
        by_hand
    );
}

// Covers: which state the daemon's status names for each service it can
// find, so an app asks for `rho daemon service on` only where that helps:
// a disabled unit is off, and one whose rho is gone says so; nothing is said
// about a service a person wrote, or one of another rho home, whose daemon
// alone it keeps running. A home counts as the same through a symlink.
// Owner: service state (files only).
#[cfg(unix)]
#[test]
fn the_service_state_follows_its_file_and_link() {
    use rho_protocol::ServiceState::{EarlierBridge, Off, On, ProgramGone};

    let home = tempfile::tempdir().expect("a home");
    let at = |name: &str| home.path().join(name);
    let (rho, gone) = (at("rho"), at("gone"));
    let (default, other, linked) = (at(".rho"), at("other"), at("linked"));
    std::fs::create_dir(&default).expect("mkdir");
    std::fs::create_dir(&other).expect("mkdir");
    std::os::unix::fs::symlink(&other, &linked).expect("a link");
    std::fs::write(&rho, "").expect("a program");
    let wants = at(".config/systemd/user/default.target.wants");
    std::fs::create_dir_all(&wants).expect("mkdir");
    let locate = || ServiceFiles::daemon_http(ServiceManager::Systemd, home.path(), None);
    let running = |program: &Path, environment: &[(&str, &str)]| {
        let spec = spec(program.to_str().expect("UTF-8"), environment);
        Some(setup_service::render(&locate(), &spec, home.path()).expect("a unit"))
    };
    let ours = running(&rho, &[]);
    let others = running(&rho, &[("RHO_HOME", linked.to_str().expect("UTF-8"))]);
    let earlier = "# Written by `rho daemon bridge setup`, which rewrites it; `rho daemon bridge remove` removes it.\n";
    let cases = [
        ("none", None, true, &default, Some(Off)),
        ("by hand", Some("[Unit]\n".to_owned()), true, &default, None),
        (
            "earlier",
            Some(earlier.to_owned()),
            true,
            &default,
            Some(EarlierBridge),
        ),
        (
            "another home's earlier",
            Some(earlier.to_owned()),
            true,
            &other,
            None,
        ),
        (
            "an empty home",
            running(&rho, &[("RHO_HOME", "")]),
            true,
            &default,
            Some(On),
        ),
        ("ours", ours.clone(), true, &default, Some(On)),
        ("disabled", ours.clone(), false, &default, Some(Off)),
        (
            "its rho gone",
            running(&gone, &[]),
            true,
            &default,
            Some(ProgramGone),
        ),
        ("the default home's", ours, true, &other, None),
        ("another home's", others.clone(), true, &default, None),
        ("that home's own", others, true, &other, Some(On)),
    ];
    for (case, text, enabled, rho_home, expected) in cases {
        let definition = locate().definition;
        let link = wants.join("rho-daemon-http.service");
        let _ = std::fs::remove_file(&definition);
        let _ = std::fs::remove_file(&link);
        if let Some(text) = text {
            std::fs::write(&definition, text).expect("a unit");
        }
        if enabled {
            std::os::unix::fs::symlink(&definition, &link).expect("a link");
        }
        let state = state_of(&locate(), home.path(), rho_home).expect("a state");
        assert_eq!(state, expected, "{case}");
    }
}
