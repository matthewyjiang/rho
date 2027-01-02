---
title: Machines
---

When you run Rho on more than one computer, say a workstation and a laptop, you can **link** the two machines. A link is made once, by a person, and works both ways: each machine keeps a record of the other, a credential to reach it with, and what the other may do on it. Agents on either machine will then start and talk to sessions on the other.

Two machines are linked, listed, unlinked, and told what the other may do with `rho machines`, or with `/machines` in the terminal ([In the terminal](#in-the-terminal)). Linked machines stay connected, an agent's `sessions` tool drives the other machine's sessions ([Driving another machine's sessions](#driving-another-machine-s-sessions)), and a session there tells the session here that started or prompted its turn how that turn ended, as a session on the same machine does ([Hearing from the other machine](#hearing-from-the-other-machine)). Daemons advertise linking to clients in their [features](/protocol#linking-machines). The Machines page in Rho UI comes in a later release.

## Words

- A **machine** is a computer running Rho, named by its daemon's id, which stays the same across restarts, upgrades and a renamed host, and by its name, the host name unless you rename it with `rho machines rename`. **This machine** is the one you're on.
- Two machines are **linked** once a person links them, and **unlinked** when either forgets the other.
- A **device**, such as a phone, is paired with one machine's [bridge](/bridge). It isn't a machine and doesn't run Rho.

## Linking two machines

From the machine you're on, link another you can ssh to, once:

```console
mac$ rho machines link workstation
over ssh to workstation
linked mac and workstation
  workstation may start sessions here, up to bypass, in any folder
  mac may start sessions on workstation, up to bypass, in any folder (set on workstation)
change what workstation may do here with `rho machines allow workstation`
```

ssh is used only for this: rho on the other machine prints a one-time **link string**, which this machine redeems. If the shell can't find `rho` on its `PATH`, Rho makes a second ssh call to look in `~/.local/bin` and mise's shims. To skip the search, give the path there, for example `--rho /opt/rho/bin/rho`.

Without ssh between the two, print a link string on one and paste it on the other. It works once, within 10 minutes:

```console
workstation$ rho machines link
paste this on the other machine with `rho machines link <string>`
it works once, until 01:43
rho_pair_2_eyJ1cmwiOiJ3czovLzEwMC43NS41NC4yMzk6ODc2Ni93cyIsImNvZGUiOiJyaG9fY29kZV9hOWYz…
waiting for a machine… (Ctrl+C stops waiting; the string stays good until 01:43)
linked workstation and mac

mac$ rho machines link rho_pair_2_eyJ1cmwiOi…
linked mac and workstation
…
```

`rho machines link --json` prints the string and when it expires as JSON, and doesn't wait. With `--all`, `--json` instead prints one document: the machine linked, then what came of each machine it's linked with.

### In the terminal

`/machines` does the same without leaving Rho. `Link machine…` lists the hosts your ssh config names, takes any other host or a link string, and shows a link string for a machine you can't ssh to. For a host, it then asks whether to link the new machine with this one only, or with every machine this one is linked with too. A link string shown here comes with `--all`, which links it with all of them: leave that out for this one only. A link string you enter links with this machine only. Linking a host with every machine has rho on the new machine run `rho machines link <this machine> --all --json`, so it needs a rho there that takes the two together.

ssh can't ask you anything there, so what it would ask becomes a page with what to do:

- **A host key ssh doesn't know** shows as its fingerprint. Rho adds the key to `~/.ssh/known_hosts` only once you trust it. It offers this only when no `known_hosts` file lists the host, and only when ssh would ask and write to that file itself: with `StrictHostKeyChecking yes`, a `KnownHostsCommand` or another `UserKnownHostsFile`, use `ssh` or a link string instead.
- **A host key that changed** can't be accepted from Rho. Find out why it changed first.
- **A rejected ssh key**: Rho copies the `ssh-copy-id` command, for you to run in another terminal. ssh in Rho never asks for a password or a key's passphrase, so load a key with a passphrase in `ssh-agent`.
- **No rho there, or one that's too old**: Rho copies the command to run on that machine.

Closing the page doesn't stop a link: it ends in the conversation, and `/machines` lists it until you've seen how it ended. A machine that was asleep isn't linked later by itself. Open the row and press `Enter` to try again.

`Enter` on a linked machine shows what each may do on the other. There you change what it may do here, as [`rho machines allow`](#what-a-linked-machine-may-do-here) does, and unlink it.

### Both machines listen

Either machine reaches the other on its [bridge](/bridge), so linking turns the bridge on on every machine it runs on, the one that prints the string and the one that redeems it, unless it already listens. It sets the bridge up as `rho daemon bridge setup` does: on the machine's Tailscale or NetBird address, port 8766, with the [service](/daemon#service) that keeps Rho running after a reboot. That needs no token and prints nothing more, but the first time it says where other machines now reach the machine, and anything that keeps the bridge from running after a logout or a reboot, such as systemd linger it could not turn on, or a firewall that blocks the bridge, on macOS ([The macOS firewall](/bridge#the-macos-firewall)) or Windows ([Windows Firewall](/bridge#windows-firewall)), which it checks every time. When something on a machine has to be enabled first, linking stops and says what:

```console
mac$ rho machines link workstation
Error: could not link workstation: connect mac to Tailscale or NetBird (Tailscale: not installed; NetBird: state Disconnected), or run `rho daemon bridge setup --http <address>`
```

The other reasons are another program on the bridge's port, a bridge service file you saved by hand, a bridge set up by a rho before 3.12, which did not record where it listens (run `rho daemon bridge setup` again, with the flags you set it up with), a bridge set up on an address the machine no longer has, as when Tailscale is down or gave it another address, and, on an OS rho can't run a service on, one with none of systemd, launchd and Task Scheduler, no bridge serving other machines. Rho never replaces a bridge it can't read. A bridge you set up yourself with `rho daemon bridge setup`, on any address, counts as listening. On Windows, Rho starts at your login, so a Windows machine listens once you've logged in ([On Windows](/bridge#on-windows)). On an OS rho can't run a service on, run the bridge [by hand](/bridge#by-hand) on the machine's Tailscale or NetBird address: once it serves there, it counts as listening too, and one on loopback alone doesn't, since other machines can't reach it.

Whether the bridge listens, rho learns on the machine from the bridge's own record, and from one connection to it, for at most 5 seconds, which overrules the record only when refused or when nothing holds the port. Some overlays, such as NetBird on macOS, don't route a machine's own address back to it, so that connection never completes. Then linking and pairing go on, and say on stderr that this machine could not reach its bridge, which other machines may still reach ([This machine can't reach its own bridge](/bridge#own-address)).

### What linking does

A person's app does the same over the protocol:

1. On one machine, it calls `rho/mesh/listen`, then `rho/mesh/link_code`. That answers a `rho_pair_2_…` string, good once, for 10 minutes.
2. On the other machine, it calls `rho/mesh/listen`, then `rho/mesh/link` with that string.

The redeeming machine first checks that the bridge answers as the machine the string names, and sends nothing of its own until it does. The two then hand each other a token, each its own, to reach the other's bridge with, and tell each other what the other may do. Both now list each other.

A link string is not a device's pairing string, and neither works as the other: a phone can't pair with a link string, and a machine can't link with a phone's string. Each says so.

Two machines that are linked can't link again until both have unlinked each other. A machine's id is no secret, so this keeps whoever holds a link string from taking over another machine's link by claiming its id. A link that never finished, as when the other machine refused the answer or went away, isn't listed, and linking again replaces it.

If a machine you link with already goes by the name of another linked machine, this machine calls the new one by that name with `-2`, `-3`, and so on added.

Linking, unlinking, changing what a machine may do, turning its bridge on and renaming it all act for a person: an agent's connection can't do any of them.

### When linking hangs

Each machine waits up to 10 seconds to connect and up to 30 seconds for each answer. `rho machines link HOST` also gives ssh 10 seconds to connect, overriding `ConnectTimeout` in your ssh config, and stops ssh after 222 seconds to allow time for a password prompt. If a step times out, the message says what to check. The two machines use the same limits once linked.

When the other machine takes no connection, it's off, asleep, or not on the network this one reaches it on:

```console
mac$ rho machines link rho_pair_2_eyJ1cmwiOi…
Error: could not link workstation: can't connect; check that the other machine is awake and online
```

A Windows machine whose firewall blocks its bridge looks the same, because Windows Firewall drops the connection without a word. `rho machines link` on that machine says whether it does, and what to allow ([Windows Firewall](/bridge#windows-firewall)). The two can still link if the Windows machine is the one that dials: run `rho machines link` there, with this machine's name or a string this machine prints.

When it takes the connection and then answers nothing, something on that machine drops what reaches its bridge, most often a firewall. On macOS, the application firewall does this to a rho it hasn't been told to allow, even over Tailscale or NetBird ([The macOS firewall](/bridge#the-macos-firewall)):

```console
mac$ rho machines link rho_pair_2_eyJ1cmwiOi…
Error: could not link workstation: it connected but didn't answer the first request; check its firewall with `rho machines link` there; on a Mac, `sudo /usr/libexec/ApplicationFirewall/socketfilterfw --add "$(command -v rho)"` and `sudo /usr/libexec/ApplicationFirewall/socketfilterfw --unblockapp "$(command -v rho)"` allow Rho
```

Allow it, then link again with a new string.

## What a linked machine may do here

Each machine decides what each linked machine may do **on it**, and enforces it. It reads as a sentence: "mac may start sessions here, up to Bypass, in any folder."

- **Start sessions**: start, prompt, cancel and answer sessions here. Without it, the machine may only list, read, search and wait for them. Your Rho chat with the [bot](/bot) here is never among them. Links get session control only, never terminals, files, settings or secrets, with two exceptions. One is the settings a person shares between their machines, once a person turned sharing on here ([Shared settings](#shared-settings)). The other is the other machine's [bot](/bot#folders-it-can-read): it may read the folders its owner chose for a channel, only where that machine may start sessions. They pair no device beyond vouching for one, which this machine accepts only while the link may do all a new link may ([Vouching for a device](#vouching-for-a-device)).
- **Up to** a permission mode: the most permissive mode a session it starts here runs in. From least to most permissive, the modes are Plan, Supervised, Allow edits, Auto and Bypass. A session it starts opens in the lower of the mode it would have had and this one. A start may ask for a mode, but only one no more permissive than the mode the session would open in; a looser one is refused.
- **In** folders: any folder, or only the folders you name on this machine, each with everything under it.

A new link may start sessions, up to **Bypass**, in **any folder**, both ways, so a build you start on the other machine never stops for an approval. Lower it on the machine that keeps it:

```console
workstation$ rho machines allow mac --up-to allow_edits --folder ~/src --folder ~/work
mac may start sessions here, up to allow_edits, in ~/src and ~/work
workstation$ rho machines allow mac --any-folder
mac may start sessions here, up to allow_edits, in any folder
workstation$ rho machines allow mac --no-sessions
mac may only list, read and wait for sessions here
```

What you don't name stays as it was, and `allow` without `--no-sessions` lets the machine start sessions again. A folder must exist on this machine. Apps use `rho/mesh/grant/update`, which also changes only what it names. Each machine also shows what the other lets it do there, as the other last reported it, marked "set on" the other; only the other machine can change that.

A linked machine reaches this one over the link the two keep ([Staying connected](#staying-connected)), and each of its calls is checked against what it may do then, so a change applies to its next call: a session it starts outside its folders, or with session control off, is refused, one that would open above its mode opens at it, and a session a person here raised above its mode is out of its reach until lowered. Folders limit where its sessions work, not what it reads: it still lists, reads and searches every session here that a session of this machine would, and a session's tools aren't sandboxed to its folders. It shows in `rho/device/list` as a peer. Each machine also shows what the other lets it do there, as the other last reported it; only the other machine can change that.

## Driving another machine's sessions

An agent names the other machine with its `sessions` tool: `new` takes `machine`, and the session it starts there comes back as `mac:<id>`, which `prompt`, `cancel`, `done`, `wait`, `read` and `answer` take. `list` and `search` take `machine`, or `"*"` for every machine. See [Sessions on another machine](/sessions#sessions-on-another-machine).

If you chose Plan for a session's children, a child it starts on a linked machine opens in **at most** Plan, even if that machine and the link both allow Bypass. The same goes for an inherited choice. The other machine uses its own settings within that limit. If the runtime offers no mode within it, the start fails.

The limit goes with the start, not with later prompts. It also limits sessions the child starts there. Changing the starter's choice later doesn't reach a child already on another machine. A person there can still raise the child's own mode.

The other machine holds each call to what it lets this one do. A session it starts for this machine carries this machine as its **origin**: it and every session it starts may use sessions on their own machine only, within the grant's folders and mode. So links never chain: a session one machine started on a second can't reach a third, or back. This machine keeps a record of each session its sessions started on another, in `daemon/remote-children.json` in its rho home, and lists them with its own sessions, so a client shows a worker on an asleep machine under the session that started it.

A call to a machine whose link is down fails at once with why the two aren't connected, as `rho machines` lists it.

### From outside a session

A caller of this machine's session control with no session here, an outside agent holding one of its MCP server tokens, starts a session on another machine as **this machine**, via its token. Every [`rho mcp serve`](/mcp-server) call runs in this machine's daemon, so one server reaches every machine this one links: a token reaches the machines its `--machine` names, in the folders named there ([Linked machines](/mcp-server#linked-machines)), and a server over stdio reaches them as the person on this machine, who can't start a session there with no session of their own. This replaces MCP server remotes, which are deprecated ([From remotes to linked machines](/mcp-server#from-remotes-to-linked-machines)). The other machine lists the session as started by this machine, via the token's name, which is only a label, so a client can show it as "from mac · grok". It holds the session to the same grant as one a session of this machine starts, origin and depth included, and lets this machine answer its questions. Its turns wait for a slot in that machine's agent budget, as those of every session a linked machine starts do. No notice of its turns comes back, as there's no session here to hear it: the caller learns how each turn ended by waiting on it. This machine lists the session under the token instead of under a session, even while the other machine sleeps.

A caller with neither a session nor a token can't start sessions on another machine.

The daemon takes what a caller on its own socket says it may do: any process of this machine's user can drive the sessions this machine's links reach, within each link's grant, as `rho mcp serve` does. So a session here whose permission mode lets it run commands can reach the machines this one links, whatever its own grant says. Give a link only what you'd give such a session.

## Hearing from the other machine

While the machines are connected, the machine that started a session follows its job. Its session list shows the current title, state and job, including a question or approval waiting on the other machine. This gives no additional right to answer it. Only sessions started directly by this machine are followed, not their own children.

If the other machine sleeps, the last row stays. After a restart only the basic details remain until the machines reconnect: the job's identity and times, title, agent, runtime and state. A job that disappears from the other machine's list loses its details here, but the session stays listed with its last title and state. The other machine may have unloaded it or made it private, so even a deleted session can leave a row behind. An older version still updates the row through session control and notices.

A session on the other machine tells a session here how its turn ended, as a session on this machine would ([Sessions other sessions start](/daemon#sessions-other-sessions-start)):

- the session whose `new` or `prompt` started the turn hears how it ended, and a session that reports to its starter tells the session here that started it each report it made, or that it stopped without a report;
- a question the session there asks reaches the session here that started it, which may answer it with `sessions answer mac:<id>`, unless a person answers first;
- a session here that prompted the other machine's session without starting it hears how that turn ended, never a report.

The notice names the session as `mac:<id>`, which the `sessions` tool takes back, and it wakes the session here as any notice does. A session here that is waiting to hear of a turn it started there stays loaded and at work until it does. This machine's list of the sessions its sessions started there also shows the state each last told.

Each notice is told **exactly once**, whatever goes wrong between the two:

| What happens | What the session here hears |
| --- | --- |
| The link drops while the turn there runs, or the other machine sleeps | The turn's end, once the two are connected again |
| This machine's daemon restarts before it heard | The turn's end, once the two are connected and the session here loads again |
| The other machine's daemon stops or restarts mid-turn, otherwise | `interrupted`, as a restart ends a turn on one machine |
| The other machine's daemon restarts in place mid-turn, in a session whose client there takes the daemon's turns, such as its TUI | The continued turn's end, once that client attaches again; `interrupted` should another turn start first or the turn not continue |
| Either machine unlinks the other | `detached`: "mac unlinked this machine" or "this machine unlinked mac", once, for each session still at work there; the list shows it detached |

The other machine keeps each notice it owes this one in `daemon/mesh-outbox.json` in its rho home until this machine says it kept it, and sends them in order whenever the two are connected. This machine keeps each it took in `daemon/mesh-received.json` until a turn of the session it is for took it, so a restart on either side neither loses a notice nor tells it twice. Notices owed to a machine that was unlinked are dropped, which the daemon logs. A machine is heard only of the turns this machine's sessions asked of it: a notice for a session here that didn't start or prompt the session it tells of is dropped, whatever the link lets that machine do.

Some things aren't told across machines yet: that a session watching pull requests can't be woken for them after the other machine's daemon restarted, as one last opened by an earlier rho, and the turns a session here was waiting on once this machine's daemon restarted, which still tell it when they end but no longer keep it at work meanwhile. A notice for a session here that never loads again stays in `daemon/mesh-received.json`.

## Seeing and unlinking machines

`rho machines` lists this machine, where other machines reach its bridge as set up, each machine linked with it, whether the two are connected, and what each of the two may do on the other, and the devices paired with it:

```console
workstation$ rho machines
workstation (this machine)   reached at ws://100.75.54.239:8766/ws
├─ mac                       online · 182 ms
│    mac may start sessions here, up to bypass, in any folder
│    workstation may start sessions on mac, up to auto, in /Users/m/src (set on mac)
└─ Matthew's iPhone          device · ios · connected · push
```

Under this machine, it says whether this machine accepts devices the others vouch for ([Vouching for a device](#vouching-for-a-device)). A device it knows is on other machines too says so (`also on mac`). Below the tree, it lists what this machine revoked or removed everywhere that some machines haven't done yet, and what to do about each ([Revoking a device everywhere](#revoking-a-device-everywhere), [Removing a machine from every machine](#removing-a-machine-from-every-machine)).

`rho machines show mac` adds its id, where this machine reaches it, and when the two were linked. Both take `--json`, which prints the records apps read: `rho/mesh/list` lists the machines, `rho/device/list` the devices, and `rho/device/revokes` the revokes still pending.

```console
workstation$ rho machines unlink mac
unlink mac? it can no longer start or drive sessions here, and this machine forgets how to reach it [y/N] y
unlinked mac; mac forgot this machine too
```

`--yes` skips the question. Unlinking (`rho/mesh/unlink`) forgets a linked machine and revokes the token it reaches this machine with. When the two are connected, the other machine hears of it at once and forgets this one too. When they aren't, as while the other is asleep, it learns the next time it reaches this one: its token is refused, and it lists this machine as `unlinked by workstation`. Unlink it there too, and the two can link again:

```console
workstation$ rho machines unlink mac --yes
unlinked mac; mac shows this machine as unlinked once the two connect, until you run `rho machines unlink 67e55044-10b1-426f-9247-bb680e5fe0c8` there
```

## Updating linked machines

When a linked machine's Rho is too old to connect, opening `rho` in a terminal offers once to update it. Each row shows where ssh will connect (such as `node0 · me@node0`), using the matching host from your ssh config or the machine's bridge address. Rho first verifies that the host is the linked machine, then runs `rho update` there (installing the beta if this machine is on it, or Stable otherwise). The machine reconnects once nothing is running there.

Because ssh runs non-interactively, it can't prompt for a password or confirm an unknown host key; if that happens, the page shows the command to run instead. If you choose **Not now**, Rho won't ask again until the Rho version on either machine changes.

## Staying connected

Two linked machines keep one connection up between them, which carries what each asks of the other both ways. Whichever reaches the other dials: each dials the other whenever the two aren't connected and it knows where the other's bridge is, waiting 2 seconds after a failed try, then twice as long after each, up to a minute, for as long as the two are linked. A machine whose bridge the other doesn't know, as one linked before it listened, is listed with `mac dials`: only it reaches the other. Before it sends its token, a machine asks the bridge it dials which machine it serves, so an address another rho machine took since never gets the token. That check trusts the answer: keep bridges on a network only your machines reach, such as your tailnet. When both dial at once, they keep the connection the machine with the lower id opened. What already runs on the other finishes there first, for up to 2 minutes, then it closes.

The connection is one direction's two WebSockets: the machine that dials opens the other's `/ws`, where it calls the other, and its `/peer`, where the other calls it. So it reaches as far as one connection does, as when only one of the two can reach the other.

Each machine lists the other as:

- **online**, with the round trip of the last ping, taken every 30 seconds;
- **connecting**, until the two first connect since the daemon started, the two linked or the other's bridge changed, or a try fails;
- **asleep since …**, from when it said it was going to sleep, as Rho does on Linux and macOS just before the machine sleeps, or **rho stopped there since …**, when its daemon said it was stopping, until the two connect again, or until it still answers 45 seconds later, as when its goodbye arrived late;
- **unreachable since …**, when it went quiet without saying why: its bridge stopped, it crashed or lost power, or the network between the two is down. A connection whose ping goes unanswered for a minute counts as down, so a machine that went quiet shows unreachable within about 90 seconds;
- **needs update**, when the two's Rhos can't keep a link and the other's is the older one, or **needs update here**, when this machine's is; linking two machines whose Rhos speak different protocols is refused the same way, with "update rho on mac". Opening `rho` in a terminal offers once to [update older linked machines](#updating-linked-machines);
- **unlinked by …**, when the other refuses this machine's token, as once it unlinked this machine while the two were apart.

Each machine also tells the other what it lets it do as soon as they connect and whenever it changes, so the "set on mac" half shows the change, even one made while the two were apart. `rho machines list --json` and `rho/mesh/list` show when the other last reported it, which machine opened the connection, and when it was last heard from.

When the two machines are on Tailscale or NetBird and this machine knows the other's bridge, `rho machines` also says whether their connection goes **direct** between them or is **relayed** through one of the overlay's servers, which makes each round trip longer, as the overlay on this machine reports it every minute:

```console
├─ mac                       asleep since 01:12 · relayed
```

## Devices

A device, such as a phone, pairs with this machine's bridge, which pairing turns on as linking does:

```console
workstation$ rho machines pair
scan it in Rho on the phone, or paste the string there; it works once, until 01:43
█▀▀▀▀▀█ ▄▀▄▄ █▀▀▀▀▀█
…
rho_pair_2_eyJ1cmwiOiJ3czovLzEwMC43NS41NC4yMzk6ODc2Ni93cyIsImNvZGUiOiJyaG9fY29kZV8…
waiting for a device… (Ctrl+C stops waiting; the string stays good until 01:43)
paired iPhone (ios)
workstation$ rho machines unpair iPad
unpaired iPad
```

`--name` names the device's token instead of letting the device name itself, and `--json` prints the string and when it expires without waiting. The QR code shows only in a terminal. A device's pairing string isn't a link string: `rho machines link` refuses it and says where to get one.

## Vouching for a device

If your app connects to workstation on its own socket, locally or over ssh, workstation can **vouch** for it to a linked machine like mac. This works only while workstation accepts connections itself: its bridge must be running when it asks mac for a code, and still when it hands the code to the app. The app doesn't have to pair with workstation or reach its bridge. If the app connects through workstation's bridge instead, it must first pair directly with workstation.

The app asks workstation for each linked machine in turn. Each machine that accepts the vouch gives the app a pairing code of its own. The app must reach that machine's bridge to redeem the code, so each machine makes its own token for the device, and no token passes through workstation. Each code pairs once, within 10 minutes; a machine that's asleep mints none until it's online again.

Each machine decides for itself, with **Accept devices vouched for by linked machines**, which is on until you turn it off (`rho/mesh/accept_vouched`). Its device list shows which devices came vouched for, and by which machine.

```console
mac$ rho machines allow-vouched off
this machine doesn't accept devices vouched for by linked machines; turn it on with `rho machines allow-vouched on`
```

From the command line, `rho machines pair --all` pairs a device as `rho machines pair` does, then prints a pairing string for it from each machine linked with this one, each good once within 10 minutes, for the device to redeem at that machine. Its stdout carries, one per line, this machine's pairing string, `paired <device>` once the device took it, then each other machine's string, so a script can read them; what to do with each goes to stderr. A machine that's asleep, stopped or unreachable, or that didn't answer in time, gets its string once it's online again, while the command waits; Ctrl+C stops waiting. So does a machine that's online but whose bridge isn't running, as while it starts: the command says how to start the bridge there, or set one up, and waits for it. A bridge whose service file you saved by hand can't hand out a string: pair the device there as the command says, then press Ctrl+C. A machine that refuses says why and what to do instead, and the command then exits with an error:

```console
workstation$ rho machines pair --all
scan it in Rho on the phone, or paste the string there; it works once, until 21:25
rho_pair_2_eyJ1cmwiOiJ3czovLzEwMC43NS41NC4yMzk6ODc2Ni93cyIsImNvZGUiOiJyaG9fY29kZV8…
waiting for a device… (Ctrl+C stops waiting; the string stays good until 21:25)
paired Phone
adding Phone to the machines workstation is linked with: lab, mac
waiting for lab (rho stopped there since 21:15) to come online; Phone gets its string then (Ctrl+C stops waiting)
mac: give Phone this string; it works once, until 21:25
rho_pair_2_eyJ1cmwiOiJ3czovLzEwMC4xMDEuMTAyLjEwMzo4NzY2L3dzIiwiY29kZSI6InJob19jb2…
lab: give Phone this string; it works once, until 21:25
rho_pair_2_eyJ1cmwiOiJ3czovLzEwMC43NS4xOS4xNjg6ODc2Ni93cyIsImNvZGUiOiJyaG9fY29kZV…
```

Once mac turned vouches off, the next device gets lab's string, and a line for mac:

```console
could not add Tablet to mac: mac doesn't accept devices vouched for by linked machines; pair directly on mac
Error: could not add Tablet to mac, as said above
```

The device's app must send a client id when it pairs, which older apps don't; for one that doesn't, `--all` says so and you pair it on each machine.

**What vouching trusts.** A device's token gives full control of mac, not just permission to start sessions there. Leave vouching on only if you trust the accounts that run Rho on your linked machines.

- **The socket trusts the OS account.** An agent's connection can't ask for a vouch. But Rho can't tell a person's app from another program running as the same user, including one an agent starts. A program that can open workstation's socket can declare itself a frontend. While workstation accepts connections, such a program can get a vouch without pairing with workstation, so no device row there shows it.
- **A lowered link.** If someone on mac lowered what workstation may do there, to fewer folders, a lower mode, or no sessions, a device workstation vouches for would get more on mac than workstation's agents. mac then refuses every vouch from workstation, even a code it minted before and the device hasn't redeemed yet, and says to pair directly on mac. So does turning **Accept devices vouched for by linked machines** off, or unlinking.
- **No chains.** Through workstation's bridge, the client id must belong to a device paired there directly. A device vouched for to workstation can't use that pairing to get another vouch. A linked machine can't request one either: only workstation's own link can ask mac to mint a code. This keeps the ordinary path one hop. It doesn't fence in a device that already controls workstation and can pair again there.

## Revoking a device everywhere

A device that joined several machines is revoked on all of them at once, from any one (`rho/device/revoke_everywhere`). The machine you ask revokes it at once, then asks each machine it's linked with to revoke it too, over their link. A machine that's online revokes it within moments; one that's asleep or unreachable revokes it as soon as the two are connected again, even after either restarts.

Until each machine has, the machine you asked lists what's still pending, and why (`rho/device/revokes`). Nothing is dropped silently:

- **Pending on mac (asleep since 01:12)**, or unreachable since a time: it waits for mac.
- **Needs Rho 3.19 on mac**: mac's rho doesn't take a revoke from another machine. Update rho there, and it revokes the device once the two connect.
- **mac refused it**, with why, as when its keyring is locked: mac is connected but couldn't revoke the device. It's sent again after a wait, up to a minute.
- **mac was unlinked before it revoked Matt's iPhone; revoke it on mac directly.** Unlinking mac, on either side, means the revoke can never reach it, and mac may still let the device in. This stays until you dismiss it, after revoking the device on mac yourself.

The revokes still owed are kept with the notices this machine owes its linked machines. Rho before 3.19 doesn't know them: downgrading this machine drops them as it next saves the notices, so revoke the device again after you upgrade, or on each machine directly.

Any linked machine takes a revoke from any other, whichever paired or vouched for the device: taking access away only narrows what a device may do. A machine never passes a revoke on, so only the machines linked with the one you asked hear it; revoke it on any other from a machine it's linked with.

The machines tell it's the same device by the **client id** its app sends when it pairs. A device whose app sends none, as an older app, can't be revoked everywhere: its row says so, and you revoke it on each machine by itself. A device's row also says where else it is, as far as this machine can tell: "also on mac" for the machine that vouched for it here, and for each machine this one vouched for it to. A machine you paired it with directly isn't known here, but a revoke everywhere reaches it anyway.

An app using workstation's socket need not have a device row there. You can still revoke its client id everywhere from workstation with `rho/device/revoke_everywhere`. Once mac receives the revoke, both the app's tokens and its unredeemed vouched codes there stop working. Revocation doesn't take away access to workstation's socket or prevent a fresh vouch.

Revoking on one machine only (`rho/device/revoke`) still works as before.

From the command line, run `rho machines unpair <device> --everywhere` on a machine that lists the device, such as mac. The command needs a local device row even if you give its client id instead of its name. It asks first (`--yes` doesn't ask). `rho machines` then lists the machines that haven't revoked it yet:

```console
workstation$ rho machines unpair Phone --everywhere --yes
revoked Phone here; asked lab and mac to revoke it too, each as soon as it is connected; `rho machines` lists those that haven't yet
workstation$ rho machines
workstation (this machine)   reached at ws://100.75.54.239:8766/ws
  accepts devices vouched for by linked machines
├─ lab                       rho stopped there since 21:15
│    lab may start sessions here, up to bypass, in any folder
│    workstation may start sessions on lab, up to bypass, in any folder (set on lab)
└─ mac                       online · 4 ms
     mac may start sessions here, up to bypass, in any folder
     workstation may start sessions on mac, up to bypass, in any folder (set on mac)

revoking Phone everywhere
  waiting for lab, rho stopped there since 21:15
```

Once you revoked the device directly on a machine that was unlinked before it revoked it, `rho machines dismiss <device> <machine>` stops listing it, as the listing says.

## Linking a new machine with all of them

A new machine linked with one machine can link with every machine that one is linked with, in one step, instead of a person linking it with each. Link nas with workstation as usual, then ask nas to link with the rest (`rho/mesh/link_all`): workstation **vouches** for nas to each machine it's linked with, each machine that accepts the vouch mints an ordinary link code that only nas can redeem, and nas redeems each code directly with that machine. Each new link is an ordinary link, made whole or not at all, and starts with what a new link may do on both sides: start sessions, up to Bypass, in any folder. Change it on either machine afterwards, as for any link.

nas lists what came of each machine:

- **Linked**: the two are linked now.
- **Already linked**: the two were linked before.
- **Doesn't accept vouches**: that machine has **Accept devices vouched for by linked machines** turned off, or lets workstation do less than a new link may. It takes a machine vouched for by the same rule as a device ([Vouching for a device](#vouching-for-a-device)), as a vouched machine gets the whole default there. Link nas with it directly.
- **Needs update**: that machine runs a rho from before machines could vouch; update rho there, then try again.
- **Asleep** or **not connected**: workstation couldn't reach it; try again once it's online.

From the command line, on the new machine, `rho machines link <host or string> --all` links with workstation as `rho machines link` does, waits for the two to connect, then links with the rest. When the machine it names, or whose string it's given, is already linked with this one, it only links with the rest, so you can run the same command again once a machine that was asleep is online. It names each direct link that failed, says why and exits with an error if any failed. Here lab joins with workstation's link string:

```console
lab$ rho machines link rho_pair_2_eyJ1cmwiOiJ3czovLzEwMC43NS41NC4yMzk6ODc2Ni93cyIsImNvZGUiOiJyaG9f… --all
linked lab and workstation
  workstation may start sessions here, up to bypass, in any folder
  lab may start sessions on workstation, up to bypass, in any folder (set on workstation)
change what workstation may do here with `rho machines allow workstation`
--all only checks workstation's direct links; for another machine's links, run `rho machines link <machine> --all`
linked lab and mac
each new link may start sessions both ways, up to bypass, in any folder; change what one may do here with `rho machines allow <machine>`
```

If mac is linked with nas but workstation isn't, workstation can't tell lab about nas. Running `rho machines link mac --all` on lab asks mac instead.

It waits for workstation to connect at most 60 seconds, as long as one failed connection to it takes and a second try; if workstation isn't online by then, or is asleep, it says so and what to run once it's online.

The vouch has limits of its own:

- **One hop.** workstation asks only the machines linked with it, and each mints a code only when workstation's own link asks. A machine never passes a vouch on.
- **Trusted links only.** A vouch never gives a machine more than the machines along the way give it. workstation vouches for nas only while it lets nas do all a new link may, and only to machines it lets do all a new link may. nas takes the vouch only while it lets workstation do all a new link may. If someone lowered one of those, link those machines directly.
- **A person, once.** A person links nas with workstation, and asks nas to link with the rest; an agent's session can't.

## Removing a machine from every machine

Removing a machine from every machine (`rho/mesh/remove_everywhere`) unlinks it on this machine and has each machine linked with this one unlink it too. Removing access is the safe direction, so each of them does so for any machine linked with it. The machine removed hears of it from each machine connected to it at the time, as from any unlink. Any other refuses the removed machine once it has unlinked it. The removed machine then lists that one as `unlinked by …` the next time it dials it, until you unlink it there too.

A machine that's asleep or unreachable unlinks it once the two are connected again. Until then the removal shows as pending on that machine (`removals` in `rho/mesh/list`), and a machine whose rho is too old to take it shows it pending until rho is updated there. If the two are unlinked first, the removal is dropped: that machine keeps its own link with the machine removed.

From the command line, `rho machines unlink <machine> --everywhere` removes it, after asking (`--yes` doesn't ask), and `rho machines` lists the machines that haven't unlinked it yet:

```console
workstation$ rho machines unlink lab --everywhere --yes
unlinked lab; lab forgot this machine too; asked mac to unlink it too, each as soon as it is connected; `rho machines` lists those that haven't yet
```

Two consequences follow:

- A machine whose access you lowered can still remove machines from yours, since any linked machine may ask. It can take a link away, never add one.
- Linking the removed machine again takes the removal back. If you link it with this machine again, the pending removals are dropped. A machine that linked with it again itself keeps that new link when the removal arrives.

## Shared settings

A person can share settings between their machines, so one changed for all of them reaches each ([from the command line](#syncing-settings-from-the-command-line)). Every machine that shares keeps the whole shared setup in rho's own state, none is the main one, and linked machines pass changes on to each other whenever they connect and as soon as one changes, whether or not an app is open. So a machine that was asleep gets a change from any machine linked with it that has it, even while the one it was made on is off.

**This is the one way a linked machine changes settings here.** It does so only while this machine shares, which a person turns on here (`rho/shared/start`), and only for a change a person made for all machines: a setting changed in `config.toml` by hand, by an agent or by `rho/config/set` stays on its machine. No secret is ever part of it, and neither is a setting that belongs to one machine, such as its credential store.

**Whose changes this machine takes.** It takes a change only if every machine the change came through has full access here. A change names the machines it came through, and this machine adds the one that handed it over, which it knows from the link, not from the message. Full access is the whole grant a new link has ([What a linked machine may do here](#what-a-linked-machine-may-do-here)). So a machine you limited here can't change a setting here, not even by way of a third. Neither can one this machine isn't linked with: link the two, or make the change on a machine this one is linked with.

This machine keeps a change it takes and passes it on. It applies the change to its own settings only if every machine it came through still has full access here, and all of these hold:

- **This machine still has the shared value it was last given**, or a person here chose the shared one over its own. Otherwise it keeps its own value until a person here chooses. The same goes for a machine that had another value when it started to share.
- **It can be used here.** A setting this rho doesn't know, or a model of a provider this machine isn't signed in to, waits, and the machine keeps what it had. It is looked at again when an app shows the shared setup, and when a linked machine passes its own on: as the two connect, or as something changes.
- **A person here agrees, where it matters.** A looser permission mode, another model deciding in Auto mode, and an address that a saved key is sent to never apply on a linked machine's word. They wait until a person approves them on this machine.

Two changes made to one setting while the machines were apart are both kept, and no machine's value moves until a person picks one.

**What a linked machine learns.** Limiting a machine here limits what it may change, not what it is sent: while both share, it gets every shared setting this machine holds, changes made on other machines included, with the names of the machines each came through. It never gets a value this machine keeps for itself. To keep the shared setup from a machine, unlink it or turn sharing off on it.

**Who shares.** This machine lists every linked machine that last said it shares, those asleep and those you limited here included, and whether its settings have arrived here since this machine started to share. Being listed gives a machine no rights. A person who turns sharing off here can turn it off on the others too. Each stops once it hears of it, unless it limits this machine or one that passed the request on: then turn sharing off there.

**What this trusts, honestly.** The check on the route stops a machine you limited. It can't stop a machine with full access here from changing an ordinary shared setting, such as the default model, or from hiding where a change came from. With that grant, it could already start a session here in Bypass and change the setting there.

Unlinking a machine, limiting it here or turning sharing off here stops this machine from taking its changes at once; what this machine already has stays. Give a limited machine full access again, and what it held back arrives without a new change. A machine that doesn't share is sent no settings, and one whose rho is from before shared settings isn't asked, so its link works as before.

### Syncing settings from the command line

`rho machines sync` keeps settings the same on your machines. It is experimental, and off until you turn it on. Start it once, on the machine whose settings you want to begin with:

```console
workstation$ rho machines sync start
experimental: keeps settings the same on all your machines
workstation's 31 settings become the shared ones; none of them changes here
Permission mode: Bypass
  Bypass: Agents run commands and edit files without asking.
sync workstation? [y/N] y
syncing workstation
run `rho machines sync join` on mac and node0
```

Then join from each other machine. After the yes, settings that match follow the shared ones from then on. Each that differs stays as it is until you choose, one question at a time, and each answer takes effect at once:

```console
node0$ rho machines sync join
experimental: keeps settings the same on all your machines
workstation syncs already; settings that differ stay as they are until you choose
sync node0? [y/N] y
synced: workstation, node0
28 matching settings, 3 differ
Permission mode: Supervised on node0; shared: Bypass
  Bypass: Agents run commands and edit files without asking.
  [k]eep Supervised on node0
  [u]se Bypass on node0
  [a]ll machines use Supervised, also workstation
  [L]eave: u
Permission mode is Bypass on node0 too
Questionnaire timeout: 120s on node0; shared: 300s
  [k]eep 120s on node0
  [u]se 300s on node0
  [a]ll machines use 120s, also workstation
  [L]eave: a
Questionnaire timeout: shared 120s with all machines; one with an override keeps it
Compact threshold: 85% on node0; shared: 80%
  [k]eep 85% on node0
  [u]se 80% on node0
  [a]ll machines use 85%, also workstation
  [L]eave:
left as it is
1 setting left on node0; go on with `rho machines sync review`
```

A value you keep becomes this machine's **override**: it stays when the shared one changes. In a conflict you can keep yours too; the conflict stays open until a value is chosen for all machines. Using a value on all machines leaves the overrides of the others alone, and a machine asks for approval first if the value lets agents do more there. Leaving, also with Ctrl+C, changes nothing you didn't answer: this machine syncs, and `rho machines sync review` asks about the rest. `rho machines sync stop --restore` stops syncing and restores the values it replaced. That can bring back a looser permission mode, another Auto classifier or another search address; rho names each first, and asks again if that changed before you answered.

`--keep-separate` asks nothing, and keeps every setting that differs as this machine's override. Run again, it does so for those still to choose or in conflict. A connected machine whose rho is too old to sync is named with `Rho update required on mac`, here and in `rho machines sync`; the others sync without it until you update it. If a machine that syncs is asleep, `join` and `start` say that its settings aren't here yet, and `start` offers to share this machine's without it. Settings that differ there become conflicts once it's back. A linked machine you restricted is named before you confirm, as it receives the settings too once sync is turned on there. So is one that restricts this machine, as it doesn't take this one's settings. This machine takes no setting that comes by way of a machine it restricts or isn't linked with, not even through a third.

`rho machines sync` says who syncs and what waits on this machine, and `rho machines` adds a line under each machine that syncs, also while this one doesn't:

```console
workstation$ rho machines sync
syncing 3 machines: workstation, mac, node0
approval required on workstation
  Permission mode        Supervised → Bypass, from mac
conflict
  Compact threshold      workstation: 80%, target 50% · mac: 70%, target 40%
override on workstation
  Questionnaire timeout  120s · shared: 300s
resolve these with `rho machines sync review`
```

`rho machines sync review` asks about each of these in turn, and Enter leaves it as it is:

```console
workstation$ rho machines sync review
Permission mode: Supervised → Bypass, from mac
  Bypass: Agents run commands and edit files without asking.
  [k]eep Supervised on workstation
  [u]se Bypass on workstation
  [L]eave: k
Permission mode: workstation keeps Supervised as its override
Compact threshold: conflict; 80%, target 50% on workstation
  set on different machines while they were apart
  [k]eep 80%, target 50% on workstation
  [1] use 80%, target 50% on all machines, workstation's value
  [2] use 70%, target 40% on all machines, mac's value
  [L]eave: 1
Compact threshold: shared 80%, target 50% with all machines; one with an override keeps it
Questionnaire timeout: 120s, workstation's override; shared: 300s
  [u]se 300s on workstation (ends its override)
  [a]ll machines use 120s, also mac and node0
  [L]eave: u
Questionnaire timeout is 300s on workstation too
```

A setting listed as **pending** can't be used here yet: this machine isn't signed in to the model's provider, or its rho is too old for the setting. It keeps the value it has until then.

| Command | What it does |
| --- | --- |
| `rho machines sync` | Says who syncs and what waits here. `--json` prints it as one document. |
| `rho machines sync start` | Starts with this machine's settings, or joins if another machine syncs already. Run again, it shares those no machine shared yet. `--yes` doesn't ask, and fails rather than share while the settings of a machine that syncs aren't here. |
| `rho machines sync join` | Joins the linked machines that sync, and asks about each setting that differs. `--keep-separate` asks nothing. |
| `rho machines sync review` | Settles what waits here, one question each. If a machine's settings aren't here, it offers to share the rest without them. |
| `rho machines sync stop` | Stops on this machine, which stays linked and keeps its settings, also while `config.toml` can't be read. `--everywhere` asks the others to stop too, each as soon as it is connected. `--restore` puts back the values that syncing replaced here, for 7 days; values given to other machines stay there. `--yes` doesn't ask. |

### Syncing settings from the terminal

`/machines` does the same in the interactive TUI. **Set up…** says which linked machines sync already and asks once; `Enter` turns syncing on. No setting that differs changes then: the next page lists each one with both values, and each answer takes effect at once. Keep this machine's value as its override, use the shared one here, or use this machine's on all machines. You can leave at any point. **Finish sync setup** in `/machines` goes on with what is left, and also shares the settings no machine shared yet.

While a machine syncs, each group of settings in `/config` shows `● All machines   ○ workstation only` above its rows. `Tab` switches which of the two a change applies to:

| Row | What it means | What `Enter` does on All machines |
| --- | --- | --- |
| **Override** | This machine has a value of its own | Offers **Remove override** above the values for all machines |
| **To choose** | It differs since this machine began to sync, and stays as it is until you choose | Asks which value to use |
| **Conflict** | Two machines chose different values, and each keeps its own until you pick one | Asks whether to keep this machine's value, or which one to use on all machines. A value you keep is an override here, and the conflict stays open until one is picked for all |
| **Approval required** | Another machine's change that only a person here can let in, such as a looser permission mode | Asks, with keeping the current value first |
| A reason, such as **Not signed in to openai on node0** | The shared value can't be used here yet | Asks whether to try again, keep this machine's value, or use it on all machines |
| **Per machine** | Never synced | Changes this machine |

A value you keep on this machine before any machine shares one is an override too, but has no **Remove override** until one does. Settings such as the compact threshold and target are shared only together, so if you kept one of them, changing either for all machines asks first whether to share both. Once both are cleared for all machines they read `Automatic`, and each machine goes by the [context window of the model](/configuration/compaction#threshold-and-target); one on Rho 3.33.0 or earlier uses 85% and 50%. With only one of them cleared, such a machine can find the other number not valid beside its own 85% or 50%; it then keeps the values it had until both are set or both are cleared.

A change that needs your approval is also announced in the conversation, and listed first in `/machines`. The session's own options and the settings under **This terminal** never sync. `/advisor`, `/codemode` and edits of `config.toml` change this machine only, so they show as overrides.

**Stop syncing…** in `/machines` stops here or on every machine, and for 7 days can also put back the values that syncing replaced here, a change made in `/config` for all machines included. Values given to other machines stay there.

While rho can't read what syncs, `/config` says **Saves on this machine only**, and does. On a machine known to sync, it refuses to change settings that sync until its own can be read again.

## Renaming this machine

```console
workstation$ rho machines rename lab
renamed this machine lab
```

Hellos, pairing strings and push alerts use the new name from then on, and so do machines this one links with later. Machines it's already linked with keep the name they know it by, for now.

## Where links are kept

Each machine keeps its links in its credential store, in an account of their own, `mesh-links`, beside its bridge's tokens: in the store the bridge last said it reads, or the daemon's own on a machine where no bridge has started yet. If a bridge set up later reads another store than the daemon's own, links made before it started stay behind in the daemon's store and aren't listed; link those machines again. A linked machine's token is never one of the bridge's device tokens, so `rho daemon token` doesn't list or rotate it, and it opens the bridge's WebSocket as a linked machine, never as a device. The [protocol](/protocol#linking-machines) has the details.
