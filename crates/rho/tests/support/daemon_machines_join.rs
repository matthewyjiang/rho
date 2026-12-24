//! Joining once through `rho machines`, the real binary, on three
//! machines in sandboxed homes, each with its own daemon and a real
//! `rho daemon serve --http` bridge on loopback (`docs/mesh.md`): linking
//! a machine with every machine one is linked with (`link --all`),
//! pairing a device with all of them (`pair --all`), the vouch setting,
//! and revoking a device or removing a machine everywhere, each with one
//! machine stopped.
//!
//! workstation is linked with mac and lab; mac links with workstation
//! by a link string, and lab with both by `link --all`. Each test prints
//! what each command said, which `--nocapture` shows as a transcript.

use std::process::Stdio;

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::MeshList, AnyPairing, CodePairing, DeviceClientId, LinkOpener, LinkState,
    LinkedMachine, MeshListParams, PairRequest, PairResponse,
};
use tokio::{
    io::{AsyncBufReadExt, BufReader, Lines},
    process::{Child, ChildStdout},
    sync::watch,
};

use super::{
    machines::{linked, Machine},
    sessions::DEADLINE,
};

/// A device's app, which redeems pairing strings with its client id.
struct App {
    id: DeviceClientId,
    name: &'static str,
    http: reqwest::Client,
}

impl App {
    fn new(id: &str, name: &'static str) -> Self {
        Self {
            id: DeviceClientId::new(id).unwrap(),
            name,
            http: reqwest::Client::builder().no_proxy().build().unwrap(),
        }
    }

    /// Redeems `pairing` at the bridge it names: the device's token there.
    async fn pair(&self, pairing: &str) -> String {
        let pairing = code_pairing(pairing);
        let paired: PairResponse = self
            .http
            .post(pairing.redeem_url())
            .json(&PairRequest::new(&pairing.code, self.name).with_client_id(self.id.clone()))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        paired.token
    }

    /// What `machine`'s bridge answers the device's `token`: 426, an
    /// upgrade wanted, for a token it takes, 401 for one it doesn't.
    async fn upgrade(&self, machine: &Machine, token: &str) -> u16 {
        let address = machine.address.as_deref().expect("a bridge");
        self.http
            .get(format!("http://{address}/ws"))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status()
            .as_u16()
    }
}

fn code_pairing(pairing: &str) -> CodePairing {
    match pairing.parse::<AnyPairing>() {
        Ok(AnyPairing::Code(pairing)) => pairing,
        other => panic!("a v2 pairing string, not {other:?}"),
    }
}

/// Expiry times include the month and day when pairing crosses midnight.
fn timeless(text: &str) -> String {
    regex::Regex::new(r"(?:[A-Z][a-z]{2} \d{1,2}, )?\d\d:\d\d")
        .unwrap()
        .replace_all(text, "HH:MM")
        .into_owned()
}

/// A `rho machines` command left running: its stdout line by line, and
/// what it said on stderr so far.
struct Running {
    child: Child,
    stdout: Lines<BufReader<ChildStdout>>,
    stderr: watch::Receiver<String>,
}

impl Running {
    fn start(machine: &Machine, args: &[&str]) -> Self {
        let mut command = machine.command(args);
        command.stdin(Stdio::null());
        let mut child = command.spawn().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap()).lines();
        let mut said = BufReader::new(child.stderr.take().unwrap()).lines();
        let (says, stderr) = watch::channel(String::new());
        tokio::spawn(async move {
            while let Some(line) = said.next_line().await.unwrap() {
                says.send_modify(|said| {
                    said.push_str(&line);
                    said.push('\n');
                });
            }
        });
        Self {
            child,
            stdout,
            stderr,
        }
    }

    /// Its next line on stdout.
    async fn line(&mut self, what: &str) -> String {
        let line = tokio::time::timeout(DEADLINE, self.stdout.next_line())
            .await
            .unwrap_or_else(|_| panic!("no {what} in time; it said:\n{}", *self.stderr.borrow()))
            .unwrap();
        match line {
            Some(line) => line,
            None => panic!(
                "rho machines ended before printing {what}; it said:\n{}",
                self.all_said().await
            ),
        }
    }

    /// Waits until it said `words` on stderr.
    async fn says(&mut self, words: &str) {
        let said =
            tokio::time::timeout(DEADLINE, self.stderr.wait_for(|said| said.contains(words)))
                .await
                .is_ok_and(|said| said.is_ok());
        assert!(said, "no {words:?}; it said:\n{}", *self.stderr.borrow());
    }

    /// All it said on stderr, once it closed it.
    async fn all_said(&mut self) -> String {
        // Fails, as it should, once the reader is done and gone.
        let closed = tokio::time::timeout(DEADLINE, self.stderr.wait_for(|_| false)).await;
        assert!(closed.is_ok(), "rho machines closes stderr");
        drop(closed);
        self.stderr.borrow().clone()
    }

    /// Whether it succeeded, and what it said on stderr, once it ends.
    async fn end(mut self) -> (bool, String) {
        let status = tokio::time::timeout(DEADLINE, self.child.wait())
            .await
            .expect("rho machines ends")
            .unwrap();
        let stderr = self.all_said().await;
        print!("{stderr}");
        (status.success(), stderr)
    }
}

