//! `rho machines`, through the real binary, between machines in sandboxed
//! homes, each with its own daemon, credential store and, unless a test
//! has it set one up, a real `rho daemon serve --http` on loopback.
//! Linking by a printed link string and over ssh, what each side lists,
//! shows and allows, unlinking, pairing a device, and `rho/mesh/listen`
//! setting a bridge up on its own.
//!
//! Every daemon and command runs with stand-ins first on its `PATH` for
//! every program rho asks outside itself (the listen test puts the overlays
//! in ~/.local/bin instead): the service managers
//! (`systemctl`, `launchctl`, `loginctl`), the overlays' CLIs
//! (`tailscale`, `netbird`) and `ssh`. Each logs how it was called, so no
//! test reaches this machine's service manager, network or ssh.

use std::{
    path::{Path, PathBuf},
    process::{Output, Stdio},
};

use futures_util::{SinkExt, StreamExt};
use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{DevicePair, MeshLink, MeshRename},
    BridgeUrl, Client, CodePairing, DaemonId, DaemonIdentity, Device, DevicePairParams, ErrorCode,
    LinkGrant, LinkOpener, LinkedMachine, MeshLinkParams, MeshRenameParams, PairRequest,
    PairResponse, PairingCode, PermissionMode, ProtocolVersion, VersionMismatch, PROTOCOL_VERSION,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
};
use tokio_tungstenite::tungstenite::Message;

use super::{
    devices::{install_bridge_record, record_bridge, serve_bridge_at, serve_restartable_bridge},
    mesh::{at_rest, online},
    serve_http::HeldAddress,
    sessions::{Sandbox, DEADLINE},
};

/// What `rho machines list --json` prints.
#[derive(Debug, PartialEq, Eq, Deserialize)]
struct Listed {
    this_machine: DaemonIdentity,
    url: Option<String>,
    machines: Vec<LinkedMachine>,
    /// Absent while the bridge is not running.
    devices: Option<Vec<Device>>,
}

/// The stand-ins every rho here runs with, each a shell script that logs
/// its arguments to `calls.log` beside it.
const STAND_INS: [(&str, &str); 6] = [
    // Starts the unit `rho/mesh/listen` installed as systemd would, by
    // running its `ExecStart`, and stops that.
    (
        "systemctl",
        r#"case "$*" in
  "--user enable --now rho-daemon-http.service")
    exec_start=$(sed -n 's/^ExecStart=//p' "$HOME/.config/systemd/user/rho-daemon-http.service")
    case "$exec_start" in *'"start"'* | *' start') [ ! -f "$here/refuse" ] || exit 1 ;; esac
    eval "set -- $exec_start"
    "$@" >"$here/bridge.log" 2>&1 </dev/null &
    echo $! >"$here/bridge.pid"
    wants="$HOME/.config/systemd/user/default.target.wants"
    mkdir -p "$wants" && ln -sf ../rho-daemon-http.service "$wants/"
    ;;
  "--user disable --now rho-daemon-http.service")
    rm -f "$HOME/.config/systemd/user/default.target.wants/rho-daemon-http.service"
    kill "$(cat "$here/bridge.pid")" && tail --pid="$(cat "$here/bridge.pid")" -f /dev/null
    ;;
esac"#,
    ),
    ("launchctl", "exit 1"),
    ("loginctl", r#"[ "$1" = show-user ] && echo no; exit 0"#),
    ("tailscale", "echo 'not logged in' >&2; exit 1"),
    (
        "netbird",
        r#"if [ -f "$here/netbird.json" ]; then cat "$here/netbird.json"; else echo '{"daemonStatus":"Disconnected"}'; fi"#,
    ),
    // Runs the command on the machine `ssh.sh` beside it sets up, for any
    // host: `ssh [OPTIONS] -- HOST COMMAND`.
    (
        "ssh",
        r#"while [ "$1" != -- ]; do shift; done
shift 2
. "$here/ssh.sh""#,
    ),
];

/// A machine: its sandbox, its daemon and a person's connection to it, its
/// stand-ins, and its bridge, unless a test sets one up.
pub(super) struct Machine {
    /// Its bridge, killed as it drops, before its sandbox stops its daemon:
    /// a bridge serving a linked machine's dial while no daemon runs starts
    /// one, which would hold the lock the sandbox waits for.
    bridge: Option<tokio::process::Child>,
    pub(super) sandbox: Sandbox,
    pub(super) client: Client,
    pub(super) bin: PathBuf,
    /// Where its bridge listens, once it has one; given up last.
    pub(super) address: Option<HeldAddress>,
}

impl Machine {
    /// A machine called `name`, with a bridge on loopback.
    pub(super) async fn listening(name: &str) -> Self {
        Self::listening_with(name, &[]).await
    }

    /// [`Self::listening`], its daemon run with `env` too.
    async fn listening_with(name: &str, env: &[(&str, &str)]) -> Self {
        let mut machine = Self::start(name, env).await;
        let (bridge, address) = serve_restartable_bridge(&machine.sandbox).await;
        machine.address = Some(address);
        machine.bridge = Some(bridge);
        machine
    }

    /// A machine called `name`, with no bridge, its daemon run with `env`
    /// too.
    async fn start(name: &str, env: &[(&str, &str)]) -> Self {
        Self::start_in(Sandbox::new(), name, env).await
    }

