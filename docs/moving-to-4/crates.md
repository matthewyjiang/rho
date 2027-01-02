---
title: Rust crates and protocol
---

For people who build on `rho-sdk`, `rho-providers` or `rho-protocol`, or who talk to the daemon in another language. See [Moving to 4.0](/moving-to-4) for everything else.

## rho-sdk

Nothing breaks.

## The daemon's protocol

**What changed:** Rho 4.0 and Rho 3 reject each other's connections. The 4.0 betas use protocol 0.2, and these JSON fields and methods are removed:

| Removed | Use instead |
| --- | --- |
| `methods` in `rho/provider/list` responses | `setup`, on each provider |
| `rho/auth/cliproxyapi/get` and `rho/auth/cliproxyapi/set` | `setup` and `rho/provider/setup` |
| `workspace` in `rho/extensions/list`, `setEnabled` and `setSetting` | Nothing. Extensions belong to the user, not to a project. |
| `origin` in the `add` action of `rho/extensions/prepare` | Nothing. Rho always adds to `~/.rho/extensions`. |
| `project` in `rho/extensions/list` responses | Nothing |
| The `forges` table in `rho/config/table/get` and `set` | Nothing. Extensions connect Git hosts. |
| `config` as the `source` of a host in `rho/forge/list` | `extension`, `built_in` or `signed_in` |
| `child_threads` in session setup | Nothing. The daemon always runs subagents. |

`rho/provider/list` now needs the `answer` capability.

**What to do:** Send version `0.2` in `rho/hello` and replace any removed fields or methods above. If you call `rho/provider/list`, declare `answer` in the hello too. See [Protocol](/protocol).

## rho-protocol

**What changed:** In 2.0, each message uses a single flat type instead of an outer wrapper type. The JSON wire format is unchanged.

**What to do:** Update the renamed types and methods listed in [Renamed in rho-protocol](/moving-to-4/renamed#rho-protocol). Read fields directly from the message type (such as `params.runtime` instead of `query.runtime`), and construct messages with `new` and its builder methods.

## rho-providers

**What changed:** In 5.0, Kimi Code and OpenRouter no longer have provider-specific sign-in types. Saved credentials remain valid.

**What to do:** Update any renamed items from [Renamed in rho-providers](/moving-to-4/renamed#rho-providers). To check for a Kimi Code sign-in, call `ProviderAuthentication::has_credentials(store, "kimi-oauth")`.