/// `rho machines ARGS` on `machine`, called `name`, as the transcript
/// shows it: its stdout, which it must succeed.
async fn said(machine: &Machine, name: &str, args: &[&str]) -> String {
    let said = machine.said(args).await;
    println!("{name}$ rho machines {}\n{said}", args.join(" "));
    said
}

/// The machines linked with `machine`, as its daemon lists them.
async fn listed(machine: &Machine) -> Vec<LinkedMachine> {
    machine
        .client
        .request::<MeshList>(&MeshListParams::default())
        .await
        .unwrap()
        .machines
}

/// Waits until `machine` lists the one called `name` in a state `ready`
/// takes.
async fn wait_state(machine: &Machine, name: &str, ready: impl Fn(&LinkedMachine) -> bool) {
    machine
        .sandbox
        .poll_until(&format!("{name} in the state waited for"), async || {
            listed(machine)
                .await
                .iter()
                .any(|listed| listed.name == name && ready(listed))
                .then_some(())
        })
        .await;
}

/// Online, and said whether it takes this machine's vouches: the link
/// carries calls both ways.
fn online(machine: &LinkedMachine) -> bool {
    matches!(machine.state, LinkState::Online { .. }) && machine.vouch_accepted.is_some()
}

fn stopped(machine: &LinkedMachine) -> bool {
    matches!(machine.state, LinkState::Asleep { .. })
}

/// Stops rho on `machine`, its bridge and then its daemon, once each of
/// `peers` keeps a connection `machine` dialed, which doesn't cross its
/// bridge, so its goodbye reaches them; and waits until they show it
/// stopped. Its bridge goes first because, serving a peer's dial while no
/// daemon runs, it starts one: so `machine` stays stopped until
/// [`start_rho`].
async fn stop_rho(machine: &mut Machine, name: &str, peers: &[&Machine]) {
    machine.stop_bridge().await;
    for peer in peers {
        wait_state(peer, name, |listed| {
            online(listed) && listed.opened_by == Some(LinkOpener::Peer)
        })
        .await;
    }
    machine.stop_daemon().await;
    for peer in peers {
        wait_state(peer, name, stopped).await;
    }
}

/// Starts rho on `machine` again, its daemon and then its bridge, once
/// [`stop_rho`] stopped it.
async fn start_rho(machine: &mut Machine) {
    machine.start_daemon().await;
    machine.start_bridge().await;
}

/// workstation and lab, linked by a link string, each listing the other
/// online.
async fn two() -> (Machine, Machine) {
    let (workstation, lab) =
        tokio::join!(Machine::listening("workstation"), Machine::listening("lab"));
    let minted: serde_json::Value =
        serde_json::from_str(&workstation.said(&["link", "--json"]).await).unwrap();
    lab.said(&["link", minted["pairing"].as_str().unwrap()])
        .await;
    wait_state(&workstation, "lab", online).await;
    wait_state(&lab, "workstation", online).await;
    (workstation, lab)
}

/// How lab joined in [`three`]: the link string workstation minted for
/// it, and what `rho machines link STRING --all` printed.
struct Joined {
    string: String,
    said: String,
}