    async fn start_in(sandbox: Sandbox, name: &str, env: &[(&str, &str)]) -> Self {
        let bin = sandbox.isolated.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        for (program, body) in STAND_INS {
            let path = bin.join(program);
            rho_tui_pty::write_program(
                &path,
                &format!(
                    "#!/bin/sh\nhere=$(dirname \"$0\")\necho \"{program} $*\" >>\"$here/calls.log\"\n{body}\n"
                ),
            );
        }
        let mut daemon = sandbox.rho("fixed");
        daemon
            .env("PATH", path_with(&bin))
            .envs(env.iter().copied());
        let (_, client) = sandbox.spawn_daemon(daemon, &[]).await;
        client
            .request::<MeshRename>(&MeshRenameParams::new(name))
            .await
            .unwrap();
        rho_providers::ensure_rustls_ring_provider();
        Self {
            sandbox,
            client,
            bin,
            address: None,
            bridge: None,
        }
    }

    /// Stops its daemon, as `rho daemon stop` does.
    pub(super) async fn stop_daemon(&self) {
        let stopped = self
            .sandbox_command(&["daemon", "stop"])
            .status()
            .await
            .unwrap();
        assert!(stopped.success(), "rho daemon stop");
    }

    /// Stops its bridge, once it has one, and waits until it exited; its
    /// daemon stays up.
    pub(super) async fn stop_bridge(&mut self) {
        let mut bridge = self.bridge.take().expect("a bridge");
        bridge.kill().await.unwrap();
    }

    /// Starts its bridge again where it listened, once it stopped.
    pub(super) async fn start_bridge(&mut self) {
        let address = self.address.as_deref().expect("a bridge's address");
        self.bridge = Some(serve_bridge_at(&self.sandbox, address).await.0);
    }

    /// Starts its daemon again, as [`Self::start`] did.
    pub(super) async fn start_daemon(&mut self) {
        let mut daemon = self.sandbox.rho("fixed");
        daemon.env("PATH", path_with(&self.bin));
        self.client = self.sandbox.spawn_daemon(daemon, &[]).await.1;
    }

    /// `rho ARGS`, ready to run in this machine's sandbox with its
    /// stand-ins.
    fn sandbox_command(&self, args: &[&str]) -> tokio::process::Command {
        let mut command = tokio::process::Command::from(self.sandbox.rho("fixed"));
        command.env("PATH", path_with(&self.bin)).args(args);
        command
    }

    /// This machine as hellos name it now.
    pub(super) async fn identity(&self) -> DaemonIdentity {
        self.sandbox
            .connect()
            .await
            .daemon_identity()
            .expect("the daemon names itself")
            .clone()
    }

    /// Where other machines reach its bridge.
    fn url(&self) -> String {
        format!("ws://{}/ws", self.address.as_deref().expect("a bridge"))
    }

    /// `rho machines ARGS`, ready to run in this machine's sandbox.
    pub(super) fn command(&self, args: &[&str]) -> tokio::process::Command {
        let mut command = tokio::process::Command::from(self.sandbox.rho("fixed"));
        command
            .env("PATH", path_with(&self.bin))
            .arg("machines")
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        command
    }

    /// Runs `rho machines ARGS` to its end.
    pub(super) async fn rho(&self, args: &[&str]) -> Output {
        tokio::time::timeout(DEADLINE, self.command(args).output())
            .await
            .expect("rho machines ends")
            .unwrap()
    }

    /// What `rho machines ARGS` printed on stdout, which it must succeed.
    pub(super) async fn said(&self, args: &[&str]) -> String {
        let output = self.rho(args).await;
        assert!(
            output.status.success(),
            "rho machines {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    async fn listed(&self) -> Listed {
        serde_json::from_str(&self.said(&["list", "--json"]).await).unwrap()
    }

    /// What `rho machines list --json` prints, but for what comes and goes
    /// as the machines connect ([`at_rest`]).
    async fn listed_at_rest(&self) -> Listed {
        let mut listed = self.listed().await;
        listed.machines = listed.machines.into_iter().map(at_rest).collect();
        listed
    }

    /// Waits until this machine lists every machine linked with it online.
    async fn wait_online(&self) -> Vec<LinkedMachine> {
        self.sandbox
            .poll_until("every linked machine online", async || {
                let machines = self.listed().await.machines;
                (!machines.is_empty() && machines.iter().all(online)).then_some(machines)
            })
            .await
    }

    /// What this machine's stand-ins were asked, in order.
    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.bin.join("calls.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// Has this machine's `ssh` reach `there`, for any host: a command it
    /// runs is rho there, in its sandbox.
    pub(super) fn ssh_to(&self, there: &Machine) {
        let rho = Path::new(env!("CARGO_BIN_EXE_rho")).parent().unwrap();
        let mut environment: Vec<(String, String)> = there.sandbox.isolated.command_env();
        environment.retain(|(name, _)| name != "PATH");
        environment.push((
            "PATH".to_owned(),
            format!("{}:{}", rho.display(), path_with(&there.bin)),
        ));
        let assignments: Vec<String> = environment
            .iter()
            .map(|(name, value)| shell_words::quote(&format!("{name}={value}")).into_owned())
            .collect();
        std::fs::write(
            self.bin.join("ssh.sh"),
            format!("exec env -i {} sh -c \"$*\"\n", assignments.join(" ")),
        )
        .unwrap();
    }
}

/// The `PATH` with `bin` first.
pub(super) fn path_with(bin: &Path) -> String {
    format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    )
}

/// The line `rho machines link` says it linked with.
pub(super) fn linked(this: &str, machine: &str) -> String {
    format!(
        "linked {this} and {machine}\n  {machine} may start sessions here, up to bypass, in any folder\n  {this} may start sessions on {machine}, up to bypass, in any folder (set on {machine})\nchange what {machine} may do here with `rho machines allow {machine}`\n"
    )
}

// Covers: a person renames a machine, prints a link string on another
// with `rho machines link`, which waits, and redeems it on the first:
// both say they linked, each lists the other by its name, with where its
// bridge is and what a new link may do both ways, so either can reach
// the other. `allow` lowers what the linked machine may do on the one
// that keeps it, and a second `allow` changes only what it names, which
// `show` then shows. Once the two are online, unlinking forgets the
// machine on both sides, and a machine not linked is named in the error.
// Owner: the machines CLI, through two real daemons and bridges.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_printed_link_string_links_both_ways_and_unlinking_forgets_both_halves() {
    let lab = Machine::listening("lab").await;
    let mac = Machine::listening("laptop").await;
    assert_eq!(
        mac.said(&["rename", "mac"]).await,
        "renamed this machine mac\n"
    );

