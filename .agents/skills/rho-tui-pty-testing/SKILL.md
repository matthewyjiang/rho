---
name: rho-tui-pty-testing
description: Test Rho's interactive TUI with the deterministic PTY harness. Use when changing or validating TUI rendering, input, keybindings, pickers, scrolling, commands, lifecycle state, startup, shutdown, resize, paste, cancellation, or terminal restoration.
compatibility: Requires a buildable Rho checkout. Unix PTY support is required for scenario runs.
---

# Test the Rho TUI with the PTY harness

Use the `rho-tui-pty` crate to spawn a compiled Rho binary in a pseudo-terminal, inject input, reconstruct the visible screen, and assert user-visible behavior. This is the primary automated interactive TUI path.

For whether a TUI change needs a PTY scenario vs a pure unit test, follow `rho-test-selection` first.

## Preconditions

- Run from the Rho repository root.
- Prefer debug builds so `RHO_TUI_TEST_MODE=matrix` is available.
- Capture verbose command output in temp logs.

## Build

```bash
BUILD_LOG=$(mktemp /tmp/rho-tui-build.XXXXXX.log)
cargo build -p rho-coding-agent >"$BUILD_LOG" 2>&1
```

On failure, inspect focused excerpts and stop.

## Run the CI scenario suite

```bash
TEST_LOG=$(mktemp /tmp/rho-pty-suite.XXXXXX.log)
cargo nextest run -p rho-coding-agent --test tui_pty >"$TEST_LOG" 2>&1
```

Every launch runs as `rho` does for a user: the TUI starts a daemon in the isolated home when none runs, and follows its session. Rho has no other TUI, so a scenario needs no host setting.

CI runs exactly the `assert_pass` tests in `crates/rho/tests/tui_pty.rs`. Key scenarios:

- core lifecycle: `startup_stream_exit`, `cancel_and_resubmit`, `type_during_stream`, `resize_during_stream`, `scroll_during_stream`, `terminal_restoration`
- fragility champions: `streaming_markdown_stability`, `spinner_activity_anchor`

## Run one scenario

```bash
cargo run -p rho-tui-pty --bin rho-pty-scenario -- --list
cargo run -p rho-tui-pty --bin rho-pty-scenario -- \
  --bin target/debug/rho \
  --artifacts /tmp/rho-pty-artifacts \
  startup_stream_exit
```

Useful flags:

- `--smoke` runs the `smoke: true` scenarios locally; it does not decide CI coverage
- `--timing` prints wait latency samples and p50/p95/p99
- `--artifacts <dir>` writes failure bundles
- `--bin <path>` selects the Rho binary
- `--shots <dir>` writes pictures of the screen to a new or empty directory (below)

## Take pictures

`--shots <dir>` writes an SVG of the reconstructed screen each time a phase of the
scenario ends: at the next `Step::Phase` (`set_phase` in a custom step), when Rho is
told to exit, or where the scenario fails. The file is numbered and named after the
phase it shows, such as `03-open_context.svg`. A frame that equals the last one is
left out but keeps its number, so names match between two binaries.

To get a picture at some point, end a phase there. Wait for the finished frame
first, as for an assertion, or the picture catches it half-way.

`file-pr` says when a pull request needs pictures, and how to take and publish them.

## Regenerate the docs TUI proof plate

Follow the **TUI proof plate** section in `rho-rust-change-validation` for check
selection, regeneration, and the generated assets to commit. A successful full
validation run already covers the proof plate; do not repeat it on unchanged
inputs. It requires a Unix PTY and a debug build (`RHO_TUI_TEST_MODE=matrix`).

## Fixture matrix prompts

Scenarios use `RHO_TUI_TEST_MODE=matrix` automatically. Exact prompts:

| Prompt | Deterministic behavior |
| --- | --- |
| `fixture stream` | Streams reasoning and assistant chunks |
| `fixture tool` | Writes `.rho-tui-fixture-output.txt` via `write` |
| `fixture questionnaire` | Red/blue questionnaire |
| `fixture progress tool` | Progress updates then fixed result |
| `fixture delay` | Partial output, long wait for cancellation |
| `fixture tools call <json>` | Calls any tool: `<json>` is one `{"tool", "arguments"}` object or an array, made in one turn; ends with `tools calls complete: <count>: <first line of the last result>` |
| `fixture sessions call <json>` | Makes the `sessions` calls `<json>` gives in one turn; `$NEW` is the last started session, `$WORKSPACE` the workspace |
| `fixture markdown headings` | Streams ATX headings across split deltas |
| `fixture markdown emphasis stream` | Streams stable prose, then open emphasis, then close |
| `fixture bulk one` / `fixture bulk two` | Long transcript for scrolling |
| other text | `fixture response: <prompt>` |

## Writing or extending scenarios

1. Add steps in `crates/rho-tui-pty/src/scenarios.rs`.
2. Assert user-visible text from the reconstructed screen, not internal status strings.
3. Use bounded waits (`wait_for_text`, `wait_for_quiet`, `wait_for_exit`), never fixed-only sleeps as the sole sync.
   Prefer `wait_for_screen` for custom conditions; a hand-written loop drains with `pump` (returns on
   the next output). The screen model holds the last whole frame while a synchronized update is open,
   so no reader sees a half-written frame.
   To prove something did *not* happen, wait for a later in-order effect of the same input (the hover
   hint returning, a scroll landing), then assert; avoid fixed "must not appear within N ms" windows.
4. Type through harness helpers so paste-burst detection does not swallow Enter. `type_text` paces
   keys for the main/side composer and questionnaire entries; `type_into_field` sends one burst to
   pickers, search prompts, and unmasked text inputs, then waits for the echo left of the cursor.
5. Keep scenarios independent of the developer HOME, credentials, and host terminal markers.
   Matrix launches are offline: every proxy points at a refusing loopback port and only loopback
   bypasses it, so mock servers must listen on `127.0.0.1`/`localhost`.
6. Run a scenario in CI by adding an `assert_pass` test to `crates/rho/tests/tui_pty.rs`. `smoke: true` only adds it to the local `--smoke` subset.
7. Keep scenario sync deterministic under load. Wait only on conditions that stay true until the scenario advances. Intermediate or timer-driven states race on slow CI - wait on the durable outcome instead, and unit-test short-lived rendering next to the pure function. Fix the wait target before you raise the timeout.

## Failure artifacts

On failure, inspect:

- `raw.pty` - full PTY byte stream
- `screen.txt` - reconstructed visible screen
- `actions.log` - timestamped action timeline
- `report.json` - structured summary with redacted env

## Harness self-tests

```bash
cargo test -p rho-tui-pty
```

These cover timeouts, child exit codes, resize, kill-on-drop, and screen parsing without launching Rho.

## Guidance and report

- Prefer semantic screen text over raw ANSI snapshots.
- Do not require pixel-perfect terminal emulator parity.
- Keep performance timing advisory unless a metric is known-stable.
- Report the scenario ids, pass/fail, artifact paths, and any skipped platform capability.
