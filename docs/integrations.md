---
title: Integrations
---

Rho ships host and shell integrations in the binary. You do not install a plugin store or run init hooks for the pieces below.

| Integration | Role | Page |
| --- | --- | --- |
| Herdr | Agent state, session restore, host image paste under a Herdr workspace | [Herdr](/integrations/herdr) |
| RTK | Rewrites agent shell commands when the `rtk` binary is on `PATH` | [RTK](/integrations/rtk) |
| MCP | Native stdio and Streamable HTTP tools | [Model Context Protocol](/integrations/mcp) |
| OpenAPI | Read-only REST tools generated from an OpenAPI spec | [OpenAPI](/integrations/openapi) |
| ACP | Run Rho in Zed, [T3 Code](/integrations/acp/t3-code), and other editor hosts | [Agent Client Protocol](/integrations/acp) |
| Extensions | Change shell commands before approval and annotate their results | [Experimental extensions](/integrations/extensions) |
| Agent Plugins | Local packages installed by the user; Rho has no plugin store or remote registry | [Agent Plugins](/integrations/plugins) |
| Forge adapters | Connect Gitea, GitLab or another source control forge with a small program of your own | [Forge adapters](/integrations/forge-adapters) |
| Discord | A bot of yours that people can @ in the channels you choose | [The bot](/bot#discord) |
| Grok Bot | Drive Rho sessions on your machines from a Grok Bot, with webhook updates | [Grok Bot](/integrations/grok-bot) |

All stay optional. Outside Herdr, Rho skips host reporting. Extensions start disabled. MCP stays inert until you add an enabled server under `[mcp.servers]` or a plugin package provides one. OpenAPI stays inert until you add a source under `[openapi]` or a trusted project declares one in `.rho/openapi.toml`. Agent Plugins load only from the explicit plugin roots. Disabled packages stay visible in `rho plugins list` but do not contribute components.

Check setup with `/doctor`. Inspect MCP with `/mcp` or `rho mcp list`. Manage packages with `rho plugins`.

## Community

Products that ship their own Rho adapters are listed on [community integrations](/integrations/community). Rho does not maintain those adapters.
