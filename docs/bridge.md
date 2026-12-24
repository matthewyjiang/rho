---
title: Bridge setup
---

Rho UI reaches a machine over ssh or over that machine's [WebSocket bridge](/daemon#over-http), `rho daemon serve --http`. You set up a bridge once, on the machine, with one command:

```bash
rho daemon bridge setup
```

It leaves the bridge running as a service that comes back after a reboot, and prints a pairing string: one line that starts with `rho_pair_`. Paste it into Rho UI's **Add machine**. The string holds the bridge's address and a token that grants full access to your user on this machine, and it is shown only this once. Treat it like a password.

```text
$ rho daemon bridge setup
rho_pair_1_eyJ1cmwiOiJ3czovLzEwMC4xMDEuMTAyLjEwMzo4NzY2L3dzIiwidG9rZW4iOiJyaG9fZGFlbW9uXz…
the bridge serves ws://100.101.102.103:8766/ws as rho-daemon-http.service; paste the line above in Rho UI. …
```

The pairing string is the only thing on stdout, so a script can capture it.

You don't need setup to [link machines](/mesh) or pair a phone: `rho machines link` and `rho machines pair` turn the bridge on as setup does, on the overlay's address, when it isn't on yet. The daemon sets that bridge up, so it runs with the daemon's `PATH` and the `rho` the daemon runs, rather than your shell's. Run setup yourself from a terminal for your shell's, to choose another address, or to pair Rho UI with a long-lived token as above.

## What it does