/// workstation, linked with mac by a link string, and lab, linked with
/// both by `rho machines link STRING --all`, every link online; and how
/// lab joined.
async fn three() -> (Machine, Machine, Machine, Joined) {
    let (workstation, mac, lab) = tokio::join!(
        Machine::listening("workstation"),
        Machine::listening("mac"),
        Machine::listening("lab"),
    );
    let link_string = async || {
        let minted: serde_json::Value =
            serde_json::from_str(&workstation.said(&["link", "--json"]).await).unwrap();
        minted["pairing"].as_str().unwrap().to_owned()
    };
    mac.said(&["link", &link_string().await]).await;
    wait_state(&workstation, "mac", online).await;
    wait_state(&mac, "workstation", online).await;
    let string = link_string().await;
    let joined = Joined {
        said: said(&lab, "lab", &["link", &string, "--all"]).await,
        string,
    };
    for (machine, other) in [(&lab, "mac"), (&lab, "workstation"), (&mac, "lab")] {
        wait_state(machine, other, online).await;
    }
    wait_state(&workstation, "lab", online).await;
    (workstation, mac, lab, joined)
}

/// Runs `rho machines pair --all` on workstation for `app`, which redeems
/// each string it prints as it prints it, the first at workstation; then
/// `early` machines' strings, then runs `meanwhile` with the command, then
/// `late` machines' strings. The device's tokens in that order, whether the command
/// succeeded, and what it said on stderr.
async fn pair_all(
    workstation: &Machine,
    app: &App,
    (early, late): (usize, usize),
    meanwhile: impl AsyncFnOnce(&mut Running),
) -> (Vec<String>, bool, String) {
    let mut pairing = Running::start(workstation, &["pair", "--all"]);
    let here = pairing.line("the pairing string").await;
    let mut tokens = vec![app.pair(&here).await];
    let paired = pairing.line("which device paired").await;
    assert_eq!(paired, format!("paired {}", app.name));
    println!("workstation$ rho machines pair --all\n{here}\n{paired}");
    for _ in 0..early {
        tokens.push(app.pair(&pairing.line("a machine's string").await).await);
    }
    meanwhile(&mut pairing).await;
    for _ in 0..late {
        tokens.push(
            app.pair(&pairing.line("a late machine's string").await)
                .await,
        );
    }
    let (succeeded, stderr) = pairing.end().await;
    (tokens, succeeded, stderr)
}

// Covers: a pending `pair --all` must not print a fresh code after a
// revoke, even when the linked machine has already processed the revoke.
// Owner: the machines CLI's retry across a bridge outage.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pair_all_stops_vouching_when_the_local_pairing_is_revoked() {
    let (workstation, mut lab) = two().await;
    lab.stop_bridge().await;
    wait_state(&workstation, "lab", online).await;

    let mut pairing = Running::start(&workstation, &["pair", "--all"]);
    let phone = App::new("phone-app", "Phone");
    phone.pair(&pairing.line("local code").await).await;
    pairing.line("paired device").await;
    pairing.says("waiting for a bridge").await;
    workstation
        .said(&["unpair", "Phone", "--everywhere", "--yes"])
        .await;
    workstation
        .sandbox
        .poll_until("lab to revoke the device", async || {
            let listed: serde_json::Value =
                serde_json::from_str(&workstation.said(&["list", "--json"]).await).unwrap();
            listed.get("revokes").is_none().then_some(())
        })
        .await;
    lab.start_bridge().await;
    let printed = tokio::time::timeout(DEADLINE, pairing.stdout.next_line())
        .await
        .unwrap()
        .unwrap();
    assert_eq!((printed.is_some(), pairing.end().await.0), (false, false));
}

// Covers: a pending `pair --all` waits while this machine's own bridge is
// down, and goes on once it is back, printing the linked machine's string.
// Owner: the machines CLI's retry across a local bridge outage.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pair_all_waits_for_this_machines_own_bridge() {
    let (mut workstation, mut lab) = two().await;
    stop_rho(&mut lab, "lab", &[&workstation]).await;
    let mut pairing = Running::start(&workstation, &["pair", "--all"]);
    let phone = App::new("phone-app", "Phone");
    phone.pair(&pairing.line("local code").await).await;
    pairing.line("paired device").await;
    pairing.says("waiting for lab").await;

    workstation.stop_bridge().await;
    start_rho(&mut lab).await;
    pairing.says("waiting for a bridge").await;
    workstation.start_bridge().await;

    let on_lab = phone.pair(&pairing.line("lab's string").await).await;
    assert_eq!(
        (phone.upgrade(&lab, &on_lab).await, pairing.end().await.0),
        (426, true)
    );
}