    let mut offer = lab.command(&["link"]).spawn().unwrap();
    let mut said = BufReader::new(offer.stdout.take().unwrap()).lines();
    let string = tokio::time::timeout(DEADLINE, said.next_line())
        .await
        .expect("rho machines link prints a link string")
        .unwrap()
        .unwrap();
    let redeemed = mac.said(&["link", &string]).await;
    let waited = tokio::time::timeout(DEADLINE, said.next_line())
        .await
        .expect("the waiting rho machines link says it linked")
        .unwrap();
    assert!(offer.wait().await.unwrap().success());
    assert_eq!(
        (redeemed, waited),
        (linked("mac", "lab"), Some("linked lab and mac".to_owned()))
    );

    let (on_mac, on_lab) = (mac.listed_at_rest().await, lab.listed_at_rest().await);
    let (lab_id, mac_id) = (lab.identity().await, mac.identity().await);
    let linked_at = |listed: &Listed| listed.machines[0].linked_at;
    let link = |identity: &DaemonIdentity, url: String, at: u64, may_here: LinkGrant| {
        LinkedMachine::new(identity.clone(), &identity.name, may_here, at)
            .with_url(Some(url))
            .with_may_there(Some(LinkGrant::default()))
    };
    let new_link = |identity: &DaemonIdentity, url: String, at: u64| {
        link(identity, url, at, LinkGrant::default())
    };
    assert_eq!(
        (&on_mac, &on_lab),
        (
            &Listed {
                this_machine: mac_id.clone(),
                url: Some(mac.url()),
                machines: vec![new_link(&lab_id, lab.url(), linked_at(&on_mac))],
                devices: Some(Vec::new()),
            },
            &Listed {
                this_machine: lab_id.clone(),
                url: Some(lab.url()),
                machines: vec![new_link(&mac_id, mac.url(), linked_at(&on_lab))],
                devices: Some(Vec::new()),
            }
        )
    );

    let folder = lab.sandbox.resolved_workspace();
    let allowed = lab
        .said(&[
            "allow",
            "mac",
            "--up-to",
            "plan",
            "--folder",
            folder.to_str().unwrap(),
        ])
        .await;
    let raised = lab.said(&["allow", "mac", "--up-to", "auto"]).await;
    let shown: LinkedMachine =
        at_rest(serde_json::from_str(&lab.said(&["show", "mac", "--json"]).await).unwrap());
    assert_eq!(
        (allowed, raised, shown),
        (
            format!(
                "mac may start sessions here, up to plan, in {}\n",
                folder.display()
            ),
            format!(
                "mac may start sessions here, up to auto, in {}\n",
                folder.display()
            ),
            link(
                &mac_id,
                mac.url(),
                linked_at(&on_lab),
                LinkGrant::default()
                    .up_to(PermissionMode::Auto)
                    .in_folders(vec![folder])
            ),
        )
    );

    mac.wait_online().await;
    let unlinked = mac.said(&["unlink", "lab", "--yes"]).await;
    let mac_after = mac.listed().await.machines;
    let lab_after = lab.listed().await.machines;
    let stranger = lab.rho(&["unlink", "mac", "--yes"]).await;
    assert_eq!(
        (
            unlinked,
            mac_after,
            lab_after,
            String::from_utf8_lossy(&stranger.stderr).into_owned(),
        ),
        (
            "unlinked lab; lab forgot this machine too\n".to_owned(),
            Vec::new(),
            Vec::new(),
            "Error: could not unlink mac: mac is not linked with lab; `rho machines` lists the machines that are\n".to_owned(),
        )
    );
}

