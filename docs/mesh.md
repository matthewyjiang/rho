---
title: Machines
---

When you run Rho on more than one computer, say a workstation and a laptop, you can **link** the two machines. A link is made once, by a person, and works both ways: each machine keeps a record of the other, a credential to reach it with, and what the other may do on it. Agents on either machine will then start and talk to sessions on the other.

Linking is still being built. Today two daemons can be linked, listed, unlinked, and told what the other may do, but a linked machine can't reach the other's sessions yet, and no daemon advertises linking to clients. The command line, `rho machines`, and the Machines page in Rho UI come in later releases.

## Words

- A **machine** is a computer running Rho, named by its daemon's id, which stays the same across restarts, upgrades and a renamed host, and by its name, the host name unless you rename it. **This machine** is the one you're on.
- Two machines are **linked** once a person links them, and **unlinked** when either forgets the other.
- A **device**, such as a phone, is paired with one machine's [bridge](/bridge). It isn't a machine and doesn't run Rho.

## Linking two machines

One machine mints a one-time **link string**, and the other redeems it. The machine that mints it needs a [bridge](/bridge) the other can reach, such as one on a NetBird or Tailscale address; the one that redeems it doesn't.

1. On the machine with the bridge, a person's app calls `rho/mesh/link_code`. It answers a `rho_pair_2_…` string, good once, for 10 minutes.
2. On the other machine, a person's app calls `rho/mesh/link` with that string.

The redeeming machine first checks that the bridge answers as the machine the string names, and sends nothing of its own until it does. The two then hand each other a token, each its own, to reach the other's bridge with, and tell each other what the other may do. Both now list each other.

A link string is not a device's pairing string, and neither works as the other: a phone can't pair with a link string, and a machine can't link with a phone's string. Each says so.

Two machines that are linked can't link again until both have unlinked each other. A machine's id is no secret, so this keeps whoever holds a link string from taking over another machine's link by claiming its id. A link that never finished, as when the other machine refused the answer or went away, isn't listed, and linking again replaces it.

If a machine you link with already goes by the name of another linked machine, this machine calls the new one by that name with `-2`, `-3`, and so on added.

Linking, unlinking and changing what a machine may do all act for a person: an agent's connection can't do any of them.

## What a linked machine may do here

Each machine decides what each linked machine may do **on it**, and enforces it. It reads as a sentence: "mac may start sessions here, up to Bypass, in any folder."

- **Start sessions**: start, prompt, steer, cancel and answer sessions here. Without it, the machine may only list, read and wait for them. Links get session control only, never terminals, files, settings, secrets or pairing.
- **Up to** a permission mode: the most permissive mode a session it starts here runs in. From least to most permissive, the modes are Plan, Supervised, Allow edits, Auto and Bypass. A session it starts opens in the lower of the mode it would have had and this one.
- **In** folders: any folder, or only the folders you name on this machine, each with everything under it.

A new link may start sessions, up to **Bypass**, in **any folder**, both ways, so a build you start on the other machine never stops for an approval. Lower it on the machine that keeps it, with `rho/mesh/grant/set`. Each machine also shows what the other lets it do there, as the other last reported it; only the other machine can change that.

## Seeing and unlinking machines

`rho/mesh/list` lists this machine and each machine linked with it: its name and id, where its bridge is if it has one, what it may do here, what this machine may do there, and when the two were linked. Every linked machine is listed as not connected for now.

`rho/mesh/unlink` forgets a linked machine and revokes the token it reaches this machine with. The other machine keeps its record until it hears of it, which will happen once linked machines stay connected.

## Where links are kept

Each machine keeps its links in its credential store, in an account of their own, `mesh-links`, beside its bridge's tokens: in the store the bridge last said it reads, or the daemon's own on a machine where no bridge has started yet. If a bridge set up later reads another store than the daemon's own, links made before it started stay behind in the daemon's store and aren't listed; link those machines again. A linked machine's token is never one of the bridge's device tokens, so `rho daemon token` doesn't list or rotate it, and it can't open the bridge's WebSocket as a device would. The [protocol](/protocol#linking-machines) has the details.
