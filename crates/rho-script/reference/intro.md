---
title: Extension reference
---

<!-- Made by `cargo run -p rho-script --example extension_reference page`. Change `crates/rho-script/src/language.rs` or `crates/rho-script/reference/intro.md` instead. -->

This page lists every declaration and option available in a model provider extension file. Command extensions, settings, and Git hosts will be added here later; until then, see [Experimental extensions](/integrations/extensions).

Rho's built-in providers use this format; loading custom user provider files is not supported yet.

Extension files are written in [Starlark](https://github.com/bazelbuild/starlark), a Python-like language. Every file starts with `extension()`. Rho reads that declaration without executing the file, so its arguments must be literal values (no expressions or calls to your own functions). Where a field takes a function, write its name, as in `read = read_limits` below.

Write every field with its name. Only the first field of `level()` can go without it: `level(ReasoningLevel.OFF)`.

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