// Covers: `rho machines link HOST` links over the person's own ssh, once:
// rho there mints a link string, which this machine redeems, and each
// then lists the other. A device's pairing string, which names the
// machine by the name a person gave it, is refused with what to run
// instead.
// Owner: the machines CLI's ssh link, against a stand-in ssh.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn linking_over_ssh_mints_there_and_redeems_here() {
    let lab = Machine::listening("lab").await;
    let mac = Machine::listening("mac").await;
    mac.ssh_to(&lab);

    let over_ssh = mac.rho(&["link", "lab.example"]).await;
    assert!(
        over_ssh.status.success(),
        "{}",
        String::from_utf8_lossy(&over_ssh.stderr)
    );
    let device = lab
        .client
        .request::<DevicePair>(&DevicePairParams::unnamed())
        .await
        .unwrap()
        .pairing;
    let refused = mac.rho(&["link", &device]).await;
    let names = |listed: Listed| -> Vec<(String, Option<String>)> {
        listed
            .machines
            .into_iter()
            .map(|machine| (machine.name, machine.url))
            .collect()
    };
    assert_eq!(
        (
            String::from_utf8(over_ssh.stdout).unwrap(),
            mac.calls()
                .into_iter()
                .filter(|call| call.starts_with("ssh"))
                .map(|call| call.split_whitespace().take(5).collect::<Vec<_>>().join(" "))
                .collect::<Vec<_>>(),
            names(mac.listed().await),
            names(lab.listed().await),
            String::from_utf8_lossy(&refused.stderr).into_owned(),
        ),
        (
            linked("mac", "lab"),
            vec!["ssh -o ConnectTimeout=10 -- lab.example".to_owned()],
            vec![("lab".to_owned(), Some(lab.url()))],
            vec![("mac".to_owned(), Some(mac.url()))],
            "Error: could not link: that string pairs a device, not a machine; on lab run `rho machines link` for a link string\n".to_owned(),
        )
    );
}

// Covers: redeeming a link string whose machine takes no connection, or
// takes it and never answers, as a firewall that drops what reaches its
// bridge does, fails within the daemon's dial budget, saying which step
// stopped and what to check.
// Without the bounds it waited the OS's connect timeout, or forever.
// Owner: the machines CLI's string link, through a real daemon and bridge.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn linking_with_a_silent_machine_fails_within_the_budget_naming_the_step() {
    let silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let silent_address = silent.local_addr().unwrap().to_string();
    let held = tokio::spawn(async move {
        let mut taken = Vec::new();
        loop {
            taken.push(silent.accept().await.unwrap().0);
        }
    });
    let string = |address: &str| {
        CodePairing::new(
            format!("ws://{address}/ws").parse().unwrap(),
            "rho_code_0123456789abcdef0123456789abcdef".parse().unwrap(),
            "lab",
        )
        .for_link(DaemonId::new("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap())
        .to_string()
    };
    // TEST-NET-1 (RFC 5737), which nothing routes, then a port that takes
    // every connection and answers nothing, each with the daemon's dial
    // budget (connect, answer) shortened only where the case can stop: the
    // address takes no connection, so its connect; the port takes it at
    // once, so its answer, with the release's 10 s connect, which a
    // loopback connect never comes near.
    let cases = [
        (
            "192.0.2.1:9".to_owned(),
            "1000,2000",
            "can't connect; check that the other machine is awake and online",
            1.0,
        ),
        (
            silent_address,
            "10000,2000",
            "it connected but didn't answer the first request; check its firewall with `rho machines link` there; on a Mac, `sudo /usr/libexec/ApplicationFirewall/socketfilterfw --add \"$(command -v rho)\"` and `sudo /usr/libexec/ApplicationFirewall/socketfilterfw --unblockapp \"$(command -v rho)\"` allow Rho",
            2.0,
        ),
    ];
    for (address, budget_ms, stopped, limit_secs) in cases {
        let mac = Machine::listening_with("mac", &[("RHO_TEST_DIAL_BUDGET_MS", budget_ms)]).await;
        let started = std::time::Instant::now();
        let output = mac.rho(&["link", &string(&address)]).await;
        let waited_secs = started.elapsed().as_secs_f64();
        assert_eq!(
            (
                output.status.success(),
                String::from_utf8(output.stderr).unwrap()
            ),
            (false, format!("Error: could not link lab: {stopped}\n")),
            "{address}"
        );
        // timing-ok: the dial must not give up before its configured deadline, even under load.
        assert!(
            waited_secs >= limit_secs,
            "{address}: waited {waited_secs}s"
        );
    }
    held.abort();
}

// Covers: two linked machines that each listen and each dial the other,
// as both daemons start at once, end up keeping one link, which both
// list online as opened by the same one of them.
// Owner: daemon mesh link supervisor's dedupe, through two real daemons
// and bridges.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn machines_that_dial_each_other_keep_one_link() {
    let mut lab = Machine::listening("lab").await;
    let mut mac = Machine::listening("mac").await;
    mac.ssh_to(&lab);
    mac.said(&["link", "lab.example"]).await;
    // A peer's dial through a live bridge can start a replacement daemon
    // while `daemon stop` is still waiting for the lock to clear.
    tokio::join!(lab.stop_bridge(), mac.stop_bridge());
    tokio::join!(lab.stop_daemon(), mac.stop_daemon());
    tokio::join!(lab.start_bridge(), mac.start_bridge());
    tokio::join!(lab.start_daemon(), mac.start_daemon());

    lab.sandbox
        .poll_until("the two to keep one link", async || {
            let (on_lab, on_mac) = (lab.listed().await.machines, mac.listed().await.machines);
            let ([lab_sees], [mac_sees]) = (on_lab.as_slice(), on_mac.as_slice()) else {
                return None;
            };
            let openers = (lab_sees.opened_by, mac_sees.opened_by);
            let one = matches!(
                openers,
                (Some(LinkOpener::ThisMachine), Some(LinkOpener::Peer))
                    | (Some(LinkOpener::Peer), Some(LinkOpener::ThisMachine))
            );
            (online(lab_sees) && online(mac_sees) && one).then_some(())
        })
        .await;
}

