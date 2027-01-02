# rho-script

Reads and runs the [Starlark](https://github.com/bazelbuild/starlark) files
(`.star`) that extend [Rho](https://github.com/matthewyjiang/rho).

- **Read a file without running it.** `declaration::read` returns what the
  file's `extension(...)` says about itself, as JSON.
- **Ask a file a question.** `Script::ask` calls one of its functions with JSON
  and returns JSON. The caller sets the time, the limits and how programs run.
  A script reaches nothing else.

```rust
let source = r#"extension(name = "Example", logins = [api_key(env = "EXAMPLE_KEY")])"#;
let declared = rho_script::declaration::read("example.star", source.into()).unwrap();
assert_eq!(declared["logins"][0]["api_key"]["env"], "EXAMPLE_KEY");
```

The crate knows no model provider, Git host or command: `rho-providers` and the
Rho app say what a file's fields mean. It is published because `rho-providers`
depends on it. Its API follows what Rho needs and can change in any 0.x release.
