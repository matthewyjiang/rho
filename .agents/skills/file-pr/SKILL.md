---
name: file-pr
description: >
  Open, file, create, update, or submit a GitHub PR from the current branch.
  Triggers on "pr this", "open a pr", "file a pr", "make a pr", "ship this",
  or asking for a PR title/body. Prefer over ad-hoc gh pr create.
---

# File a pull request

## Choose the requested action

- A request for a PR title/body means produce text only. Do not commit, rebase,
  push, or create/edit a PR on GitHub.
- An explicit request to edit a PR's title/body authorizes that metadata update,
  not a branch rewrite or push. Inspect the PR, write the requested text, update
  with `gh pr edit --body-file <tmp.md>` and/or `--title`, and return the URL.
- An explicit request to open, file, submit, or ship a PR uses the publishing
  workflow below. For updates, publish code only when requested.

Loading this skill does not authorize publishing. Ask if the requested action
is ambiguous. New PRs default to ready for review, not drafts, so review bots
run; honor an explicit request for a draft.

Leave general ship prose, Conventional Commits, and template section rules to
AGENTS.md and the repo. This skill only covers the file flow and the title/body
shape that usually goes wrong.

## Publishing workflow

1. **Orient** - status, commits ahead of base, diff against base. Note the base
   branch from the existing PR or stack, else the repository default; a remote
   tracking branch is not necessarily the PR base. If this branch is on a
   `gh stack`, use the **gh-stack** skill instead of bare `gh pr create`.
2. **Prep** - fetch and inspect divergence from the base and remote branch.
   Rebase when needed and safe on a task-owned branch with a clean working tree.
   Ask before rewriting a shared branch or when ownership is unclear. Do not
   overwrite remote work or surprise-commit unrelated changes. Use stack-aware
   operations for stacked branches, not a bare rebase onto the repository default.
3. **Take pictures** if the diff changes what the terminal UI shows: before and
   after, from the PTY harness (see Pictures below).
4. **Validate and push** - follow `rho-rust-change-validation` for check selection
   and reuse of current results. Push only the requested work. After an authorized
   rebase, use `--force-with-lease` if the remote branch already exists; never
   force-push over unexpected remote changes. For stacks, default to
   `gh stack submit --auto --open` so new PRs are ready for review; omit `--open`
   only when the user requests drafts. Confirm the affected layers before submission.
5. **Write** title and body (below), then create or update:
   - `gh pr create --title "..." --body-file <tmp.md> --base <base>`
   - or `gh pr edit --title "..." --body-file <tmp.md>` when a PR already exists
   - always `--body-file` (temp or heredoc file); never a multiline shell-quoted
     `--body` string (literal `\n` on GitHub)
   - use `--draft` only when explicitly requested
6. **Publish the pictures**, if there are any, as an artifact of the PR.
7. **Return** the PR URL.

## Pictures

A PR that changes what the terminal UI shows needs a picture from before and one
from after, of the same PTY scenario at the same size. If no scenario shows the
change, extend one or add one, following `rho-test-selection`. A scenario that is
there only for its picture needs no `assert_pass` test, so CI doesn't run it. If
the harness can't show the change, say so in the PR body, and why.

Commit first. Then run your branch's scenario against two debug builds, the
base's and the branch's. `<base>` is the PR's base, such as `origin/main`:

```bash
SHOTS=$(mktemp -d /tmp/rho-shots.XXXXXX)

git checkout --detach "$(git merge-base <base> HEAD)"
cargo build -p rho-coding-agent
cp target/debug/rho "$SHOTS/rho-base"
git checkout -
cargo build -p rho-coding-agent

cargo run -p rho-tui-pty --bin rho-pty-scenario -- \
  --bin "$SHOTS/rho-base" --shots "$SHOTS/before" <scenario>
cargo run -p rho-tui-pty --bin rho-pty-scenario -- \
  --bin target/debug/rho --shots "$SHOTS/after" <scenario>
```

The same file name in `before` and `after` is the same phase of the scenario;
`rho-tui-pty-testing` says when a picture is taken or left out. A scenario that
waits for the new look fails on the base's build, and its last picture shows where
it stopped. That is a fine before.

Look at the pictures yourself before you publish them: the change shows, and
nothing else differs that you can't explain. The temporary workspace path, IDs and
timers differ in every run.

They go in the PR's Artifacts tab, not in its body or on its branch. GitHub's
[pull request artifacts](https://docs.github.com/en/pull-requests/reference/pull-request-artifacts)
need GitHub's own `gh` extension. Install it if `gh extension list` doesn't show
it:

```bash
gh extension install github/gh-pr-artifact
```

Write a short Markdown report, `$SHOTS/report.md`, that shows each before beside
its after, with the pictures as relative paths. Include only the phases that show
the change, and attach every file the report shows:

```bash
cd "$SHOTS" && gh pr-artifact publish <PR URL> --name screenshots \
  --commit '' --body-file report.md \
  --attach before/03-open_context.svg --attach after/03-open_context.svg
```

- After a push that changes the look, publish again with the same name. It
  replaces the old report. `--commit ''` keeps the report listed after other
  pushes; without it, the report belongs to one commit.
- Say in the PR body that the pictures are in the Artifacts tab.
- Artifacts are in public preview, turned on for each account. If publishing
  fails for that reason, they go in the PR body instead. `gh` can't upload them
  there, so give the user their paths and ask them to drag them in.

## Title

Titles often become squash subjects. Match how recent merged PRs in this repo
read. Short, scannable, **why it matters** - not only the mechanism.

```text
BAD:  perf(server): negotiate permessage-deflate on the websocket
GOOD: perf(server): cut websocket frame size by 70%+ with gzipping

BAD:  fix: update thread code
GOOD: fix(web): new threads no longer spike CPU
```

## Body

Problem first (from the user's goal or the bug), then a brief solution. Do not
lead with an implementation inventory; reviewers have the diff.

```text
BAD:
Removed implicit workspace carry-over from every "new thread" entry point
(cmd+n / cmd+shift+o, sidebar v1/v2 buttons, command palette). New threads
inherit only the project from context; branch, worktree, and env mode always
come from the configured defaults. Deleted buildContextualThreadOptions,
startNewThreadInProjectFromContext, and the v1 sidebar's seed-context machinery.

GOOD:
My "new worktree" default was ignored when starting new threads on existing
worktrees. Super unintuitive. Now your preferences always apply.
```

Fill the repo PR template when present. End with one factual line naming the
**model** and **harness** that made the change. If multiple models were used, name them all and what parts they contributed to.