// Covers: `rho machines pair` has a device's string name the machine as
// a person named it, waits for the device to redeem it at the bridge,
// and says which paired; the device is then listed, and `unpair` removes
// it.
// Owner: the machines CLI's devices, through a real daemon and bridge.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paired_device_is_listed_until_unpaired() {
    let mac = Machine::listening("mac").await;
    let mut pairing = mac.command(&["pair"]).spawn().unwrap();
    let mut said = BufReader::new(pairing.stdout.take().unwrap()).lines();
    let string = tokio::time::timeout(DEADLINE, said.next_line())
        .await
        .expect("rho machines pair prints a pairing string")
        .unwrap()
        .unwrap();
    let Ok(rho_protocol::AnyPairing::Code(code)) = string.parse() else {
        panic!("a version-2 pairing string, not {string:?}");
    };
    let paired: PairResponse = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .post(code.redeem_url())
        .json(&PairRequest::new(&code.code, "Test Phone").with_platform("ios"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let waited = tokio::time::timeout(DEADLINE, said.next_line())
        .await
        .expect("the waiting rho machines pair says it paired")
        .unwrap();
    assert!(pairing.wait().await.unwrap().success());
    let listed: Vec<String> = mac
        .listed()
        .await
        .devices
        .into_iter()
        .flatten()
        .map(|device| device.name)
        .collect();
    let unpaired = mac.said(&["unpair", &paired.name]).await;
    assert_eq!(
        (
            code.name,
            waited,
            listed,
            unpaired,
            mac.listed().await.devices
        ),
        (
            "mac".to_owned(),
            Some(format!("paired {} (ios)", paired.name)),
            vec![paired.name.clone()],
            format!("unpaired {}\n", paired.name),
            Some(Vec::new()),
        )
    );
}

// Covers: `rho machines pair` on a machine whose bridge serves, as it
// recorded, where this machine cannot connect, as NetBird on macOS leaves
// a machine's own address: `rho/mesh/listen` takes it as listening rather
// than starting it, its answer's note says this machine could not reach
// the bridge, which the CLI shows on stderr, and the device's pairing
// string is still printed. A loopback port this test listens on but
// never answers stands for that address.
// Owner: the machines CLI and daemon mesh listen, through a real daemon.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pairing_prints_the_string_when_this_machine_cannot_reach_its_bridge() {
    let mac = Machine::start("mac", &[]).await;
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = &silent.local_addr().unwrap().to_string();
    install_bridge_record(&mac.sandbox, &format!("ws://{address}/ws"), address);
    record_bridge(&mac.sandbox, "file", address);

    let paired = mac.rho(&["pair", "--json"]).await;
    assert!(paired.status.success(), "{paired:?}");
    let answer: rho_protocol::DevicePairResponse = serde_json::from_slice(&paired.stdout).unwrap();
    let Ok(rho_protocol::AnyPairing::Code(code)) = answer.pairing.parse() else {
        panic!("a version-2 pairing string, not {:?}", answer.pairing);
    };
    let stderr = String::from_utf8(paired.stderr).unwrap();
    assert_eq!(
        (
            code.url.as_str().to_owned(),
            stderr.lines().any(|line| line.starts_with(&format!(
                "this machine could not reach its bridge on {address}: "
            ))),
            mac.calls()
                .iter()
                .any(|call| call.starts_with("systemctl") || call.starts_with("launchctl")),
        ),
        (format!("ws://{address}/ws"), true, false),
        "{stderr}"
    );
}

/// `rho/mesh/listen` setting the bridge up through a stand-in systemd,
/// which only Linux has.
#[cfg(target_os = "linux")]
mod listening {
    use std::path::Path;

    use pretty_assertions::assert_eq;
    use rho_protocol::{
        methods::{MeshListen, StatusAnswered},
        ListenRefusal, MeshListenParams, MeshListenResponse, ServiceState, StatusParams,
    };

    use serde_json::json;
    use tokio::net::TcpStream;

    use super::{
        super::{
            auth::rpc_error,
            devices::install_bridge_record,
            network::{hello, listening, request, token, Raw},
            serve_http::{status_of, HeldAddress},
        },
        Machine,
    };

    /// The address the stand-in NetBird gives a machine: loopback, which Linux
    /// answers on all of `127/8`, away from any bridge a developer runs.
    const OVERLAY_IP: &str = "127.38.76.6";

