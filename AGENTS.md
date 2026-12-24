# AGENTS.md

Fork pull requests follow [CONTRIBUTING.md](CONTRIBUTING.md).

## Commits and pull requests

Use Conventional Commits for commit messages and PR titles:

```text
<type>(<scope>): <description>
```

- Allowed types: `feat`, `fix`, `docs`, `style`, `refactor`, `perf`, `test`, `build`, `ci`, `chore`, `revert`.
- Scope is optional but preferred when useful.
- Use a concise, imperative, lowercase description unless it contains a proper noun; do not end it with a period.
- `!` after the type or scope and a `BREAKING CHANGE:` footer mean "publish a new major". Release Please bumps the major of every affected crate when it parses either one in a squash message, including a footer copied from an intermediate commit. Use them only when the maintainer has approved a major release. Changed defaults, renamed config keys that still accept the old name, and other behavior changes ship as minors, so describe them in the PR body without the marker.
- If a stray marker reaches `main` from a squash-merged PR, fix it before the release PR merges: put the full corrected Conventional Commit, without the marker, between `BEGIN_COMMIT_OVERRIDE` and `END_COMMIT_OVERRIDE` in the merged PR body, then run `release-please` with `candidate-sha` empty. A version that already shipped cannot be demoted.

Examples:

```text
feat(auth): add token refresh
fix(api): handle empty responses
docs: update setup instructions
chore: bump dependencies
```

Only a maintainer-approved major release uses the marker:

```text
feat(config)!: require explicit config path

BREAKING CHANGE: the default config discovery behavior was removed.
```

For PRs:

- Prefer the most user-visible type, usually `feat`, `fix`, `docs`, or `refactor`.
- Clearly summarize what changed and why, list validation, and call out behavior changes in the summary. Fill the template's major-release section only for an approved major.
- Update documentation for important user-visible changes.
- Do not commit benchmark code, harnesses, scripts, results, or measurement receipts. Run benchmarks ad hoc outside the committed tree and put results only in the PR body. Keep real regression tests and documentation that describes behavior.
- When the diff adds or materially expands tests, follow the `rho-test-selection` skill and fill the test-gate section in the pull request template.
- When the diff ships a minor-only API compromise, follow the `rho-next-major-debt` skill, leave a `NEXT_MAJOR(...)` marker, and fill the next-major debt section in the pull request template (or delete it if none).
- Follow `rho-rust-change-validation` for check selection, result reuse, and the final gate, including the TUI proof plate. PR title/body-only updates do not require rebuilding or rerunning tests.

## Rust code

