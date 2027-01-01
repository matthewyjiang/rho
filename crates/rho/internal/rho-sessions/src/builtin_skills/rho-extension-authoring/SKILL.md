---
name: rho-extension-authoring
description: Write, edit and check Rho command extensions (.star) that rewrite shell commands before approval or add a note for the model. Also load for requests to change how Rho handles particular shell commands.
---

# Write a Rho command extension

1. Check the request against the reference below. Extensions cannot prompt, block a command, inspect or filter stdout, or add tools or UI. For “ask before a force push”, explain the limit, point to [permissions](https://matthewyjiang.github.io/rho/configuration/permissions) and [hooks](https://matthewyjiang.github.io/rho/hooks), and write no script. Supervised mode asks about process execution generally. A blocking hook can deny a call, not ask for confirmation. For quieter output, use a command's own quiet flag only where safe.
2. Look at `rho extensions list` and read any existing file first. Unless the user chose a project, write `${RHO_HOME:-$HOME/.rho}/extensions/<name>.star`. Start at `0.1.0`. Edit in place only if asked; any edit pauses the extension until the person approves again. Match narrowly, preserve unrelated commands, and omit `runs` and `writes` unless necessary. Never add a helper to simulate a missing capability.
3. Run `rho extensions check FILE --command '…'` on a match and a near miss. Check the JSON, fix errors and try again. Don't run the sample itself. If checking stopped at a helper, say which part you couldn't test.
4. Show the path, relevant changes and sample results. Name programs that can run before approval and where data may be written. Give the person the single command `rho extensions enable user/<name>` (or `project/<name>`). **Never enable it yourself**, even for testing. Never write grants, use `--yes`, pipe a confirmation or work around approval.