    /// Stops the bridge the stand-in `systemctl` started in `bin`.
    struct StartedBridge<'a>(&'a Path);

    impl Drop for StartedBridge<'_> {
        fn drop(&mut self) {
            if let Ok(pid) = std::fs::read_to_string(self.0.join("bridge.pid")) {
                if let Ok(pid) = pid.trim().parse::<i32>() {
                    // SAFETY: kill takes a pid and a signal and touches no memory.
                    unsafe { libc::kill(pid, libc::SIGTERM) };
                }
            }
        }
    }

    // Covers: `rho/mesh/listen` refuses, typed, what a person must enable
    // (no overlay address, the bridge's port taken by another program, a
    // bridge an earlier rho set up without recording where it listens, then
    // one set up on an address the machine no longer has) and installs
    // nothing and replaces nothing; then installs the bridge's service on the
    // overlay's address, has the service manager start it and keep it after
    // logout, and answers where it listens once it takes connections; asked
    // again, it answers the same without asking the service manager anything.
    // Owner: daemon mesh listen, against stand-in systemd, loginctl and NetBird.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn listening_sets_the_bridge_up_once_and_says_what_blocks_it() {
        let sandbox = super::Sandbox::new();
        let bin = sandbox.isolated.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        for tool in ["dirname", "sed", "mkdir", "ln", "cat", "rm", "tail"] {
            std::os::unix::fs::symlink(which::which(tool).unwrap(), bin.join(tool)).unwrap();
        }
        let local = sandbox.isolated.home.join(".local/bin");
        std::fs::create_dir_all(&local).unwrap();
        std::os::unix::fs::symlink(bin.join("calls.log"), local.join("calls.log")).unwrap();
        let lab = Machine::start_in(sandbox, "lab", &[("PATH", bin.to_str().unwrap())]).await;
        for cli in ["tailscale", "netbird"] {
            std::fs::rename(bin.join(cli), local.join(cli)).unwrap();
        }
        let _bridge = StartedBridge(&lab.bin);
        let listen = async || {
            lab.client
                .request::<MeshListen>(&MeshListenParams::default())
                .await
                .map_err(rpc_error)
        };
        let refusal = |error: rho_protocol::RpcError| ListenRefusal::of(&error);
        let no_overlay = listen().await.map_err(refusal);

        std::fs::write(
        local.join("netbird.json"),
        format!(
            r#"{{"daemonStatus":"Connected","netbirdIp":"{OVERLAY_IP}/16","fqdn":"lab.netbird.test"}}"#
        ),
    )
    .unwrap();
        let address = format!("{OVERLAY_IP}:8766");
        let taken = std::net::TcpListener::bind(&address).unwrap();
        let port_taken = listen().await.map_err(refusal);
        let unit = lab
            .sandbox
            .isolated
            .home
            .join(".config/systemd/user/rho-daemon-http.service");
        let installed_while_refused = unit.exists();
        drop(taken);

        // As `rho daemon bridge setup` before 3.12 wrote it: marked, but with
        // no record of where the bridge listens.
        let earlier = "# Written by `rho daemon bridge setup`, which rewrites it; `rho daemon bridge remove` removes it.\n[Service]\nExecStart=rho daemon serve --http 192.168.1.20:8766\n";
        std::fs::create_dir_all(unit.parent().unwrap()).unwrap();
        std::fs::write(&unit, earlier).unwrap();
        let set_up_earlier = listen().await.map_err(refusal);
        let kept_earlier = std::fs::read_to_string(&unit).unwrap() == earlier;
        // TEST-NET-1, which no machine here has.
        let gone = format!(
        "{earlier}# rho-bridge-pair {{\"url\":\"ws://192.0.2.1:8766/ws\",\"listen\":\"192.0.2.1:8766\"}}\n"
    );
        std::fs::write(&unit, &gone).unwrap();
        let address_gone = listen().await.map_err(refusal);
        let kept_gone = std::fs::read_to_string(&unit).unwrap() == gone;
        std::fs::remove_file(&unit).unwrap();

        let started = listen().await;
        let calls_once_started = lab.calls();
        let again = listen().await;
        let calls_again = lab.calls();
        let url = format!("ws://{address}/ws");
        // SAFETY: getuid has no arguments or memory-safety preconditions.
        let uid = unsafe { libc::getuid() };
        assert_eq!(
        (
            no_overlay,
            port_taken,
            installed_while_refused,
            set_up_earlier,
            kept_earlier,
            address_gone,
            kept_gone,
            started,
            again,
            calls_once_started
                .iter()
                .filter(|call| !call.starts_with("tailscale") && !call.starts_with("netbird"))
                .cloned()
                .collect::<Vec<_>>(),
            calls_again,
        ),
        (
            Err(Some(ListenRefusal::NoOverlayAddress {
                why: "Tailscale: `tailscale status` failed with exit status: 1; NetBird: state Disconnected".to_owned(),
            })),
            Err(Some(ListenRefusal::PortTaken {
                address: address.clone()
            })),
            false,
            Err(Some(ListenRefusal::SetUpByEarlierRho {
                path: unit.display().to_string(),
            })),
            true,
            Err(Some(ListenRefusal::AddressGone {
                address: "192.0.2.1".to_owned(),
            })),
            true,
            Ok(MeshListenResponse::started(&url).with_notes(vec![
                "turned on systemd linger for this user, so Rho starts at boot and keeps running after logout".to_owned(),
            ])),
            Ok(MeshListenResponse::already(&url)),
            vec![
                "systemctl --user daemon-reload".to_owned(),
                "systemctl --user enable --now rho-daemon-http.service".to_owned(),
                format!("loginctl show-user {uid} --property=Linger --value"),
                "loginctl --no-ask-password enable-linger".to_owned(),
            ],
            calls_once_started.clone(),
        )
    );
    }

    // Covers: with the service off, `rho/mesh/listen` right after the daemon
    // started, before it listens on its recorded address, waits for that
    // instead of starting a service that is not there, and leaves linger, which
    // only the service needs, as it is.
    // Owner: daemon mesh listen, against a stand-in systemd.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn listening_waits_for_the_daemons_own_bridge_while_the_service_is_off() {
        let mut lab = Machine::start("lab", &[]).await;
        let address = HeldAddress::claim();
        lab.stop_daemon().await;
        // Has the daemon's first try to listen fail, so it listens only at its
        // next, a second later.
        let taken = std::net::TcpListener::bind(&*address).unwrap();
        std::fs::write(
            lab.sandbox.isolated.rho_home().join("daemon/network.json"),
            json!({"version": 1, "addresses": [{"address": &*address, "serves": "bridge"}]})
                .to_string(),
        )
        .unwrap();
        lab.start_daemon().await;
        drop(taken);

        let listened = lab
            .client
            .request::<MeshListen>(&MeshListenParams::default())
            .await
            .map_err(rpc_error);

        assert_eq!(
            listened,
            Ok(MeshListenResponse::already(format!("ws://{address}/ws")))
        );
        let asked = |call: &String| call.contains("enable");
        assert!(!lab.calls().iter().any(asked), "{:?}", lab.calls());
    }

    // Covers: turning the service on moves the bridge an earlier rho runs as a
    // service of its own to the daemon, on the same address, where a device
    // paired before signs in as it did, and the service keeps the daemon
    // running from then on. A setup that fails, on a port another program has
    // or as systemd refuses the new service, leaves the earlier bridge
    // serving. Remove closes the address and deletes the service. The
    // daemon's status names the service's state at each step.
    // Owner: bridge setup, against a stand-in systemd.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_service_moves_an_earlier_bridge_and_keeps_its_devices() {
        let lab = Machine::start("lab", &[]).await;
        let _bridge = StartedBridge(&lab.bin);
        let (address, taken) = (HeldAddress::claim(), HeldAddress::claim());
        let _taken = std::net::TcpListener::bind(&*taken).unwrap();
        install_bridge_record(&lab.sandbox, &format!("ws://{address}/ws"), &address);
        let unit = lab
            .sandbox
            .isolated
            .home
            .join(".config/systemd/user/rho-daemon-http.service");
        let earlier = format!(
            "{}[Service]\nExecStart=\"{}\" \"daemon\" \"serve\" \"--http\" \"{address}\"\n",
            std::fs::read_to_string(&unit).unwrap(),
            env!("CARGO_BIN_EXE_rho"),
        );
        std::fs::write(&unit, &earlier).unwrap();
        let started = tokio::process::Command::new(lab.bin.join("systemctl"))
            .args(["--user", "enable", "--now", "rho-daemon-http.service"])
            .env_clear()
            .envs(lab.sandbox.isolated.command_env())
            .status()
            .await
            .unwrap();
        assert!(started.success());
        let phone = token(&lab.sandbox, "phone").await;
        let serves = async || {
            lab.sandbox
                .poll_until("the bridge to serve", async || {
                    TcpStream::connect(&*address).await.ok()
                })
                .await;
            let mut device = Raw::open(&address, &phone).await;
            let hello = request("rho/hello", hello(&json!({})));
            device.ask(hello).await.get("result").is_some()
        };
        let bridge = async |args: &[&str]| {
            let args = [&["daemon", "bridge"], args].concat();
            let ran = lab.sandbox_command(&args).output().await.unwrap();
            ran.status.success()
        };
        let state = async || {
            let client = lab.sandbox.connect().await;
            let status = client.request::<StatusAnswered>(&StatusParams {}).await;
            status.unwrap().service
        };
        assert!(serves().await);
        let before = state().await;

        let refuse = lab.bin.join("refuse");
        let record = lab.sandbox.isolated.rho_home().join("daemon/network.json");
        let mut kept = Vec::new();
        for at in [&taken, &address] {
            let failed = !bridge(&["setup", "--http", at]).await;
            let text = std::fs::read_to_string(&unit).unwrap();
            kept.push((failed, text == earlier, record.exists(), serves().await));
            std::fs::write(&refuse, "").unwrap();
        }
        std::fs::remove_file(refuse).unwrap();
        let moving = lab.sandbox_command(&["daemon", "service", "on"]).output();
        let moving = moving.await.unwrap();
        assert!(moving.status.success(), "{moving:?}");
        let by_daemon = listening(&lab.sandbox, 0).await == *address;
        let after = (
            std::fs::read_to_string(&unit).unwrap().contains("serve"),
            serves().await,
        );
        let on = state().await;
        let removed = bridge(&["remove"]).await;
        lab.sandbox
            .poll_until("the address to close", async || {
                TcpStream::connect(&*address).await.is_err().then_some(())
            })
            .await;

        assert_eq!(
            (kept, by_daemon, after, removed, unit.exists()),
            (
                vec![(true, true, false, true); 2],
                true,
                (false, true),
                true,
                false
            )
        );
        assert_eq!(
            [before, on, state().await],
            [
                Some(ServiceState::EarlierBridge),
                Some(ServiceState::On),
                Some(ServiceState::Off)
            ]
        );
    }

    // Covers: `rho mcp setup` on an address the MCP service a person wrote
    // still holds changes nothing, leaves that service alone and says how to
    // remove it. Once the address is free, the daemon serves MCP there and the
    // service keeps it running, until `rho mcp remove` closes the address.
    // Owner: rho mcp setup, against a stand-in systemd.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn mcp_setup_leaves_a_service_a_person_wrote_alone() {
        let lab = Machine::start("lab", &[]).await;
        let _bridge = StartedBridge(&lab.bin);
        let address = HeldAddress::claim();
        let old_server = std::net::TcpListener::bind(&*address).unwrap();
        let units = lab.sandbox.isolated.home.join(".config/systemd/user");
        let (by_hand, ours) = (
            units.join("rho-mcp.service"),
            units.join("rho-daemon-http.service"),
        );
        std::fs::create_dir_all(&units).unwrap();
        std::fs::write(
            &by_hand,
            "[Service]\nExecStart=rho mcp serve --http 127.0.0.1:1\n",
        )
        .unwrap();
        let record = lab.sandbox.isolated.rho_home().join("daemon/network.json");
        let mcp = async |args: &[&str]| {
            let args = [&["mcp"], args].concat();
            let ran = lab.sandbox_command(&args).output().await.unwrap();
            let said = String::from_utf8(ran.stderr).unwrap();
            let says_how = said.contains("systemctl --user disable --now rho-mcp.service");
            (ran.status.success(), says_how)
        };
        let setup = ["setup", "--http", &*address, "--name", "hub"];

        assert_eq!(mcp(&setup).await, (false, true));
        assert_eq!((record.exists(), ours.exists()), (false, false));

        drop(old_server);
        assert_eq!(mcp(&setup).await, (true, true));
        assert_eq!(status_of(&format!("http://{address}/mcp")).await, 401);
        assert_eq!((by_hand.exists(), ours.exists()), (true, true));

        assert_eq!(mcp(&["remove"]).await, (true, false));
        lab.sandbox
            .poll_until("the address to close", async || {
                TcpStream::connect(&*address).await.is_err().then_some(())
            })
            .await;
        assert!(!record.exists());
    }
}

