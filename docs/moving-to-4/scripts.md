---
title: Scripts and services
---

For people who run `rho` from scripts or as a service. See [Moving to 4.0](/moving-to-4) for everything else.

## Removed commands

**What changed:** These commands are gone.

**What to do:** Use the new ones.

| Removed | Use instead |
| --- | --- |
| `rho bot chat` | `rho bot open NAME` |
| `rho bot add --name NAME` | `rho bot new NAME` |
| `rho bot rm` | `rho bot remove NAME --yes` |
| `rho bot add discord`, `rm discord`, `set`, `channel`, `access`, `lead`, `approval`, `mode`, `shell`, `web` and `can-read` | `rho bot settings NAME`, in a terminal |
| `rho daemon bridge pair NAME` | `rho machines pair --name NAME --json` |
| `rho daemon serve --http ADDR` | `rho daemon bridge setup --http ADDR` |
| `rho mcp serve --http ADDR` | `rho mcp setup --http ADDR` |
| `rho mcp remote` | `rho machines link` |
| `rho forge check LINK -- COMMAND` and `--env` | `rho forge check LINK FILE`, with an [extension that asks the command](/integrations/forge-adapters#ask-a-program) |

`rho mcp serve` without `--http` stays.

### Bots

**What changed:** Scripts can create, list and delete bots, but can no longer connect them to Discord or change their settings.

**What to do:** Run `rho bot settings` yourself, in a terminal. Bots you already set up keep working.

### Pairing

**What changed:** The pairing string now contains a one-time code valid for 10 minutes instead of a permanent token. Already paired devices stay paired.

**What to do:** Run the command when the device is ready to pair.

## Services

**What changed:** The daemon now serves both the bridge and HTTP MCP directly, each on a single address. Separate server processes no longer start. A bridge service installed by Rho switches over automatically, and devices reconnect.

**What to do:**

- **MCP server over HTTP:** Remove its service and run `rho mcp setup --http ADDR` with the options it had ([steps](/daemon#from-separate-services)). Tokens and webhooks stay.
- **Custom bridge service:** Remove it and run `rho daemon bridge setup --http ADDR`.
- **Containers:** Add `--no-service` to the setup command and keep `rho daemon run` running.
- **API keys and proxies:** If you set them only in the old service, set them for the daemon. Sessions now use its environment.

## Several machines over MCP

**What changed:** `rho mcp remote` and the `server` argument are gone. A 3.46 machine still watching sessions on a 4.0 machine this way retries for an hour before giving up.

**What to do:** Update every machine and [link them](/mcp-server#from-remotes-to-linked-machines). Use `machine` instead of `server`.