// Covers: `rho machines link STRING --all` links lab with workstation,
// then with mac, which workstation is linked with, saying so. `pair
// --all` on workstation, while rho is stopped on lab, pairs the device
// there, prints mac's string for it, says it waits for lab and why, then,
// lab connected again but its bridge not running yet, that it waits for
// that and what to do, and prints lab's once lab's bridge is back: the device redeems each at that
// machine's own bridge, and each token works. The same `link STRING
// --all` again only says lab is linked with both, with `--json` too. Once mac turns vouches off,
// the next device gets lab's string and a line naming mac, why and what
// to do, and the command fails.
// Owner: the machines CLI's join, through three real daemons and bridges.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_and_a_machine_join_every_machine_through_one() {
    let (workstation, mac, mut lab, joined) = three().await;
    stop_rho(&mut lab, "lab", &[&workstation, &mac]).await;

    let phone = App::new("matts-phone-0001", "Phone");
    let (tokens, paired_all, said_while_pairing) =
        pair_all(&workstation, &phone, (1, 1), async |pairing| {
            // lab's daemon connects before its bridge runs.
            lab.start_daemon().await;
            pairing.says("waiting for a bridge").await;
            lab.start_bridge().await;
        })
        .await;
    let mut answers = Vec::new();
    for (machine, token) in [&workstation, &mac, &lab].into_iter().zip(&tokens) {
        answers.push(phone.upgrade(machine, token).await);
    }
    let joined_again = said(&lab, "lab", &["link", &joined.string, "--all"]).await;
    let joined_json: serde_json::Value =
        serde_json::from_str(&lab.said(&["link", "workstation", "--all", "--json"]).await).unwrap();

    let vouches_off = said(&mac, "mac", &["allow-vouched", "off"]).await;
    let tablet = App::new("matts-tablet-0001", "Tablet");
    let (_, tablet_paired_all, said_for_tablet) =
        pair_all(&workstation, &tablet, (1, 0), async |_| {}).await;

    assert_eq!(
        (
            joined.said,
            joined_again,
            [
                &joined_json["machine"]["name"],
                &joined_json["already_linked"],
                &joined_json["others"][0]["machine"]["name"],
                &joined_json["others"][0]["result"],
                &joined_json["others"][0]["link"]["name"],
            ]
            .map(Clone::clone),
            paired_all,
            timeless(&said_while_pairing),
            answers,
            vouches_off,
            tablet_paired_all,
            timeless(&said_for_tablet),
        ),
        (
            format!(
                "{}linked lab and mac\neach new link may start sessions both ways, up to bypass, in any folder; change what one may do here with `rho machines allow <machine>`\n",
                linked("lab", "workstation")
            ),
            "lab and workstation were linked already\nlab and mac were linked already\n".to_owned(),
            [
                serde_json::json!("workstation"),
                serde_json::json!(true),
                serde_json::json!("mac"),
                serde_json::json!("already_linked"),
                serde_json::json!("mac"),
            ],
            true,
            "\
scan it in Rho on the phone, or paste the string there; it works once, until HH:MM
waiting for a device… (Ctrl+C stops waiting; the string stays good until HH:MM)
adding Phone to the machines workstation is linked with: lab, mac
waiting for lab (rho stopped there since HH:MM) to come online; Phone gets its string then (Ctrl+C stops waiting)
mac: give Phone this string; it works once, until HH:MM
waiting for a bridge to add Phone to lab: lab: no bridge that records which credential store it reads its tokens from runs on this rho home, so a device could not redeem a pairing code here; start the bridge, or restart it if it runs an earlier rho, or set one up with `rho daemon bridge setup`; Phone gets its string once a bridge can hand one out (Ctrl+C stops waiting, as when you pair by hand instead)
lab: give Phone this string; it works once, until HH:MM
"
            .to_owned(),
            vec![426, 426, 426],
            "this machine doesn't accept devices vouched for by linked machines; turn it on with `rho machines allow-vouched on`\n".to_owned(),
            false,
            "\
scan it in Rho on the phone, or paste the string there; it works once, until HH:MM
waiting for a device… (Ctrl+C stops waiting; the string stays good until HH:MM)
adding Tablet to the machines workstation is linked with: lab, mac
lab: give Tablet this string; it works once, until HH:MM
could not add Tablet to mac: mac doesn't accept devices vouched for by linked machines; pair directly on mac
Error: could not add Tablet to mac, as said above
"
            .to_owned(),
        )
    );
}