/// Serves, on a loopback port, the bridge of the machine `id`, whose rho
/// says it is `version` and speaks another protocol than this one since
/// it linked: it refuses each hello. Where it listens.
async fn serve_bridge_of_another_protocol(id: &DaemonId, version: &str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let link = json!({
        "machine": {"id": id, "name": "mac"},
        "token": format!("rho_daemon_{}", "0".repeat(64)),
        "grant": {},
        "protocol": PROTOCOL_VERSION,
    });
    let machine = json!({"id": id, "version": version});
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let (link, machine) = (link.clone(), machine.clone());
            tokio::spawn(async move {
                let mut head = [0; 64];
                let count = stream.peek(&mut head).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&head[..count]).into_owned();
                if head.starts_with("GET /ws ") {
                    return refuse_hello(stream).await;
                }
                let answer = if head.starts_with("GET /machine ") {
                    machine
                } else {
                    link
                };
                // Each request is small enough to come in one read.
                let _ = stream.read(&mut [0; 8192]).await;
                let body = answer.to_string();
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes()).await;
            });
        }
    });
    address
}

/// Answers the hello that comes on `stream`, a WebSocket's, as a daemon of
/// the next protocol does.
async fn refuse_hello(stream: TcpStream) {
    let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
        return;
    };
    let Some(Ok(hello)) = ws.next().await else {
        return;
    };
    let hello: Value = serde_json::from_str(hello.to_text().unwrap()).unwrap();
    let newer = ProtocolVersion::new(PROTOCOL_VERSION.major, PROTOCOL_VERSION.minor + 1);
    let refusal = json!({
        "jsonrpc": "2.0",
        "id": hello["id"],
        "error": {
            "code": ErrorCode::VersionMismatch.code(),
            "message": "another protocol",
            "data": VersionMismatch::between(newer, PROTOCOL_VERSION),
        },
    });
    let _ = ws.send(Message::text(refusal.to_string())).await;
    // Until the other side hangs up.
    while let Some(Ok(_)) = ws.next().await {}
}

