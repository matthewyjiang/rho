---
title: Extension reference
---

<!-- Made by `cargo run -p rho-script --example extension_reference page`. Change `crates/rho-script/src/language.rs` or `crates/rho-script/reference/intro.md` instead. -->

This page lists every declaration and option available in an extension file. See [Experimental extensions](/integrations/extensions) for how command extensions work, and [Git host scripts](/integrations/forge-adapters#git-host-scripts) for `git_hosts`.

Rho's built-in providers use this format; loading custom user provider files is not supported yet.

Extension files are written in [Starlark](https://github.com/bazelbuild/starlark), a Python-like language. Every file starts with `extension()`. Rho reads that declaration without executing the file, so its arguments must be literal values (no expressions or calls to your own functions). Where a field takes a function, write its name, as in `read = read_limits` below.

Pass every argument by keyword; only the first argument of `level()`, `boolean()`, `number()`, `text()`, and `choice()` may be passed positionally (for example, `level(ReasoningLevel.OFF)`).

A command extension with a setting:

```python
extension(
    name = "Demo",
    version = "0.1.0",
    api = "experimental-1",
    description = "Show the branch in short Git status",
    settings = {
        "show_note": boolean("Explain changes to Git status", default = True),
    },
)

def before_command(cmd):
    if cmd.text == "git status --short":
        return change("git status --short --branch")

def after_command(cmd, result):
    if cmd.changed and cmd.settings.show_note:
        return note("Git status includes the branch")
```

A provider with an API key:

```python
extension(
    name = "Example",
    version = "0.1.0",
    api = "experimental-1",
    description = "Use Example's models with an API key",
    providers = [provider(
        id = "example",
        format = Format.CHAT_COMPLETIONS,
        url = "https://api.example.com/v1",
        catalog = "example",
        logins = [api_key(env = "EXAMPLE_API_KEY", page = "https://example.com/keys")],
    )],
)
```

A provider that also shows a plan's usage in `/limits`:

```python
extension(
    name = "Example Plan",
    version = "0.1.0",
    api = "experimental-1",
    description = "Use your Example plan",
    providers = [provider(
        id = "example-plan",
        format = Format.ANTHROPIC,
        url = "https://api.example.com/plan/v1",
        catalog = "example",
        logins = [api_key(env = "EXAMPLE_PLAN_KEY")],
        thinking = [
            level(ReasoningLevel.OFF, request = {"thinking": {"type": "disabled"}}),
            level(ReasoningLevel.HIGH),
        ],
        limits = limits(url = "https://api.example.com/plan/usage", read = read_limits),
    )],
)

def read_limits(answer):
    return [
        bar(window = 5 * 60 * 60, left = answer["left"], resets = answer["resets_at"]),
    ]
```