// Covers: `rho machines unpair DEVICE --everywhere` on workstation, while
// rho is stopped on lab, revokes the device there and on mac at once and
// says it asked both; `rho machines` lists the revoke pending on lab,
// stopped, until lab is back, which then revokes it too. `unlink MACHINE
// --everywhere` then removes lab from workstation and from mac, and lab,
// connected to both, forgets them.
// Owner: the machines CLI's everywhere, through three real daemons and
// bridges.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_and_a_machine_leave_every_machine_from_one() {
    let (workstation, mac, mut lab, _) = three().await;
    let phone = App::new("matts-phone-0001", "Phone");
    let (tokens, _, _) = pair_all(&workstation, &phone, (2, 0), async |_| {}).await;
    stop_rho(&mut lab, "lab", &[&workstation, &mac]).await;

    let revoked = said(
        &workstation,
        "workstation",
        &["unpair", "Phone", "--everywhere", "--yes"],
    )
    .await;
    let at_workstation = phone.upgrade(&workstation, &tokens[0]).await;
    workstation
        .sandbox
        .poll_until("mac to say it revoked the device", async || {
            let listed: serde_json::Value =
                serde_json::from_str(&workstation.said(&["list", "--json"]).await).unwrap();
            (listed["revokes"][0]["pending_on"].as_array()?.len() == 1).then_some(())
        })
        .await;
    let at_mac = phone.upgrade(&mac, &tokens[1]).await;
    let pending = said(&workstation, "workstation", &[]).await;
    start_rho(&mut lab).await;
    workstation
        .sandbox
        .poll_until("lab to revoke the device", async || {
            let listed: serde_json::Value =
                serde_json::from_str(&workstation.said(&["list", "--json"]).await).unwrap();
            listed.get("revokes").is_none().then_some(())
        })
        .await;
    let at_lab = phone.upgrade(&lab, &tokens[2]).await;

    // lab forgets each machine that is connected to it as that one unlinks
    // it; it lists any other as having unlinked it, until a person there
    // unlinks that one too.
    for machine in [&workstation, &mac] {
        wait_state(machine, "lab", online).await;
    }
    let removed = said(
        &workstation,
        "workstation",
        &["unlink", "lab", "--everywhere", "--yes"],
    )
    .await;
    let last = std::sync::Mutex::new(String::new());
    let seen = || format!(", which last listed {}", last.lock().unwrap());
    workstation
        .sandbox
        .poll_until_seeing(
            "mac and lab to unlink each other, and say so",
            seen,
            async || {
                let (on_mac, on_lab) = (listed(&mac).await, listed(&lab).await);
                let listed: serde_json::Value =
                    serde_json::from_str(&workstation.said(&["list", "--json"]).await).unwrap();
                *last.lock().unwrap() = format!(
                    "on mac: {on_mac:?}; on lab: {on_lab:?}; removals: {}",
                    listed["removals"]
                );
                (on_mac.iter().all(|machine| machine.name != "lab")
                    && on_lab.is_empty()
                    && listed.get("removals").is_none())
                .then_some(())
            },
        )
        .await;

    assert_eq!(
        (
            revoked,
            at_workstation,
            at_mac,
            timeless(pending.split_once("\n\n").map_or("", |(_, pending)| pending)),
            at_lab,
            removed,
            listed(&workstation)
                .await
                .into_iter()
                .map(|machine| machine.name)
                .collect::<Vec<_>>(),
        ),
        (
            "revoked Phone here; asked lab and mac to revoke it too, each as soon as it is connected; `rho machines` lists those that haven't yet\n".to_owned(),
            401,
            401,
            "revoking Phone everywhere\n  waiting for lab, rho stopped there since HH:MM\n".to_owned(),
            401,
            "unlinked lab; lab forgot this machine too; asked mac to unlink it too, each as soon as it is connected; `rho machines` lists those that haven't yet\n".to_owned(),
            vec!["mac".to_owned()],
        )
    );
}