// Covers: of two linked machines whose rhos speak different protocols,
// `rho machines` names the one with the older rho as needing the update, be
// it the other or this one.
// Owner: the mesh link's state, through a real daemon dialing a stand-in
// for a bridge of another protocol.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn of_two_machines_with_different_protocols_the_older_needs_the_update() {
    let id = DaemonId::new("1b4e28ba-2fa1-11d2-883f-0016d3cca427").unwrap();
    for (version, listed) in [
        ("999.0.0", "needs update here (rho 999.0.0 there)"),
        ("0.0.1", "needs update (rho 0.0.1 there)"),
    ] {
        let lab = Machine::start("lab", &[]).await;
        let address = serve_bridge_of_another_protocol(&id, version).await;
        let pairing = CodePairing::new(
            format!("ws://{address}/ws").parse::<BridgeUrl>().unwrap(),
            format!("rho_code_{}", "0".repeat(32))
                .parse::<PairingCode>()
                .unwrap(),
            "mac",
        )
        .for_link(id.clone());
        lab.client
            .request::<MeshLink>(&MeshLinkParams::new(pairing.to_string()))
            .await
            .unwrap();
        lab.sandbox
            .poll_until(listed, async || {
                lab.said(&[]).await.contains(listed).then_some(())
            })
            .await;
    }
}
