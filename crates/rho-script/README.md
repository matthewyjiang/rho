# rho-script

Reads and runs the [Starlark](https://github.com/bazelbuild/starlark) files
(`.star`) that extend [Rho](https://github.com/matthewyjiang/rho).

- **Read a file without running it.** `read` returns what the file's
  `extension(...)` says about itself. `language` describes everything it can
  say, and the reference on the docs site is made of it.
- **Ask a file a question.** `Script::ask` calls one of its functions with JSON
  and returns JSON. The caller sets the time, the limits and how programs run.
  A script reaches nothing else.

```rust
let source = r#"extension(
    name = "Example",
    version = "0.1.0",
    api = "experimental-1",
    description = "Shows how a file is read",
    providers = [],
)"#;
let extension = rho_script::read("example.star", source.into()).unwrap();
assert_eq!(extension.name, "Example");
```

The crate knows no model provider, Git host or command: `rho-providers` and the
Rho app say what a file's fields mean. It is published because `rho-providers`
depends on it. Its API follows what Rho needs and can change in any 0.x release.
