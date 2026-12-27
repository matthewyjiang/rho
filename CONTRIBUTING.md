# Contributing

Thanks for contributing.

## Setup

This repo expects Rust **1.92** (`mise.toml`).

From the repo root:

```bash
cargo build
cargo test
```

Local workflow, the PTY harness, and MSRV details live in the
[development docs](https://matthewyjiang.github.io/rho/development).

## Pull requests

- Use [Conventional Commits](https://www.conventionalcommits.org/) for the PR title and commits: `type(scope): description`. Types: `feat`, `fix`, `docs`, `style`, `refactor`, `perf`, `test`, `build`, `ci`, `chore`, `revert`. Description is imperative and lowercase, with no trailing period.
- You must follow the pull request template. Delete sections that do not apply.
- `!` and `BREAKING CHANGE:` publish a new major. Use them only after the maintainer approves a major release. Describe behavior changes that ship in a minor without them.
- If an AI made the change, end the body with one factual line naming the model and harness. If several models were used, name each one and what it did.
- Before a code PR, run `python3 scripts/validate.py full`. Title or body-only updates do not need a rebuild.
- Update docs for user-visible behavior.
- Run benchmarks ad hoc outside the committed tree. Put results only in the PR body; do not commit benchmark code, harnesses, scripts, results, or measurement receipts. Keep real regression tests and behavior documentation.
- New or expanded tests follow `.agents/skills/rho-test-selection/SKILL.md`. Test a failure mode, not copy. Interactive TUI behavior uses the PTY harness.
- A worse API kept only for minor compatibility needs a `NEXT_MAJOR(...)` marker. See `.agents/skills/rho-next-major-debt/SKILL.md`.

## What we check before merging

Most review rounds go to these points. Read them before you start, and go through them again before you mark a pull request ready.

**Ask first.** Open an issue with the problem and your idea, a few lines are enough, before you build:

- a setting, flag, command, file format, protocol method or field, or a public type in a published crate
- a new look, or a feature that touches many areas

Look through open and recently merged pull requests as well. If one covers the same ground, build on it or say how yours differs.

**Size**

- One change per pull request. A second fix, a cleanup or reformatted lines go in their own.
- It fixes the cause, where it is. Rho finds out by itself what it can, instead of asking for it in a setting.
- It is the smallest version that works. For each cache, limit, thread, flag and new type, name the case that needs it today. If you can't, leave it out. [#2830](https://github.com/matthewyjiang/rho/pull/2830) replaced two new modules with one call.
- A user-facing feature or setting needs its [Rho UI](https://github.com/matthewyjiang/rho-ui) pull request too, and isn't done until both are merged. Rho UI can pin `rho-protocol` to a commit on Rho's `main`, so it needn't wait for a release.

**When things go wrong**

Before you handle a rare failure, say what happens if we don't. If that is minor or fixes itself, leave it out. For everything else:

- A program, disk or network that hangs has a time limit, and holds up only the request that needs it. Stopping a program stops its children too.
- A failed or cancelled change leaves what was there before. Save new settings after they worked, not before.
- Two clients, a restart in the middle, and an older client with a newer daemon (and the other way round) still work, or are refused with a reason.
- Whatever is kept in memory is dropped when anything it depends on changes, and clients that follow it are told.
- The user sees the reason and what to do next. A limit that was reached says so.
- Secrets, and output of other programs or servers that may hold them, stay out of errors, logs and saved files. They don't reach commands the agent runs, or another host through a redirect.

**Proof**

- A new test fails without your change, and for the reason its comment gives.
- A pull request for speed or memory has numbers from before and after, how they were measured, and on how much data.
- Say what you ran and what you didn't.
- Before you mark it ready, merge `main` if it changed what you touch, and check that it still builds. CI doesn't run again when `main` moves.

**What we don't take**

- a setting for one particular setup, or a second way to do something Rho already does
- a format or an extension point that nothing uses yet
- tests that read our own source code, and test tooling that is harder to understand than what it checks
- a workaround here for a fault in a library or another repository: fix it there, or open an issue there

## Code

- Prefer small modules and keep them private until something outside needs them.
- Match known enums exhaustively.

## License

Rho is MIT licensed. Contributions are under the same license.