- Prefer small, cohesive modules with explicit public APIs. Keep modules private by default and export only the required crate surface.
- Avoid growing large files. Extract separable behavior into focused modules and keep tests and invariant documentation close to implementation.
- Make call sites self-documenting. Prefer enums, named methods, builders, or newtypes over ambiguous boolean or `Option` parameters. When an opaque positional boolean, `None`, or number is unavoidable, add an exact parameter-name comment, such as `set_mode(/*enabled*/ false)`.
- Match known enums exhaustively so new variants require intentional handling.
- Document new traits with their role and implementor expectations.
- For async traits, return an explicit future with a `Send` bound. Do not use `#[async_trait]` or `#[allow(async_fn_in_trait)]`.
- Avoid one-use helpers unless they materially improve readability or isolate a clear invariant.
- Follow Clippy and rustfmt style: collapse nested `if` statements when possible, inline format arguments (`format!("hello {name}")`), and prefer method references to redundant closures.
- After Rust changes, use `rho-rust-change-validation` as the source of truth for formatting, architecture, tests, SDK compatibility, and final validation.
- The vendored `rust-best-practices`, `rust-review`, and `rust-port` skills (from [BeautifulRust](https://github.com/morganlinton/BeautifulRust), pinned in `skills-lock.json`) give general Rust guidance. When they conflict with this file or a `rho-*` skill, such as on test module placement, the repo rules win. Update them with `npx skills update -p` rather than editing them by hand.

## Next-major debt

When a change must ship a worse API shape only to stay **minor-compatible**
(semver field adds, dual variants, dual-emits, temporary indirection), mark it
so the next major can clean it up in one pass.

Load `rho-next-major-debt` when changing or reviewing public contracts, choosing
a compatibility compromise, or auditing a major release. Skip it for changes
unrelated to those concerns. Run its gate before finishing relevant implementation
or review. That skill is the source of truth for:

- when debt counts vs ordinary TODOs
- the greppable `NEXT_MAJOR(<surface>): <cleanup>` marker
- where to put markers (API rustdoc / private comments / host docs)
- inventory (`rg 'NEXT_MAJOR\('`) and major cutover

Short defaults:

- Code marker is required; a tracking issue alone is not enough.
- Prefer construct/match helpers that cover every arm until major.
- Do not mark cleanups that can land in a minor.

## Architecture and module boundaries

- Separate generic infrastructure from feature policy. Rendering, transport, storage, parsing, and orchestration should consume explicit generic data rather than know individual commands, menus, providers, or features.
- Keep feature-specific construction and decisions with the owning feature. For example, a picker renderer handles labels, details, badges, and selection state, while the model picker decides which model is selected.
- Model concepts such as selected, current, unavailable, warning, or detail explicitly instead of inferring them from encoded strings or suffixes.
- Split files that accumulate unrelated responsibilities along ownership boundaries: shared types and mechanics together, feature setup and policy in focused modules.
- If a file is subject to a custom legacy line budget, refactor cohesive behavior into appropriate modules to reduce the legacy file size. Do not satisfy the budget with formatting tricks, shortened names, compressed code, or other line-count workarounds.
- Design reusable components around stable concepts rather than current UI text or provider names, so new features provide data instead of adding component conditionals.
- Avoid broad abstractions before boundaries are clear. Once a pattern repeats, extract shared mechanics and leave differing policy at call sites.

## Rust tests

Use the `rho-test-selection` skill when adding, expanding, reviewing, or deleting tests. It is the source of truth for:

- failure-mode / owner-layer gate
- Tier A/B/C keep vs reject
- determinism (no sleep-sync or known flakes)
- table-driven style and assertion rules
- PTY as the interactive TUI product gate

Short defaults:

- Prefer behavior or integration tests for user-visible logic and unit tests for focused pure logic.
- Put new test modules in sibling `*_tests.rs` files with explicit `#[path = "..."] mod tests;`.
- Prefer `pretty_assertions::assert_eq` and whole-object comparisons when available.
- Do not test static constants or removed behavior; do not lock copy behind string-contains tests.
- Avoid mutating process environment; inject environment-derived values instead.
- Interactive TUI defaults to PTY (`rho-tui-pty-testing`).
- When a test flakes in CI or locally, fix the race or the product so the run is deterministic. Do not rerun the failed job, empty-commit, or otherwise retry as the resolution.

## SQLite queries

A home can hold thousands of sessions and millions of usage rows, so a query must not cost more as they grow. `cargo test -p rho-coding-agent sqlite_plans` checks the plan of every SQL literal. If it names yours, fix the query or its index first; add a line to `EXCEPTIONS` only when something bounds the cost.

- Give each query an index that covers its filter and its order, and compare the bare column: an expression on it loses the index.
- Prefer two queries to an `OR` over two indexes: with some statistics, SQLite can pick a full scan instead.
- Work done at each model step, save, or keystroke must not reread history. Remember the last row seen and read from there.
- Page by key with a row limit, not by offset. Sort keys, not wide rows, then read the page's rows, and don't check a file per row.
- Hold a write transaction for SQL only. Parse, walk directories, and sync files before or after it.
- Run long reads off the async workers and on their own connection, so they don't block saves.

## UI copy

Interactive TUI strings follow these conventions:

- **Key hints**: capitalize key names (`Enter`, `Esc`, `Tab`, `Space`, `Ctrl+O`, `PgUp`/`PgDn`); verbs stay lowercase (`Enter confirm`, `Esc close`). Bare letter keys (`q`, `d`, `c`, `hjkl`) stay lowercase. When Enter and Esc do the same thing, use `Enter/Esc <verb>`.
- **Picker and overlay titles**: sentence case (`Loaded skills`, `Resume session`, `Sessions`, `Select provider to login`). Status-bar text may stay lowercase when it mirrors a command name.
- **Transcript errors**: lowercase `could not <verb> <object>: {detail}`. Success notices stay lowercase with no trailing period.
- **Setting help**: leave `help` empty when the label and choices are self-explanatory; write help only for non-obvious behavior, defaults, or costs.

## Rho experience tests

When operating as Rho rather than another agent such as Claude or Pi, report problems experienced with the agent harness so the Rho experience can be improved.