1. **Picks an address.** By default, this machine's [Tailscale](https://tailscale.com) or [NetBird](https://netbird.io) address on port 8766. Setup asks `tailscale status --json`, then `netbird status --json`. It also allows the overlay's DNS names for the machine, such as `devbox.tail1234.ts.net` and `devbox`, so Rho UI can use those instead of the IP. To choose the address yourself, see [Choosing the address](#choosing-the-address).
2. **Installs the service** that runs `rho daemon serve --http` on that address, under the name [Running as a service](/daemon#running-as-a-service) gives it, so `rho doctor` and `rho uninstall` find it:
   - **Linux:** the systemd user unit `~/.config/systemd/user/rho-daemon-http.service`, enabled and started. If [linger](https://www.freedesktop.org/software/systemd/man/latest/loginctl.html#enable-linger%20USER%E2%80%A6) is off, setup turns it on, so the bridge starts at boot and keeps running after you log out. Where it can't turn linger on, setup says so; run `sudo loginctl enable-linger $USER`.
   - **macOS:** the launchd agent `~/Library/LaunchAgents/dev.rho.daemon-http.plist`, loaded. It logs to `~/Library/Logs/rho-daemon-http.log`.
   - **Windows:** the scheduled task `\rho\rho-daemon-http`, registered from `%USERPROFILE%\AppData\Local\rho\rho-daemon-http.xml` and started. It's a task of your own, so registering it needs no administrator, and it runs in your logon, so it reads the credential store you do. It starts the bridge when you log in and checks every minute after: a bridge that stopped is started again, and while one runs nothing else starts. It runs the bridge under `conhost.exe --headless`, so no console window opens, at login or any later start. See [On Windows](#on-windows) for what that costs.

   The service runs the `rho` you ran setup with, with your shell's `PATH`, which the daemon's own lookups use. A Windows task runs with your own environment, `PATH` included. The sessions Rho UI and the mobile app open run with the machine's login environment instead, as over ssh: its `PATH` is what your login files (`~/.profile`, `~/.zprofile`, `~/.bash_profile`) build, so set up tools there, not only in `~/.zshrc` or `~/.bashrc`. It also gets `RHO_HOME` and `RHO_CREDENTIAL_STORE` when they're set, and `--config` when you pass it (`rho --config <file> daemon bridge setup`).

   A service file you saved by hand under that name is left alone: setup stops with an error and `remove` skips it. Move it aside to let setup manage the bridge.
3. **Checks the bridge.** Setup waits until the bridge it started serves on that address, at most 30 seconds. Once the bridge listens, it records where, and which [credential store](/authentication-and-models#where-credentials-live) it reads tokens from, in the rho home, and setup reads that record. It also connects to the bridge from this machine, waiting at most 5 seconds: a refused connection, or a failure while nothing holds the port, means nothing listens there yet, and any other failure is only a warning ([This machine can't reach its own bridge](#own-address)). If the bridge never serves, setup fails and says where the bridge's log is, or on Windows, which keeps none, how to see why. If it reads another credential store than the one setup uses, setup says so. Either way it rotates nothing. The check doesn't open a connection with the token, so a store the bridge can't read when a device connects, such as a locked keyring ([Credentials on Linux](#credentials-on-linux)), shows up only then.
4. **Rotates the token** named `rho-ui` (`--token` picks another name). The token's old secret stops working within 5 seconds. [Pair](#pairing-more-devices) other devices with `rho machines pair`.
5. **Prints the pairing string**, and then any warning from the check.

## Choosing the address

| Flag | Listens on | Rho UI connects to |
| --- | --- | --- |
| *(none)* | the Tailscale or NetBird address, port 8766 | `ws://<that address>:8766/ws` |
| `--http 192.168.1.20:8766` | that address, which must be loopback or private: `10/8`, `172.16/12`, `192.168/16`, `100.64/10`, or IPv6 ULA | `ws://192.168.1.20:8766/ws` |
| `--url wss://devbox.example.com/rho/ws` | `127.0.0.1:8766`, or the loopback address `--http` names | that `wss://` address, through your TLS proxy |

- **Port in use.** If the port is taken, setup stops before installing anything, and a bridge it set up earlier keeps running as it was. Pass `--http` with another port, such as `--http 100.101.102.103:8767`. Overlay names are still allowed on the overlay's own address.
- **Access policies.** If your Tailscale or NetBird network limits which ports its peers can reach, allow TCP to the bridge's port from the machine that runs Rho UI. Otherwise the overlay drops the connection without a word: the bridge never sees it, and Rho UI gives up after 15 seconds of no answer.
- **Extra `Host` names.** `--allow-host <name>` allows another `Host` header, as with `rho daemon serve`. You can repeat it.
- **Through a proxy.** With `--url`, the URL's host name is allowed as `Host`. Put a TLS-terminating proxy at that address that forwards WebSocket upgrades, `Authorization` header included, to the loopback address.

### What it refuses

- **A public address with `--http`.** Rho UI would send the token over the internet in plain `ws://`. Use `--url wss://…` behind a TLS proxy instead.
- **A `--url` that isn't `wss://`.** For an overlay or LAN address, use `--http`.
- **No address at all.** Without Tailscale or NetBird running, setup needs `--http` or `--url`.

Rho UI has rules of its own for `ws://`: loopback and Tailscale are fine as they are, any other private network needs a one-time confirmation that you trust it, and a public address needs `wss://`.

### This machine can't reach its own bridge {#own-address}

Some overlays don't route a machine's own address back to it. NetBird's userspace client on macOS sends traffic for the Mac's own NetBird IP into its tunnel instead of to loopback, so a connection from the Mac to that IP never completes, and even `ssh` to it hangs. Other machines still reach the bridge there.

Rho doesn't need that connection. Setup, `rho machines pair`, `rho machines link` and `rho daemon bridge pair` learn from the bridge's own record that it serves, then try to connect from this machine for at most 5 seconds. Unless the connection is refused or nothing holds the port, either of which means nothing listens there, a failure doesn't stop them: they still print the pairing or link string and warn on stderr:

```console
$ rho daemon bridge setup
rho_pair_1_…
the bridge serves ws://100.75.181.167:8766/ws as dev.rho.daemon-http; paste the line above in Rho UI. …
this machine could not reach its bridge on 100.75.181.167:8766: it did not answer within REACH_TIMEOUT (5s). The bridge serves there, so other machines may still reach it: …
```

To check the bridge from another machine on the overlay, run `curl http://100.75.181.167:8766/machine` there, which answers this machine's daemon id, or `rho machines` once the two are linked. If the overlay drops it there too, see **Access policies** above.

To have the Mac reach its own address too, you can route that address to loopback. The route lasts until a reboot:

```bash
sudo route -n add -host 100.75.181.167 127.0.0.1
```

## Credentials on Linux

The bridge checks each connection's token against your [credential store](/authentication-and-models#where-credentials-live). The OS store is the Secret Service, whose login keyring stays locked after a reboot until you log in to the desktop. Until then the bridge refuses every connection, and on a machine with no desktop session it can't read the keyring at all. Setup warns when the OS store is in use. For a bridge that answers from boot, switch to the file store and run setup again:

```bash
rho credential-store set file
rho daemon bridge setup
```

## The macOS firewall

With the macOS firewall on (System Settings > Network > Firewall), it can block the bridge without a word. Other machines and devices still connect, but they never get an answer, so a link or Rho UI looks like it hangs. macOS normally asks whether a program may accept incoming connections, but the bridge runs as a launchd service, so nothing ever asks, and `rho` is ad-hoc signed, so "automatically allow signed software" doesn't cover it. `socketfilterfw --getappblocked` still calls it "permitted" because it isn't on the firewall's list at all.

Setup, `rho machines link` and `rho machines pair` check the firewall each time they run, and when it blocks the bridge they say so, before the pairing or link string, and name the `rho` the bridge runs. Run both commands with that path; for the `rho` on your `PATH`, that's:

```bash
sudo /usr/libexec/ApplicationFirewall/socketfilterfw --add "$(command -v rho)"
sudo /usr/libexec/ApplicationFirewall/socketfilterfw --unblockapp "$(command -v rho)"
```

`--add` puts `rho` on the list as allowed, and `--unblockapp` allows it if the list already has it as blocked. With **Block all incoming connections** on, the firewall drops connections even for allowed programs, so turn that off as well: `sudo /usr/libexec/ApplicationFirewall/socketfilterfw --setblockall off`.

A rho update can make macOS block the bridge again. If linked machines stop answering after one, run `rho machines link` or `rho machines pair` to check again, and allow it again if they say so. Rho never runs `sudo` itself. When the firewall can't be read, it says nothing.

## Windows Firewall

Windows Firewall drops a blocked connection before the bridge sees it, so to other machines a blocked bridge looks like a machine that's off. The first time rho listens from a given path, `rho.exe` or a copy an update or Scoop runs it from, with no rule allowing it, Windows writes block rules for that path at once, and asks an administrator whether it may accept connections: Allow turns them into allow rules, for that path and the profile of the network it's on, while Cancel, or no answer, keeps them. A standard user isn't asked and gets the block rules. A block rule beats every allow rule. With notifications off, nothing asks and the bridge stays blocked.

**On NetBird or Tailscale, there's nothing to do.** Each adds a rule of its own that lets connections in to its address, which is the address the bridge listens on, so other machines reach the bridge and Windows writes no block rules for it. Rho counts that rule and says nothing. To see it, run `Get-NetFirewallRule -DisplayName Netbird` or `Get-NetFirewallRule -DisplayName Tailscale-In` in any terminal. NetBird's rule applies on every network profile. Tailscale's applies on Private and Domain, and Tailscale makes its own network Private. NetBird adds no rule when its firewall is off (`netbird up --disable-firewall`), and its `--block-inbound` drops what would reach the bridge inside NetBird, which rho can't see.

Setup, `rho machines link` and `rho machines pair` read the firewall each time they run, which needs no admin. When it blocks the bridge, they say so and print what to run in an **elevated** PowerShell (Run as administrator). For a bridge on port 8766 on a Tailscale or NetBird address whose own rule is missing, that's:

```powershell
New-NetFirewallRule -DisplayName "rho bridge" -Direction Inbound -Protocol TCP -LocalPort 8766 -RemoteAddress 100.64.0.0/10 -Action Allow -Profile Any
Get-NetFirewallApplicationFilter | Where-Object Program -match '\\rho(-\d+--?\d+)?\.exe$' | Get-NetFirewallRule | Where-Object { $_.Action -eq 'Block' -and $_.Direction -eq 'Inbound' } | Remove-NetFirewallRule
```

- **The first line** allows TCP to the bridge's port from `100.64.0.0/10`, the range Tailscale and NetBird hand out, in every profile. It's a rule for the port rather than for `rho.exe` because an update, or Scoop's copy, runs the bridge from a new path, which a rule for the old one doesn't cover. For a bridge on another private address, the printed rule allows the private range that address is in, such as `192.168.0.0/16`.
- **The second line** removes the inbound block rules Windows wrote when rho first listened unallowed, on `rho.exe` or on the copy an update or Scoop runs it from (`rho-<size>-<time>.exe`). Rho prints it only when one applies to the bridge.
- **Block all.** With "Blocks all incoming connections, including those in the list of allowed apps" on for a network profile (Windows Security > Firewall & network protection), Windows drops even allowed connections, and rho prints `Set-NetFirewallProfile -Profile <profile> -AllowInboundRules True` to turn it off.

To check again after running them, run `rho machines link` or `rho machines pair` from a normal terminal, not the elevated one. As an elevated administrator, listing the rules can take longer than the 10 seconds rho waits, and then it says nothing. Both check from the daemon, which is elevated if an elevated terminal started it; if one did, run `rho daemon stop` and let a normal terminal start it again.

Rho checks the profile of the network the bridge's address is on, such as Private for a Tailscale network Windows calls private, so a rule Windows' prompt made for that profile counts and the other profiles don't. When no network holds the address, it checks every profile the firewall is on for. A rule allows the bridge when it's an enabled inbound allow rule for TCP or any protocol, on the bridge's port, for every program or for the program the bridge runs now, from any address or a range holding the bridge's address, to any local address or one holding the bridge's, as NetBird's and Tailscale's rules do. A rule naming its addresses by a keyword such as `LocalSubnet` doesn't count, since which machines an adapter's subnet holds on an overlay or a routed network isn't known, though a block rule for rho naming one does. A rule that is also limited to a service, an app, a user or an interface doesn't count. Where Group Policy overrides local rules, rho says nothing.

Until you allow it, other machines can't dial in to this machine and devices can't pair with it. It can still link with a machine it reaches, if it's the one that dials: run `rho machines link` here, with the other machine's name or a string it prints, and the two stay connected as this machine dials ([Staying connected](/mesh#staying-connected)). Rho never changes the firewall itself, and when it can't read it, it says nothing.

## Running it again

Running setup again is safe, and it always prints a new pairing string. Only the token's hash is kept, so the old string can't be shown again. Re-pair Rho UI with the new string: the old one stops working within 5 seconds.

The service is rewritten and restarted only when what it runs changed: another address, another allowed host, another `rho` path or `PATH`. If nothing changed, setup only starts it, in case it's stopped.

Re-run setup after you move `rho`, for example when mise or Homebrew installs an update to a new path. A plain `rho update` replaces `rho` in place, and the bridge [moves onto the new version](/daemon#over-http) by itself.

## Pairing more devices

Pair each other device that runs Rho UI or the mobile app with:

```bash
rho machines pair
```

It turns the bridge on if it isn't on yet, prints a pairing string with a [one-time code](#pairing-from-a-connected-client), and a QR code of it in a terminal, and waits for the device to take it ([Machines](/mesh#devices)). The device names itself, or `--name laptop` names it. The string is version 2, which Rho UI reads from 0.10 on; an earlier Rho UI asks to be updated. `rho machines` lists the paired devices, and `rho machines unpair <name>` unpairs one.

### `rho daemon bridge pair` (deprecated) {#bridge-pair}

`rho daemon bridge pair <name>` still works, but it goes away in the next major release, and it says so on stderr. Its stdout is unchanged, so a script reading the pairing string keeps working until then. Move to `rho machines pair --name <name>`, which pairs with a code good once for 10 minutes instead of putting a long-lived token in the string. A script uses `rho machines pair --name <name> --json`, which prints the string and when it expires as one JSON document and doesn't wait for the device.

It gives token `<name>` a new secret and prints a version-1 pairing string for the bridge setup installed, once, leaving the service as it is. Before it rotates anything, it checks the bridge as setup does. Without a bridge installed, it refuses and points you to setup. With the bridge stopped, it refuses before rotating anything and names the command that starts it as installed (`systemctl --user start rho-daemon-http` on Linux, `launchctl kickstart gui/$UID/dev.rho.daemon-http` on macOS, `schtasks /run /tn \rho\rho-daemon-http` on Windows). Pairing a name again rotates its token: the device it paired before stops reaching the bridge within 5 seconds. It reads where clients reach the bridge from the service file setup wrote, so with a bridge set up by a rho from before pair existed, it asks you to run setup again first.

### Pairing from a connected client

A client already connected to the machine, over ssh or the bridge, can pair a new device without a terminal on the machine. It asks the daemon for a one-time code with `rho/device/pair` ([protocol](/protocol#pairing-a-device)) and shows the answer as a pairing string and a QR code. The new device [redeems the code](#redeeming-a-code) on the bridge for a token of its own.

- **One-time and short-lived.** The code is 128 random bits, good once and for 10 minutes. The daemon keeps only its hash, in the bridge's credential store, and drops expired codes.
- **Names.** The device names itself when it redeems the code, and a name another device already holds gets a suffix rather than replacing it. A client or script can choose the name when it asks for the code instead; a device already paired under that name is then replaced, but only once the code is redeemed.
- **Needs a bridge set up here.** The pairing string carries the address setup recorded, so the daemon refuses to pair until `rho daemon bridge setup` has run with this rho.

The code is a secret until it is used: show it only to the person pairing the device.

### Redeeming a code

The new device has no token yet, so it redeems the code with plain HTTP on the bridge, beside the WebSocket: `POST /pair` at the pairing string's address with the last path segment `pair` instead of `ws`, such as `http://100.101.102.103:8766/pair`, or `https://devbox.example.com/rho/pair` behind a TLS proxy. Forward that path through the proxy too. The bridge checks `Host` and `Origin` as it does for `/ws`.

```http
POST /pair HTTP/1.1
Content-Type: application/json

{"code": "rho_code_…", "device_name": "Matthew's iPhone", "platform": "ios", "client_id": "67e55044-10b1-426f-9247-bb680e5fe0c8"}
```

A `200` answers `{"token": "rho_daemon_…", "name": "Matthews-iPhone"}`: the device's own token, sent as `Authorization: Bearer` on every upgrade from then on, and the name `rho daemon token list` shows it under. The answer is marked `Cache-Control: no-store`.

- **Once.** The code is spent on its first use, whatever the answer. A second try gets `403`, and an expired code `410`; either needs a new pairing string. So does a `500`, when the machine couldn't save the device or its `client_id`: nothing was paired, and a device it was to replace stays paired.
- **The device's name.** Letters, digits, `-` and `_` are kept, and other runs of characters become one `-`, up to 64 characters. A name another device holds gets `-2`, `-3`, and so on. A name chosen when the code was minted wins over the device's, and replaces the device paired under it: its open connections close within 6 seconds.
- **`platform`** is optional, up to 32 plain characters, and kept on the device's record.
- **`client_id`** is optional: a stable id the client makes once, at random, and sends with every code it redeems, on any machine, 1 to 64 ASCII letters, digits, `-` or `_`. The machine keeps it with the device's token, in a credential-store account of its own, `device-origins`, and lists it, so it can tell the same client on each machine. A client that sends one can be vouched for to the machines linked with this one ([Machines](/mesh#vouching-for-a-device)). A code a linked machine vouched for pairs only the client it was vouched for, and only while this machine still takes that machine's vouches: redeemed with another `client_id` or none, or once this machine stopped taking them, it gets `403` and is spent.
- **Other refusals.** A body that is not JSON gets `415`, and one over 4 KiB, missing `code` or `device_name`, or whose code is not `rho_code_` and 32 hex digits gets `400`. The bridge redeems at most 8 codes at once and answers `503` with `Retry-After: 1` past that. It logs refusals with the caller's address, never the code: the first 10 a minute, then one line saying the rest are left out, and the next minute's first line says how many were.

### Seeing and revoking devices

Any connected client can list the paired devices with `rho/device/list` and unpair one with `rho/device/revoke` ([protocol](/protocol#pairing-a-device)). They are the same tokens `rho daemon token list` and `rho daemon token revoke` manage. For each device the list shows:

- **Its name**, the token's.
- **Its platform**, such as `ios`, when it paired by redeeming a code.
- **When it was paired**: when its token got its current secret. A token saved by an earlier rho has no date until it is rotated.
- **When it was last seen**: when it last opened a connection through the bridge, refreshed about once a minute while one stays open.
- **Whether it is connected now**, through the bridge.
- **Its client's id**, when its client sent one, and **the machine that vouched for it**, when a linked machine did ([Machines](/mesh#vouching-for-a-device)).
- **The linked machines it's also on**, as far as this machine can tell: the one that vouched for it here, and those this one vouched for it to ([Machines](/mesh#revoking-a-device-everywhere)).

**Any device can revoke any device, its own included.** Tokens have no scopes: every paired device has full control of rho on this machine, so any of them could also mint itself a new token. Revoking answers first. Within 5 seconds the bridge stops taking the device's requests, delivers what the daemon already has for it, and closes its connections, within 6 seconds in all.

A device whose client sent its id can also be **revoked everywhere** with `rho/device/revoke_everywhere`: on this machine at once, and on each linked machine as soon as it's connected, with what's still pending listed by `rho/device/revokes` ([Machines](/mesh#revoking-a-device-everywhere)). A linked machine's revoke closes the device's connections here as a revoke here does.

**Pairing, listing and revoking use the bridge's credential store**, the one its service picks with `RHO_CREDENTIAL_STORE` or `--config`, even when the daemon's own is another. The bridge records which store it reads as it starts, and while no bridge that recorded one runs, these calls refuse and change nothing. Revoking everywhere, and a linked machine's revoke, are the exception: they act on the store the last bridge to start read, so a device revoked while the bridge is stopped stays revoked once it's back. A second bridge on the same rho home must read the same store, or it refuses to start.

#### Which device is "this device"

The list also names the caller's own device, when the caller came through the bridge, so a client can mark it. The bridge tells the daemon which token opened each connection: on every `rho/hello` it relays, it sets `bridge_device` to that token's name, replacing or removing whatever the client sent. A connection over ssh, or from this machine, names no device.

That marker is **asserted by whoever opened the connection to the daemon, and trusted only as far as your own user**. The daemon's socket is private to your user, and it can't tell the bridge's connection from any other process of yours, which could name any device. Such a process can already read the bridge's tokens from your credential store, so the marker grants nothing it doesn't already have. It only decides which device a call is attributed to: "this device" in the list, and which device a [push registration](/push#registering-a-device) belongs to.

### Pairing strings

A pairing string is `rho_pair_<version>_` and the base64url of a JSON object:

| Version | Object | Printed by |
| --- | --- | --- |
| 1 | `{"url", "token", "name"}`: the bridge's address, a long-lived token, the machine's name | `rho daemon bridge setup`, the deprecated `rho daemon bridge pair` |
| 2 | `{"url", "code", "name"}`: the bridge's address, a [one-time code](#pairing-from-a-connected-client) to [redeem](#redeeming-a-code), the machine's name; a link string adds `"kind": "link"` and `daemon_id` | `rho/device/pair`, as `rho machines pair` asks it; `rho/mesh/link_code` for a link string |

A client that reads only version 1 refuses a version-2 string as one from a newer rho and asks to be updated. A version-2 string with `"kind": "link"` links another machine ([Machines](/mesh)) and names the daemon that minted it, which must answer as that `daemon_id`. A client that does not know `kind` reads it as a device's string, and the bridge refuses its code at `POST /pair`; a `kind` the client does not know otherwise is refused.

### Redeeming a link code

Another machine redeems a link code beside the WebSocket too, in two requests to the same address with the last path segment `link` and then `link/finish`, such as `http://100.101.102.103:8766/link`. Both pass the same `Host` and `Origin` checks, share the redeems' limit of 8 at once, and are answered `Cache-Control: no-store`.

```http
POST /link HTTP/1.1
Content-Type: application/json

{"code": "rho_code_…", "machine": {"id": "6f1c2a9e-…", "name": "mac"}, "features": ["mesh"]}
```

A `200` answers `{"machine": {"id", "name"}, "token": "rho_daemon_…", "grant": {…}, "features": ["mesh"]}`: this machine's daemon, the token the other machine reaches it with, what the other may do here, and the features this machine links with. A request naming no `mesh` feature, as from a rho that can't be told how this machine's sessions' turns end, gets `426` before the code is spent. The code is spent on its first use, as a device's is; a device's code gets `403`, and so does a code minted for another machine a linked machine vouched for ([Machines](/mesh#linking-a-new-machine-with-all-of-them)), an expired one `410`, a machine naming this machine's own id `400`, and one this machine is linked with already `409`, as a link is replaced only once a person unlinks it. The other machine then sends, with that token as `Authorization: Bearer`:

```http
POST /link/finish HTTP/1.1
Content-Type: application/json
Authorization: Bearer rho_daemon_…

{"token": "rho_daemon_…", "url": "ws://100.75.181.167:8766/ws", "grant": {…}}
```

the token this machine reaches it with, where its bridge is, if it has one, and what this machine may do there. A `200` answers `{}`, and finishes the link once: a token no machine with a link to finish holds gets `401`. The machine redeeming the code follows no redirect, so the code and its token go only to the address the string names. The token a linked machine holds is not a device's: the bridge keeps it with the link, not among `rho daemon token`'s.

### A linked machine's connection

A linked machine opens the WebSocket with the token it holds, as a device does, and the bridge relays its connection as that machine's: every `rho/hello` it sends carries `bridge_peer`, the machine's id and the name this machine calls it, as an agent's with no capability, replacing whatever it sent, so the daemon lets it control sessions alone, within what this machine lets it do ([Machines](/mesh#what-a-linked-machine-may-do-here)). Its requests run with this machine's environment, never one it sent. Within 5 seconds of an unlink the bridge stops taking the machine's requests, and it closes its connections with `Policy`, within 6 seconds in all, as it does a revoked device's. The device list shows a linked machine as a peer, connected while its connection is open.

A linked machine that keeps its link up with this one ([Machines](/mesh#staying-connected)) first asks which daemon the bridge serves, with no token, at the address whose last path segment is `machine`:

```http
GET /machine HTTP/1.1
```

A `200` answers `{"id": "67e55044-…", "version": "3.16.0"}`, this machine's daemon id and the bridge's rho. Only once that is the machine it linked with does it send its token. It then opens `/ws`, and also `/peer`, a WebSocket with the same token on which the roles flip: the bridge hands it to this machine's daemon as a connection on which the daemon sends the requests and the linked machine answers them. Only a linked machine's token opens `/peer`; a device's gets `403`. It closes on an unlink as `/ws` does. A proxy in front of the bridge routes `/machine` and `/peer` beside `/ws`; without them, the linked machine shows this one as needing an update.

## Connection limits {#connection-limits}

At most 256 connections without a valid token stay open at once, or fewer where the system allows few open files. Past that the bridge closes the oldest one from the address that holds the most, first those whose request hasn't fully arrived. A request without a token has 30 seconds to arrive, and a connection without one closes after 30 seconds without a request. A client cut off in a request gets `503` or `408` naming the limit, and the bridge says it on stderr. A `503` without `Retry-After` came after the whole request did: a pairing or link code in it may be spent, so get a new one. Connections that signed in don't count and are never closed by this.

## Undoing it

```bash
rho daemon bridge remove
```

This stops and deletes the service, then revokes the `rho-ui` token (`--token` names another). On Windows it deletes the task and ends the bridge the task ran, which stopping or deleting the task in Task Scheduler would leave running. Tokens you paired other devices with stay valid, since a bridge run by hand may use them: remove lists them, and `rho daemon token revoke <name>` unpairs each. A running daemon keeps running; stop it with `rho daemon stop`. Linger stays on. Running remove again just says there's nothing left to remove.

## On Windows {#on-windows}

Setup's scheduled task differs from a systemd or launchd service in what it costs:

- **Nothing runs until you log in.** The task starts the bridge at your logon, not at boot, and Windows ends it when you log out. After a reboot, other machines and devices reach this one once you've logged in.
- **A restart takes up to a minute.** A bridge that stopped or crashed starts again at the task's next one-minute check, where systemd waits 10 seconds.
- **Stop it with `rho daemon bridge remove`.** Stopping or deleting the task in Task Scheduler leaves the bridge running: after an update the bridge that serves is one the task's process started ([Over HTTP](/daemon#over-http)), and Task Scheduler ends only its own. `rho daemon bridge remove` ends the bridge too, as setup does when it sets the bridge up on another address.
- **No log.** The bridge's output goes nowhere under `conhost.exe --headless`. If it doesn't serve, `schtasks /query /tn \rho\rho-daemon-http /v /fo list` shows the task's last result, and running the task's command in a terminal shows the bridge's errors.
- **Variables go through `cmd`.** A task sets no variables of its own, so when `RHO_HOME` or `RHO_CREDENTIAL_STORE` is set, the task runs the bridge through `cmd.exe /d /v:off /s /c "set …&& …"`. Their values, the `rho` path and `--config` can't hold `"` or `%`.

After an update, and on a Scoop install as it moves onto its copy, the bridge starts its successor in the same console and exits. The task keeps running while the successor serves, so its one-minute check starts nothing more. Should a second bridge start on its address anyway, as when you start one by hand with the same rho home and credential store, it finds the first serving there and exits without an error.

Windows Firewall blocks other machines from the bridge until a rule allows it, and only an administrator can add one. Setup says so and prints the commands to run ([Windows Firewall](#windows-firewall)).

Service wrappers such as NSSM or WinSW lose track of the bridge once it starts its successor, after an update or on a Scoop install, so use setup's task instead. A Scoop install's bridge keeps running from its copy under `~/.rho/daemon/bridge-bin` after `scoop uninstall rho`, and Windows won't let `rho uninstall` delete that copy while it runs, so run `rho daemon bridge remove` before either.

## By hand {#by-hand}

Where setup has no service manager to install into, an OS with none of systemd, launchd and Task Scheduler, run the bridge yourself on the machine's Tailscale or NetBird address, and keep it running with what that OS has:

```bash
rho daemon serve --http <its Tailscale or NetBird address>:8766
```

A bridge you start this way counts as listening. `rho machines link`, `rho machines pair` and Rho UI's link flow find it from the record it keeps in your rho home, and the pairing strings they print send devices and other machines to it. A bridge on `127.0.0.1` serves only this machine, so linking and pairing refuse it and say what to run. To add the machine in Rho UI without a pairing string, `rho daemon token rotate <name>` prints a token to paste with the bridge's address ([Over HTTP](/daemon#over-http)).
