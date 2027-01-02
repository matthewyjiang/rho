---
title: Development
---

Build and check the project with Cargo:

```bash
cargo build
cargo test
```

Run the local binary without installing:

```bash
cargo run --
cargo run -- run "summarize this repository"
```

Use the local binary to test the [interactive TUI](/interactive-tui), [automation mode](/automation-cli), [configuration](/configuration), and [tools](/tools-workspace) behavior while developing.

Everything Cargo launches (`cargo run` and every test) keeps its data root (config, sessions, credentials) in `target/rho-home` in the checkout and uses the file credential store, so it never migrates or writes your real data or OS keyring. Global instructions, skills, agents, and prompts still load from `~/.rho`, as they always do. `.cargo/config.toml` forces `RHO_HOME` and `RHO_CREDENTIAL_STORE` over exported values, because the shell of a Rho session exports that session's own `RHO_HOME`. To use another home, pass it to `cargo run` or `cargo test` (cargo-nextest doesn't take this override): `cargo run --config 'env.RHO_HOME.value="/tmp/rho-dev"'`. To run exactly as the installed `rho` does, build it and run `target/debug/rho` directly.

This covers only what Cargo and cargo-nextest launch from inside the checkout. A test binary or `target/debug/rho` that you run directly, as under a debugger or in a stress loop, uses your exported `RHO_HOME` or else your real `~/.rho`: set `RHO_HOME` to a temporary directory and `RHO_CREDENTIAL_STORE=file` for it. None of this isolates a daemon, including one that `cargo run` starts: for that, use [a sandbox](#testing-with-a-real-daemon). Model catalogs follow `XDG_CACHE_HOME`, not `RHO_HOME`, so tests can still share your user cache (`~/.cache/rho` on Linux).

To reset the development home, for example when an older branch refuses a session index a newer build migrated, run `cargo run -- daemon stop` first (a development daemon outlives Cargo), then delete `target/rho-home`. Without `XDG_RUNTIME_DIR` (always on macOS) the daemon socket is `<home>/run/daemon.sock`, measured after symlinks resolve, so a `target` linked into a cache counts at its real location. On macOS a resolved home longer than 87 bytes passes the 103-byte socket limit and daemon commands fail with `SocketPathTooLong`; pass Cargo a short `RHO_HOME`, as above, there.

Setup opens by itself while no conversation model is set up, except over a resumed session, which runs on its own. `RHO_FIRST_RUN` opens it on a machine that has one. It does not clear history, credentials, or the model.

```bash
RHO_FIRST_RUN=signin rho
RHO_FIRST_RUN=model rho
RHO_FIRST_RUN=1 rho
```

`signin` opens the provider menu. `model` opens the model list. `1` opens whichever step a real first launch would open. On a configured machine that already lists models, `1` goes to the model step. To see the signed-out session, run `/logout` for the active provider.

Set `RHO_LOG` to a tracing env-filter to print spans on stderr. The terminal UI and the view of a workflow run add them to `~/.rho/state/logs/daemon.log` instead, unless you redirect stderr to a file or a pipe. It is off by default. Examples: `RHO_LOG=rho=info` or `RHO_LOG=rho=debug`.

```mermaid
flowchart LR
    edit[Edit] --> fast[validate.py fast]
    fast --> pr[validate.py full before PR]
    pr --> ci[CI gates]
```

## Testing with a real daemon

A temporary `HOME` and `RHO_HOME` don't isolate a real daemon, and many `rho` commands start one:

- To run `git` and `gh` for you, the daemon starts your account's login shell in your account's home, whatever `HOME` says. That runs your own shell files, and so finds your tokens and your signed-in `gh`.
- `gh` can reach your keyring without `HOME`. With an empty `HOME` and no D-Bus address set, `gh` 2.102 still contacted the keyring on the user's session bus.
- A daemon that `rho` starts doesn't inherit `RHO_CREDENTIAL_STORE`, so it uses your keyring unless `credential_store` in its config says `file`.
- Lock files for tokens, pairing, push, and machine links still go in your account's home.

On Linux, run it in a [bubblewrap](https://github.com/containers/bubblewrap) sandbox instead. This opens a shell in one:

```bash
dir=$(mktemp -d) && mkdir -m 700 "$dir/run" && cp target/debug/rho "$dir"
home=$(readlink -f "$(getent passwd "$(id -u)" | cut -d: -f6)")
env -i PATH=/usr/local/bin:/usr/bin:/bin TERM="$TERM" HOME="$dir" \
  RHO_HOME="$dir/.rho" XDG_RUNTIME_DIR="$dir/run" RHO_CREDENTIAL_STORE=file \
  bwrap --die-with-parent --unshare-net --unshare-pid --unshare-ipc \
  --ro-bind / / --dev /dev --proc /proc \
  --tmpfs /tmp --tmpfs /run --tmpfs "${home:?no account home}" \
  --bind "$dir" "$dir" --chdir "$dir" bash
```

In that shell, `./rho daemon start`, `./rho daemon status`, and `./rho daemon stop` work as usual. Exiting it ends everything it started, the daemon included.

The sandbox hides your account's home, `/tmp`, `/run` (so D-Bus and the keyring), your environment variables, other processes, and every network but its own loopback. The rest of the system stays readable but read-only, including any files you keep outside your home. Only `$dir` is writable and kept, so delete it when you're done.

The tests of the sandbox that commands run in (`crates/rho-tools/src/sandbox_tests.rs`) need Git, Perl and Python, and on Linux also bubblewrap and a systemd user session. Without them they print why and pass; with `CI` set they fail. Pull requests run them on Linux, and the macOS run ([macOS checks](#macos-checks)) on macOS.

On Windows they are in `sandbox_windows_tests.rs`, and CI's Windows can't run that sandbox: there it lists them as ignored and checks only that no command runs without it. So a change to the sandbox, or a new version of `mxc-sdk`, needs them run on a Windows 11 PC, from an account that isn't an administrator's elevated shell:

1. `cargo test --locked -p rho-agent-tools --lib sandbox -- --include-ignored --test-threads=1`. All must pass, none ignored. For a test program built elsewhere, set `RHO_HOME` to an empty folder and run it with the arguments from `sandbox` on.
2. `cargo build --release --locked --bin rho`. Have a channel's bot run a command with that program, and cancel one that sleeps. Then have it run another that sleeps, and end `rho.exe` in Task Manager.
3. After each, `.rho\sandbox` in your home folder has to be empty, and Task Manager must show no `powershell.exe` of the command.

## Local validation

Use the fast workflow while editing. It always checks formatting and architecture, then checks one package without compiling every target:

```bash
python3 scripts/validate.py fast --package rho-sdk
```

You can add a library test, an integration test, or a test-name filter:

```bash
python3 scripts/validate.py fast --package rho-sdk --lib
python3 scripts/validate.py fast --package rho-coding-agent --test automation_cli
python3 scripts/validate.py fast --package rho-coding-agent --test automation_cli --filter streams_json_events
```

Run the full workflow before opening or updating a pull request:

```bash
python3 scripts/validate.py full
```

The full mode runs policy and script checks, Clippy for all targets and features, normal workspace tests, the docs TUI proof-plate PTY check against the `rho` binary those tests built, a `rho` check without dev-dependency features, documentation tests, and SDK feature and downstream checks. It stops at the first failure and prints per-step timings. Both modes set `RUST_MIN_STACK` to at least 16 MiB so rustc 1.92 does not overflow its 8 MiB compile-thread stack.

Development and test profiles use reduced debug information to keep artifacts and link times smaller while retaining line-number backtraces. Set `CARGO_PROFILE_DEV_DEBUG=2` or `CARGO_PROFILE_TEST_DEBUG=2` when a debugging session needs full symbols.

### Changing the daemon protocol

While `PROTOCOL_VERSION` in `crates/rho-protocol/src/version.rs` is 0.x, a change to the wire (anything in `crates/rho-protocol/schema/protocol.json` other than descriptions and names) does not raise its minor: a client and daemon need equal versions there, so another version would part every released client from newer daemons. Do not raise it in a pull request. A frontend and a daemon of different builds may report the same version while only the newer has an addition ([Versions](/daemon#versions)). Regenerate the schema after a change:

```bash
cargo run -p rho-protocol --example protocol_schema > crates/rho-protocol/schema/protocol.json
```

A change may only add to what the last rho release shipped: [Versions and compatibility](/protocol#versions-and-compatibility) says what counts as an addition. Instead of changing or removing something released, add a new field, method or value and keep the old one. What only `main` has may still change or go. CI compares each change with the last release. To run the same check, first merge `main` into a branch older than that release, or what the release added counts as removed:

```bash
python3 scripts/check_protocol_compat.py
```

#### Keeping protocol changes mergeable

Pull requests that add methods, fields, or errors to different parts of the protocol merge cleanly in either order, with no regeneration, as long as each follows these rules. Two that add methods to the same part, such as two session methods, still meet at that part's end of the `protocol!` table, `Service`, and `ServiceCall`.

- In `rho-protocol`'s `server*.rs` modules, `declared.rs`, and `crates/rho/internal/rho-daemon/src/app/daemon_host/mod.rs`, import `methods` items through the glob (`use crate::methods::*;`, `use rho_protocol::methods::*;`), not in a list: rustfmt rewraps a whole list to fit one new name. The crate root re-exports them one per line, in name order, in `root_methods.rs`, except for a module whose public items all belong there, such as `forge`, which it re-exports whole.
- A new error code takes an unused code from -32000 to -32099 at random, not the next one: pick it with `shuf -i 32000-32099 -n 1`, not by hand, and draw again if it is taken. It goes in at its name in `ErrorCode` and in the [error table](/protocol#errors). A test holds the order and the range and refuses retired codes. Two pull requests that draw the same code still merge cleanly, so the compiler refuses the second code only on the merged `main`; the rest of these rules make conflicts rare, not every clean merge a passing one.
- Add to a sorted list, such as `NEEDS_ANSWER` in `declared.rs` or the open enums' cases in `schema_tests.rs`, at the item's place, not at the end; tests hold both in order. Write a dispatch test's requests with `numbered`, which numbers them, rather than writing request ids.
- Leave `schema/protocol.json` as the example prints it. A test holds its layout as well as its content, so a merge of two pull requests that each regenerated it needs no regeneration.

### Changing the A2UI core

`crates/rho-a2ui` is rho's [A2UI](https://a2ui.org) v1.0 core. It loads and validates catalogs, applies an agent's messages to surfaces on the renderer side, and compiles and decompiles A2UI Express, the compact notation a model writes a surface in. It is released and published on its own as `rho-a2ui`, so clients such as Rho UI can use it without the rest of rho. Its [README](https://github.com/matthewyjiang/rho/blob/main/crates/rho-a2ui/README.md) lists what it holds.

It is tested against the conformance suites Google publishes with A2UI, vendored unmodified under `crates/rho-a2ui/vendor/a2ui` with their Apache-2.0 license. `cargo test -p rho-a2ui` runs each suite as one test, and the README lists each suite's status. Never edit a vendored file. To refresh them from a checkout of [google/A2UI](https://github.com/google/A2UI), or after adding a path to `vendor/a2ui/FILES`:

```bash
crates/rho-a2ui/scripts/vendor-a2ui.sh <upstream-checkout>
```

### Changing the browser driver

`crates/rho-browser` launches chrome-headless-shell and speaks the Chrome DevTools Protocol to it over `--remote-debugging-pipe`, so the browser opens no debug port. It knows nothing about tools, permissions or sessions, and depends on no other rho crate. It is released and published on its own as `rho-browser`. Its [README](https://github.com/matthewyjiang/rho/blob/main/crates/rho-browser/README.md) describes the pipe on each platform.

`cargo test -p rho-browser` runs the connection against a fake browser on real pipes. The tests that drive a real browser are ignored by default; point `RHO_BROWSER_EXECUTABLE` at a chrome-headless-shell and run them:

```bash
RHO_BROWSER_EXECUTABLE=/path/to/chrome-headless-shell \
  cargo test -p rho-browser --test live_browser --test live_downloads -- --ignored
```

The tools have live tests of their own in `rho-coding-agent`, for the page actions and for a session's permission mode, ignored the same way:

```bash
RHO_BROWSER_EXECUTABLE=/path/to/chrome-headless-shell \
  cargo test -p rho-coding-agent --lib tools::browser:: -- --ignored
```

Each release pins one chrome-headless-shell build, with the sha256 and size of each platform's archive, since Chrome for Testing publishes no checksums. To move the pin, for example before a release:

```bash
python3 scripts/pin_chrome_headless_shell.py --latest-stable
cargo test -p rho-browser --test live_install -- --ignored   # downloads about 130 MB
```

## Windows checks

Pull requests don't run the Windows tests, because they finish last and rarely fail on their own. `.github/workflows/windows.yml` runs them on `main`. While one run is going, later merges wait and share the next one. If a run fails, look through the merges since the last green one.

For a change that could break Windows, such as code behind `cfg(windows)`, paths, file locks or processes, run them on its branch before it merges:

```bash
gh workflow run windows.yml --ref <branch>
```

The commit a release is cut from needs a green Windows run too.

## macOS checks

Pull requests run no macOS job, because the account can run only 5 at once. `.github/workflows/macos.yml` runs Clippy and the whole test suite on macOS, and `.github/workflows/macos-batch.yml` starts it on `main` once 8 merges have landed since the last run there. The summary of a run it starts links the merges since the last one.

For a change that could break macOS, such as code behind `cfg(target_os = "macos")` or `cfg(unix)`, run the checks on its branch before it merges:

```bash
gh workflow run macos.yml --ref <branch>
```

### Before a release

The commit a release is cut from needs a green macOS run. A run tests the commit its branch pointed to when it was started, and nothing cancels or replaces it. `main` can move before you start one, so give the commit its own branch. Holding other merges until the release PR is in saves repeating this.

1. Point a temporary branch at the commit and start a run there:

   ```bash
   git fetch origin main
   commit=$(git rev-parse origin/main)   # or any full commit hash
   git push origin "$commit:refs/heads/macos-check"
   gh workflow run macos.yml --ref macos-check
   ```

2. Check that the exact commit has a green run. This lists only successful runs on it, so an empty list means it has none:

   ```bash
   gh run list --workflow macos.yml --event workflow_dispatch \
     --commit "${commit:?set it to the full hash from step 1}" --status success
   ```

3. Just before merging the release PR, check that `main` is still at that commit. Anything this prints would ship without a macOS run, so start again from step 1 if it prints a commit:

   ```bash
   git fetch origin main
   git log --oneline "${commit:?set it to the full hash from step 1}..origin/main"
   ```

   The release PR itself adds only versions, changelogs, and lockfiles.

4. Delete the branch once the run has finished: `git push origin --delete macos-check`.

If the run is red, fix `main` and start again from step 1.

## Crate publish preparation

CI runs `scripts/check_crate_publish_prep.sh` before release packaging. That
script calls `scripts/crate_publish_prep.py`, which dry-runs `cargo publish` for
each library crate. The app, `rho-coding-agent`, is not published on crates.io
(`publish = false`), so it may depend on workspace crates that aren't either. A
published crate may not.

Each crate is built the same way crates.io will build it:

- A dependency on another workspace crate comes from crates.io whenever that
  version already exists there (yanked or not), even if your checkout has newer
  code under the same version.
- A dependency whose version is not on crates.io yet comes from your checkout,
  packaged by Cargo.
- A failed crates.io lookup fails the check; timeouts and 500 responses are
  never treated as "unpublished".

Because of this, a pull request that uses new APIs from another workspace crate
must also bump that crate's version and update the version required by its
dependents. Otherwise the workspace builds locally, but this check fails just as
a release would. After a major version bump on a crate, its already-published
dependents still require the old major version, so bump each dependent crate
that another crate uses alongside it.

`scripts/publish_workspace_crates.sh --dry-run` resolves dependencies the same
way. A real publish pulls every dependency from crates.io and waits for each
crate to appear there before publishing its dependents.

To run the check:

```bash
./scripts/check_crate_publish_prep.sh
```

### Publishing a new crate

The release workflows publish with crates.io trusted publishing, which cannot
create a crate: crates.io refuses a trusted publishing token for a crate that
does not exist yet. An owner publishes a new crate's first version by hand,
and `publish_workspace_crates.sh` then finds that version on crates.io and
reuses it. rho-a2ui 0.1.0 went out this way.

1. When the release PR that first releases the crate is open, check out its
   head, where the crate's `Cargo.toml` has the version the release will tag.
2. Publish it with a personal crates.io token that has the `publish-new`
   scope: `cargo publish --locked -p <crate>`.
3. On crates.io, in the crate's settings, add GitHub trusted publishers for
   `matthewyjiang/rho` with the workflows `release-please.yml` and
   `publish-crates.yml`, as the other rho crates have.
4. Merge the release PR without other changes to the crate in between, so the
   tag and the published crate match.

## Test selection

Before adding, expanding, reviewing, or deleting tests, follow the project skill
`rho-test-selection` at `.agents/skills/rho-test-selection/SKILL.md`. It defines the
failure-mode / owner-layer gate, Tier A/B/C rules, determinism requirements, and
PTY-as-product-gate defaults.

Pull requests that add tests should fill the test-gate section in the pull request template.

## Test prerequisites

CI and `python3 scripts/validate.py full` run the workspace tests with [cargo-nextest](https://nexte.st/) (`cargo install cargo-nextest --locked`). Nextest runs each test in its own process and schedules across test binaries, so a test that races another binary's tests fails there even when `cargo test` passes. Doctests stay on `cargo test --doc`.

Some integration tests spawn local fixtures and need host tools on `PATH`:

- `stdio_lifecycle_and_failure_isolation` in `crates/rho/src/tools/mcp_tests.rs` is Unix-gated and requires `python3` to run its stdio MCP server fixture.

## Interactive TUI PTY harness

Rho includes a deterministic PTY harness in `crates/rho-tui-pty` for automated interactive TUI tests. Prefer it over manual Herdr smoke tests for regressions that can be expressed as scripted scenarios. PTY is the product gate for interactive behavior; unit tests under `crates/rho/internal/rho-tui/src/tui` stay limited to pure logic.

```mermaid
flowchart TD
    ctrl[PTY controller] --> screen[Screen model]
    screen --> scenario[Named scenarios]
    scenario --> pass[Assertions]
    scenario --> art[Failure artifacts]
```

### Layers

- **PTY controller** - spawn a selected `rho` binary in a pseudo-terminal, inject keys/paste/mouse, resize, drain output, and kill-on-drop
- **Screen model** - reconstruct the visible terminal with a VT parser and assert user-visible text
- **Scenarios** - named action/assertion sequences over `RHO_TUI_TEST_MODE=matrix`
- **Artifacts** - on failure, keep raw PTY bytes, reconstructed screen, action log, and redacted env

The controller supports Unix PTYs and Windows ConPTY. The broader scenario suite still targets Unix; a shared native smoke test exercises startup, multiline Unicode paste, composer navigation, submission, and exit on Windows as well.

### Run harness self-tests

```bash
cargo test -p rho-tui-pty
```

### Run the CI smoke scenarios

```bash
cargo test -p rho-coding-agent --test tui_pty
```

Smoke scenarios cover startup/stream/exit, cancel-and-resubmit, resize-during-stream, scroll-during-stream, and terminal restoration.

On Linux, the startup smoke test launches Rho with a 1 MiB main-thread stack, matching the [Windows linker default](https://learn.microsoft.com/en-us/cpp/build/reference/stack-stack-allocations). This catches debug async-frame overflows that Linux's larger default stack would hide.

The native smoke test runs in the Linux CI job on every pull request, and in the [Windows](#windows-checks) and [macOS checks](#macos-checks):

```bash
cargo test -p rho-coding-agent --test tui_pty_native
```

Windows uses [ConPTY](https://learn.microsoft.com/en-us/windows/console/createpseudoconsole), which requires Windows 10 version 1809 or later. This focused test does not replace the Unix scenario suite or prove every Windows terminal interaction.

### Run one scenario locally

```bash
cargo build -p rho-coding-agent
cargo run -p rho-tui-pty --bin rho-pty-scenario -- --list
cargo run -p rho-tui-pty --bin rho-pty-scenario -- --bin target/debug/rho startup_stream_exit
cargo run -p rho-tui-pty --bin rho-pty-scenario -- --bin target/debug/rho --smoke
cargo run -p rho-tui-pty --bin rho-pty-scenario -- --bin target/debug/rho --timing startup_stream_exit
cargo run -p rho-tui-pty --bin rho-pty-scenario -- --bin target/debug/rho --timing startup_first_frame
```

`--timing` records wait latency samples. For first-frame paint, compare the named `wait_for_text:rho` sample rather than mixed p50/p95/p99 across unrelated waits. Do not treat those milliseconds as a CI budget.

Failure artifacts default to a temp directory (or `--artifacts <dir>`). Successful runs do not retain artifacts. `--shots <dir>` writes an SVG picture of the screen at the end of each phase, whether the scenario passes or not.

### Docs site

The site at <https://matthewyjiang.github.io/rho/> is built with Astro and Starlight from `docs/`:

```bash
npm ci
npm run docs:dev      # local server at http://localhost:4321/rho
npm run docs:build    # writes docs/dist and checks old URLs still resolve
```

It needs Node 22.23.4 or newer. Pages are the markdown files under `docs/`, and each one needs a `title` in its frontmatter. Add a page to the sidebar in `docs/src/nav.ts`. `docs/url-parity.txt` lists every URL the site has served; `docs:build` fails if one stops resolving, so when you move or rename a page, leave a redirect at the old path. Never delete a line from it. Astro caches rendered pages in `docs/node_modules/.astro`; the changelog pages include `crates/*/CHANGELOG.md`, so delete that folder if they look stale after a changelog edit.

### Change what an extension file can say

The types in `crates/rho-script/src/language.rs` describe everything an extension's file can say. Their comments are the text of the [extension reference](/integrations/extension-reference), so write them for extension authors. After a change, write the JSON and the page again; a test fails while they're stale:

```bash
cargo run -p rho-script --example extension_reference > crates/rho-script/reference/extensions.json
cargo run -p rho-script --example extension_reference page > docs/integrations/extension-reference.md
```

### Regenerate the docs TUI proof plate

Dark and light proof plates are captured from matrix-mode PTY sessions (not
hand-drawn), the dark one in the `rho-blue` theme:

- dark (README + site): `docs/assets/rho-ui-demo.svg` and `docs/public/assets/rho-ui-demo.svg`
- light (site only): `docs/public/assets/rho-ui-demo-light.svg`

After TUI layout or chrome changes, regenerate those paths:

```bash
bash scripts/check_docs_ui_demo.sh --write
```

Detect drift without writing:

```bash
bash scripts/check_docs_ui_demo.sh --check
```

The CI Linux workspace build and `python3 scripts/validate.py full` run the check. The generator needs a Unix PTY and a debug build because `RHO_TUI_TEST_MODE=matrix` is debug-only. Load-volatile fragments (tool durations and statusline usage) are pinned in the SVG. The header package version is pinned at capture input via `RHO_TUI_DISPLAY_VERSION` so release bumps do not force a regen.

### Environment isolation

Scenarios launch Rho with:

- temporary `HOME` and `--config`
- `RHO_TUI_TEST_MODE=matrix` (debug builds only)
- host terminal markers stripped (`TMUX`, `TERM_PROGRAM`, Herdr vars, editor markers, and related identity env)
- `web_search.mode = "off"` in the isolated `config.toml` and `check_for_updates = false` in its `clients/tui.toml`

### When to use Herdr instead

Run Rho in a separate [Herdr](/integrations/herdr) pane for exploratory checks, novel bugs that are not yet encoded as scenarios, or parity checks against a real terminal renderer. A debug build started with `RHO_TUI_TEST_MODE=matrix` uses the same offline fixture provider as the PTY scenarios.

## Performance investigations

Run performance comparisons ad hoc. Record the commands, source commits, environment, results, and interpretation in the pull request body. Do not commit benchmark code, result reports, or comparison charts.

## Workflow limits and cancellation tests

Workflow planning policy lives in `crates/rho/internal/rho-workflow/src/planning_limits.rs`. Named budgets cover source modules, evaluator work and heap, values, graph structure, schemas, runtime output, templates, prompts, argv, and inputs. Runtime limits are frozen into the plan. Budget errors identify the budget, limit, and requested value.

The evaluator heap metric matches Starlark's enforced quantity: mutable-heap peak plus frozen-heap allocated bytes. `graph_bytes` covers the entire serialized scoped program, including its root and input schemas, rather than just the root graph. The planner process also has a coarse OS memory backstop: `RLIMIT_AS` on Linux and a Job Object process-memory commit limit on Windows.

Workflow schema v1 forbids source-controlled environment entries; `environment_expansion_bytes` keeps a one-byte budget floor.

The cross-process cancellation acceptance test starts a real workflow owner, waits on a Unix socket until a compiled command node is active, and starts a second Rho process to run `workflow cancel`. Linux `pidfd_open` checks that the command process exits. Explicit readiness and process completion synchronize the test; deadlines bound acknowledgement and cleanup without collecting timing samples.

After building Rho, run:

```bash
python3 scripts/test_workflow_cancellation.py --rho target/debug/rho
```

The test requires Linux with Unix sockets and `pidfd_open`, and `rustc` on `PATH`. It points `HOME` and `RHO_HOME` at a temporary directory, so your agents, config, and credential files don't affect the result. That doesn't hide API keys in your environment or your keyring, but the test's one command node needs no credentials, and it starts no daemon.

## Provider identity and auth modes

A provider identifies one API or product surface. If two login methods use the same API base, wire protocol, and model catalog, add both to that provider's `auth_modes` list rather than adding a second provider. The first mode is the default. Keep separate providers when endpoints, protocols, catalogs, or product surfaces differ. For example, OpenRouter API-key and OAuth access share `openrouter`, while the OpenAI API and Codex remain `openai` and `openai-codex`.

When retiring a same-API provider name, add a load-time alias that selects both the canonical provider and the matching auth mode. New config, model references, favorites, runtime identities, and cache entries must use the canonical provider name.

## Model integration layers

Model integrations are split into three layers:

- `crates/rho-providers/src/model/` defines provider registry, catalog, and application model support without wire types.
- `crates/rho-providers/src/protocol/` converts the canonical SDK model to and from API wire formats. OpenAI Chat Completions, OpenAI Responses, Anthropic Messages, and Google Gemini Generate Content are implemented here.
- `crates/rho-providers/src/providers/` owns credentials, endpoint selection, headers, retries, continuation state, and transport policy for each provider. Multiple providers may consume one protocol codec.

Keep provider-specific fields in protocol or provider modules unless the agent needs the underlying concept. Adding a protocol stub does not make a provider available: provider identity, authentication, model discovery, runtime construction, and documentation must be implemented separately.

## Architecture guardrails

Run the lightweight architecture checks before submitting structural changes:

```bash
python3 scripts/check_architecture.py
python3 scripts/check_architecture.py --self-test
```

The script uses only the Python standard library and reads policy from `scripts/architecture.json`. It enforces these repository policies:

- Hand-written production Rust files under workspace crate `src/` directories, plus crate `build.rs` files, have a 1,000-line default budget (`default_production_line_budget`).
- Dedicated test files, including files under a `tests/` directory and `*_test.rs`, `*_tests.rs`, or `tests.rs`, are excluded. Inline tests still count toward their production file's budget.
- Generated Rust files are excluded only when their exact path and reason are recorded in `generated_files` in `scripts/architecture.json`. There are currently no generated-file exclusions.
- Existing oversized production files are listed explicitly in `legacy_file_budgets`. Their ceilings prevent further growth and should be lowered or removed as the files are split.
- `crates/rho-providers/src/credentials` must remain independent of `model`, keeping credential storage separate from model runtime metadata (`forbidden_dependencies`).
- Settings, credentials, the CLI and updating, in the application and its private crates, must not name `app`, which is built on them. This is a `forbidden_source_patterns` entry, whose `roots` may be files, directories or globs, so it covers new `config_*.rs` files too.
- Settings (`config*`, `provider_config*`, `credential_*` and `toml_text*` in `crates/rho/src`), including tests, must not depend on the application's `tools` module. Settings own the MCP and OpenAPI schemas. Tools turn those values into sessions and requests. The rule does not cover SDK assembly in `sdk_config.rs` or imports of the separate `rho_tools` crate.
- `crates/rho/src/main.rs` has a 50-line thin-binary budget so application orchestration remains in the library (`thin_binary_budgets`).
- `crates/rho/src/app` may not name `rho_tui`, except in the few files that open the TUI or use what it shares, so application code also runs without a terminal. `crates/rho/internal/rho-tui/src/terminal_input`, which the TUI and prompts printed outside it share, names neither `tui` nor `app` (`forbidden_source_patterns`).
- Put private app crates under `crates/rho/internal/` with `publish = false` and a path dependency from the app. Cargo includes them in workspace builds and tests automatically. Do not list them in `workspace.members`: Release Please uses that list to propose version bumps, and counts changes under `crates/rho/` toward the app's release.
- `rho-workflow` is an unpublished dependency of the application. It owns planning, saved records and execution. The application supplies resolved nodes and executors and delivers hook observations.
- `crates/rho-script` reads and runs the `.star` files behind providers, Git hosts and extensions. It knows none of them: their owners say what a file's fields mean. It is published, because `rho-providers` depends on it, and of rho's crates it may depend only on `rho-sdk`.
- Built-in model providers are `.star` files in `crates/rho-providers/providers`. A new file also needs its line in `FILES` in `src/provider_files.rs`; a test checks both.
- `rho-git` is an unpublished crate that the terminal, the daemon, sessions and pull requests share. It owns Git commands, repository discovery, remote URLs and publication checks. The application decides which programs a checkout may run and manages the lifetime of worktrees.
- The private `rho-daemon` crate owns the live daemon: its API over the local socket and the network, the sessions it runs, and the machines linked with it. It must not use the application, the command-line parser or a terminal library. The application parses commands, prints their results and chooses the usage ledger. The TUI must not use `rho-daemon`: it reaches the daemon through `rho-daemon-link`, which also looks up releases for the changelog and for updates.
- The private `rho-tui` crate owns the full-screen UI and what terminal commands share with it: terminal input, the clipboard, the editor, the `rho doctor` report, the changelog and transcript files. It must not use the application, the command-line parser, the ACP library or `rho-daemon`, and nothing below the application may use it. The application turns the command line into launch values. Its public surface is the `pub use` lines in its root.
- The private `rho-acp` crate is the ACP server behind `rho acp`: it serves an editor over stdio, on ACP v1 and v2, as one of the daemon's clients. It must not use the application, the command-line parser, `rho-tui` or `rho-daemon`, and nothing below the application may use it. The application turns the command line into a `Launch`.
- The private `rho-herdr` crate tells Herdr what a session is doing. `rho run` and `rho acp` use it without a terminal, so it uses no other rho crate.
- The private `rho-daemon-records` crate owns queued writes, versioned session files and synchronous disk waits. Jobs, pull requests and background history choose their record formats and when to wait for saves.
- The private `rho-pull-requests` crate owns forge settings and providers, checkout discovery, polling, watches, session records and news. The daemon reads settings, supplies the clock and login, and delivers news to sessions.
- The private `rho-host-process` crate owns login discovery and caching, supervised commands and sanitized child environments. Callers choose programs, pass session variable names to exclude, and manage the lifetime of the shared login.
- Git (`crates/rho/internal/rho-git`), workspace and worktree code (`workspace*` and `worktree*` in `crates/rho/src`), tests included, must not import `config`. Callers pass it the setting values it needs (`forbidden_source_patterns`).
- Pull request code must not depend on `daemon_host`. Providers own forge selection and execution; the host supplies the machine login and handles RPC deadlines and streams.
- The pull request tools ask the channel which projects it shares on each call. The inbox checks the target against those projects without depending on the bot.
- Pull request news supplies the card and ordered events. The turn boundary builds the transcript row and uses the shared notification policy for urgency and IDs.
- Pull request code must not depend on `daemon`. Forge commands also run standalone, so both callers use `user_login` for account and shell discovery. The daemon still owns account locks.
- The bot and session control use `grant_limits` for workspace access and mode caps. Scope intersection stays in `caller_context`, which the bot must not import.
- The bot, mesh and shared setup use `app::state_file` directly for durable JSON. The bot still uses mesh for live peer requests.
- The bot can read saved state without the daemon. Both use `paths::daemon_state_dir` to locate that state under the supplied Rho home.
- Bot approvals and a session's own questions share `question_id::QuestionId` across restarts. The bot manages approvals without depending on `self_questions`.
- The bot and the session prompt parser both use `context_fence` to quote text for the model. The bot must not depend on `prompt_content`.
- The bot does not depend on the machines command. Both use `paths::shown_folder` with the home directory each caller supplies.
- The bot writes turn text and decides when to remind the model. The session host supplies the registered shell tool name, appends the text to the prompt and builds the reminder transcript row. The bot supplies individual chat news lines. Only the session host turns them into model context for a private turn.
- The private `rho-bot` crate owns the bot registry, saved records, permissions, approvals, Discord delivery and channel turns. The host supplies the clock and Discord client configuration, looks up live links, runs peer requests and opens and observes work sessions. The host also renders the redacted news the bot keeps for each watch.
- `rho-gateways::discord` owns Discord IDs, mentions, transport, replies, history and read positions. The bot decides who may start work, what to send, what fits in a prompt and when to save progress.
- `forbidden_source_patterns` match sequences of tokens. The scanner returns only identifiers, `::`, `{`, `}`, `;` and `,`, so a sequence that names anything else, such as `<`, `.` or `(`, could never match and is an error. An `allow` entry for a file that no sequence matches any more is an error too, so these lists only get shorter.
- `crates/rho/internal/rho-tui/src` draws through `rho-tui-parts`. Only the listed files may use ratatui's `widgets` or `Buffer`, draw on the frame, or place a `Rect` themselves (`forbidden_source_patterns`).
- Package dependency boundaries are also declared in `forbidden_package_dependencies` so lower-level crates cannot depend on the application or reverse the intended layering. `crates/rho-protocol` depends on no other rho crate, so an SDK or application major release cannot break frontends that only speak the daemon protocol. `crates/rho-a2ui` depends on no other rho crate either, so clients such as Rho UI can use the A2UI core without the rest of rho. `crates/rho-browser` depends on no other rho crate, so the browser driver stays generic: tools, permissions and sessions build on it.
- The private `rho-sessions` crate owns agent and session assembly, saved chats, child execution and the tool registry. The application supplies live session, trigger and channel tools, chooses the usage ledger and owns daemon routing. Session workflows run here; the CLI selects the foreground view.
- The private `rho-other-agents` crate owns outbound ACP and CLI runtimes, their launch inputs, and delegated run records. The application chooses the session, instructions, credentials, and approvals. It also owns usage probes. Host tools share `cli_runtime::child_termination` and `acp_runtime::elicitation_form` with the adapters.

Current legacy file budgets are: none.

Do not raise a budget just to make a check pass. Prefer extracting a cohesive module and reducing the recorded ceiling. If a generated file must be added, list its exact repository-relative path with a non-empty reason so the exclusion remains reviewable. When changing the scanner or policy, update its self-tests and this documentation together.

## Rust toolchain and MSRV

The `rho-sdk` minimum supported Rust version (MSRV) is **1.86**. The
`rho-coding-agent` application MSRV is **1.92** because its terminal,
credential, and terminal-native Mermaid rendering dependencies require a newer
compiler. Both values are declared as `package.rust-version` in Cargo metadata
and tested in CI.

Every other CI job, and the release builds, use the one Rust version named in
`.github/rust-toolchain.toml`. Dependabot raises it in a pull request of its own,
so fix a new version's Clippy lints there, and run the
[macOS checks](#macos-checks) on its branch, because pull requests run none. The
file does not change the toolchain your own builds use. The Arch and Fedora
packages build with their distribution's Rust.

rustc 1.92.0's default compilation-thread stack is 8 MiB. Type-checking this
workspace's dependency graph (and some individual crates such as `hashbrown`,
`syn`, `toml_edit`, and `num-traits`) overflows that stack. rustc reports it
as SIGSEGV plus `RUST_MIN_STACK=16777216`, or as a query ICE (`active query
job entry` / `DepNodeIndex` pack assert). `.cargo/config.toml` sets
`RUST_MIN_STACK` to 16 MiB when the variable is unset. `validate.py` raises
any smaller value to that floor. If the crashes come back, try a lower
`CARGO_BUILD_JOBS`.

When either MSRV changes, update the matching Cargo manifest, this section, and
CI together. An MSRV increase must not ship as a patch release. On a stable
major line, an SDK MSRV increase requires at least a minor version increase and
must be called out in release notes. Emergency compiler requirements caused by
a security or soundness fix may skip normal notice, but still require
coordinated metadata and CI updates.

Embedders only need the SDK crate's declared `package.rust-version`. See
[SDK installation](/sdk/installation#minimum-supported-rust-version).
