---
title: Forge adapters
---

A forge adapter connects a source control forge, such as Gitea, GitLab or Bitbucket, to rho. It is a program you write in any language. It wraps the forge's API or CLI and prints a fixed JSON format, and rho shows the forge's pull requests from that. "Pull request" here also means a GitLab merge request.

The whole format is in one JSON Schema, [`forge-adapter.json`](https://github.com/matthewyjiang/rho/blob/main/crates/rho-protocol/schema/forge-adapter.json).

## How rho runs an adapter

rho starts one process for each call. It runs your command with the verb as the last argument, writes one JSON object to its stdin, and reads one JSON value from its stdout:

```bash
echo '{"host": "git.example.com"}' | rho-forge-gitea --url https://git.example.com describe
```

An adapter that answers exits 0. One that can't answer exits nonzero and prints an [error](#errors). A call has 60 seconds, and an answer may be up to 8 MiB. rho then stops the adapter and everything it started. It reads with up to 8 calls of one adapter at once, and what a person does, such as a merge, doesn't wait for those. Reads that wait for your forge, such as those of agents that start to watch a pull request, go out together, and one that several ask for is one call.

You add an adapter under its host in `~/.rho/config.toml`, on the machine whose sessions use it:

```toml
[forges."git.example.com"]
command = ["rho-forge-gitea", "--url", "https://git.example.com"]
env_from_env = { GITEA_TOKEN = "GITEA_TOKEN" }
```

- **Program.** Give an absolute path, a path that starts with `~/`, or a name to find on the login `PATH`. rho skips relative `PATH` entries. It runs the program without a shell, from your home folder, so a repository can't supply it.
- **Environment.** The environment starts empty. rho sets the same base variables as for [hooks](/hooks/protocol) and [MCP servers](/integrations/mcp#stdio-servers), such as `PATH`, `HOME` and the locale, from your login environment. Then it sets the variables `env_from_env` names. Its keys are the names your adapter sees, and its values are the names in your login environment.
- **Credentials.** rho passes nothing from its credential store. Your adapter reads its token from a variable you list, or uses the sign-in of the CLI it wraps.
- **Logs.** rho logs the host, the verb, the pull request, how long the call took and the kind of error. It never logs stdin, stdout, stderr or the command's arguments.
- **github.com.** rho reads github.com itself and refuses an adapter for it.

An edit of the entry applies to the next call. rho reads your login environment once, so after you change the value of a variable, restart the daemon with `rho daemon stop`. A variable or program that was missing is looked for again.

An adapter runs in the background, with no client connected, so an adapter must never ask a question.

## Git host scripts

You can also connect a forge with a `.star` script instead of an adapter program. It handles the same verbs and JSON shapes as Starlark functions: `branch(ask)` and `summary(ask)` are required, while `detail`, `diff`, `status`, `resolve` and `act` are optional. Each function takes the request dictionary `ask` and returns the response as a dictionary. There is no `describe` function: put its fields under the host in `git_hosts`, leaving out `protocol` and `verbs`, which Rho fills in. The script runs the forge's own CLI, which holds your sign-in. Rho never passes the script a token.

```python
extension(
    name = "Bitbucket",
    version = "0.1.0",
    api = "experimental-1",
    description = "Show pull requests from bitbucket.org",
    runs = ["curl"],
    git_hosts = {
        "bitbucket.org": {"name": "Bitbucket", "page": "/{owner}/{repo}/pull-requests/{number}"},
    },
)

def get(repo, path):
    url = "https://api.bitbucket.org/2.0/repositories/%s/%s/pullrequests%s" % (quote(repo["owner"]), quote(repo["name"]), path)
    answer = run(["curl", "--silent", "--netrc-optional", "--write-out", "%{stderr}%{http_code}", url])
    if answer.err == "401":
        signed_out("Add api.bitbucket.org to ~/.netrc where Rho runs.")
    if answer.err == "404":
        not_found("Bitbucket has no such pull request.")
    if answer.err != "200":
        failed("Bitbucket answered HTTP %s." % answer.err)
    return json.decode(answer.out)

def describe_pull(repo, pull):
    states = {"OPEN": "open", "MERGED": "merged", "DECLINED": "closed", "SUPERSEDED": "closed"}
    return {"repo": repo, "number": pull["id"], "title": pull["title"], "url": pull["links"]["html"]["href"],
            "state": states[pull["state"]], "updated_at": pull["updated_on"], "opened_at": pull["created_on"]}

def summary(ask):
    return describe_pull(ask["repo"], get(ask["repo"], "/%d" % ask["number"]))

def branch(ask):
    found = get(ask["repo"], "?state=OPEN&pagelen=50")["values"]
    for pull in found:
        if pull["source"]["branch"]["name"] == ask["branch"] and pull["source"]["repository"] == pull["destination"]["repository"]:
            return describe_pull(ask["repo"], pull)
    return None
```

- `git_hosts`: Hosts this script handles, each with the fields of `describe`. `page` is the path of a pull request's page, so `#12` links to the right place.
- `runs`: Programs the script may start. Rho requires the first one. They run from your home folder with only base environment variables, proxy settings, and CLI config variables.
- `env`: Environment variable names to pass from your login environment to declared programs, such as `["GITLAB_TOKEN"]`. Every listed variable must be set. Rho shows the names before you enable the script. The script never receives the values directly, and Rho masks any value of 8 characters or more in program output as `[secret NAME]`.
- `run([...], stdin = text)`: Starts a declared program, passes `text` on standard input, and returns `code`, `out`, and `err`. Omit `stdin` for empty input. Prefer `stdin` for user-written text such as comments, since command-line arguments can be visible to other processes on the machine.
- `json.decode`, `json.encode`, and `quote(text)`: Parse or format JSON, and escape one URL path part.
- `signed_out(message)`, `not_found(message)`, and `failed(message)`: End the call and show `message` to the user.
- Limits: 60 seconds per call and 8 MiB of output per program, the same as adapters.
- `extension()` values must be written as literals, because Rho reads them without running the file.

Check a script before turning it on:

```sh
rho forge check https://bitbucket.org/team/app/pull-requests/12 -- ./bitbucket.star
```

This needs no approval, runs the script's programs for real, and never calls `act`.

The built-in scripts for Codeberg, Gitea and GitCafe are good starting points ([on GitHub](https://github.com/matthewyjiang/rho/tree/main/crates/rho/internal/rho-pull-requests/scripts)). For your own Gitea or Forgejo server, copy `gitea.star` and change the host.

## Verbs

| Verb | Reads | Prints | Required |
| --- | --- | --- | --- |
| `describe` | `host` | What the adapter can do | Yes |
| `branch` | `host`, `repo`, `branch`, `head_oid` | A summary, or `null` | Yes |
| `summary` | `host`, `repo`, `number` | A summary | Yes |
| `detail` | `host`, `repo`, `number` | A summary with more fields | If `verbs` lists it |
| `diff` | `host`, `repo`, `number` | What the pull request changes | If `verbs` lists it |
| `status` | `host` | The accounts it is signed in with | If `verbs` lists it |
| `resolve` | `host`, `reference` | The pull request a link or id names, or `null` | If `verbs` lists it |
| `act` | `host`, `repo`, `number`, `action` | `{}` | If `actions` lists anything |

`repo` is `{"owner": "group/subgroup", "name": "app"}`. The owner is everything before the repository's name, so it may contain `/`.

Rules for every answer:

- **A field may be left out** unless this page calls it required. `null` means the same as leaving it out.
- **A field rho doesn't know is ignored.** Ignore the fields you don't know in a request too, since a later rho may add some.
- **A value that isn't in a field's list is an error.** Translate your forge's words into rho's. If a `state` is `opened`, rho reports that `state` is wrong. The exceptions are `verbs`, `actions`, `merge_methods` and an error's `kind`, where a later rho may know more values. rho ignores a verb, action or method it doesn't know.
- **Times** are RFC 3339 strings, such as `2026-12-21T21:22:00Z`.
- **Links** are whole `http` or `https` URLs.
- **Ids** are strings, also when the forge gives numbers.
- **Commit ids** are whole: 40 hex digits, or 64 in a SHA-256 repository. Bitbucket Cloud's pull requests give 12, so look up the whole id there.

### `describe`

```json
{
  "protocol": 1,
  "name": "Gitea",
  "verbs": ["detail", "status"],
  "actions": ["comment", "ready", "draft", "merge"]
}
```

`protocol` and `name` are required. `protocol` is `1`, the version of this format. An adapter may also offer [custom actions](#custom-actions) in `custom_actions`, and the menus they show in in `groups`. `"lookup": "commit"` says that `branch` can find a pull request by its commit too ([by commit](#by-commit)).

### `branch`

`branch` finds the pull request that merges from a branch. It reads:

```json
{
  "host": "git.example.com",
  "repo": { "owner": "team", "name": "app" },
  "branch": "fix/login"
}
```

Print its [summary](#summary), or `null` when it has none. Prefer an open pull request, then the newest. Leave out one that merges from a branch of the same name in another repository, such as a fork of this one.

The summary's `repo` is the one the pull request is in. That may be another repository on the same host than the one in the request. When the branch is in a fork, for example, its pull request is usually in the repository the fork was made from.

#### By commit

On some forges a review comes from commits rather than from a branch: a change is pushed for review from a detached head, or from commits on the default branch, or from a local branch the forge never sees. An adapter for such a forge gives `"lookup": "commit"` in `describe`. rho runs `describe` before its first `branch` request, so even the first one after the daemon starts has the commit. It then sends `head_oid`, the commit the checkout's head is at, whole, in every `branch` request, and also asks `branch`:

- for a detached head, with `branch` left out, unless `origin`'s default branch has the commit;
- for the default branch, when it has a commit that `origin`'s doesn't. At `origin`'s commit, rho asks nothing.

```json
{
  "host": "git.example.com",
  "repo": { "owner": "team", "name": "app" },
  "head_oid": "8f2c1d7b0e6a4c539d1f7e2a6b8c0d4e5f6a7b8c"
}
```

Print the summary of the pull request whose head is that commit, or that the commit is part of, or else the one of `branch`, as above. rho asks anew when the head moves. Until it finds a pull request, clients show the detached head or the default branch, as without `lookup`.

After another local commit, the forge may not know the new head yet. While that lookup finds nothing, rho keeps showing the pull request it found for the nearest of the up to 64 commits below the head that `origin`'s default branch doesn't have. Once the head no longer builds on that commit, as after a rebase, it shows what the head's own lookup finds.

An adapter without `lookup`, or with `"lookup": "branch"`, gets `branch` requests as before: always with `branch`, never with `head_oid`. rho never looks a commit up on github.com.

### `summary`

`summary` reads one pull request by its number:

```json
{
  "host": "git.example.com",
  "repo": { "owner": "team", "name": "app" },
  "number": 12
}
```

It prints:

```json
{
  "repo": { "owner": "team", "name": "app" },
  "number": 12,
  "title": "Fix login",
  "url": "https://git.example.com/team/app/pulls/12",
  "state": "open",
  "rollup": "passing",
  "head_oid": "8f2c1d7b0e6a4c539d1f7e2a6b8c0d4e5f6a7b8c",
  "updated_at": "2026-12-21T21:22:00Z",
  "opened_at": "2026-12-20T09:00:00Z",
  "mergeable": "clean",
  "review": "approved"
}
```

| Field | Value |
| --- | --- |
| `repo`, `number` | Required. For `summary` and `detail`, copy them from the request. For `branch`, see [above](#branch). |
| `title` | Required. |
| `url` | Required. Its page on the forge. |
| `state` | Required. `open`, `draft`, `merged` or `closed`. |
| `rollup` | Its checks together: `none`, `pending`, `passing` or `failing`. `none` says it has no checks, so leave `rollup` out if you don't read them. |
| `head_oid` | Its head commit. Required to [merge](#merging). |
| `updated_at` | When it last changed, which a new comment does too. rho reads the detail again when this, `head_oid` or `rollup` changes, or when `mergeable` says something else than the detail did, other than `undetermined`. |
| `opened_at` | When it was opened. |
| `merged_at` | When it merged. |
| `mergeable` | Whether it merges into its base: `clean`, `conflicting` or `undetermined`. `undetermined` says that the forge is still working it out, so leave `mergeable` out if you don't read it. A list of pull requests shows this and `review` from the summary, so give both here if one call reads them. |
| `review` | `none`, `required`, `changes_requested` or `approved`. `none` says that none is required or given, so leave `review` out if you don't read it. |
| `repos` | Each repository it changes, with its head there, when it changes more than one. See [below](#pull-requests-across-repositories). |

### `detail`

`detail` reads what `summary` reads. It prints the summary's fields, with the same values, and any of these:

| Field | Value |
| --- | --- |
| `author` | The login that opened it. |
| `head`, `base` | The branch it merges from, and the one it merges into. |
| `body` | Its description, in Markdown. |
| `additions`, `deletions`, `changed_files` | Counts. Leave out one the forge doesn't give. |
| `mergeable`, `review` | As in [`summary`](#summary), with the same values. |
| `merge_methods` | Any of `merge`, `squash` and `rebase`, the repository's default first. |
| `checks` | The checks on its head commit. If there are too many, give the ones that need a look first: failed, running, pending, cancelled. |
| `checks_total` | How many checks it has, when `checks` leaves some out. |
| `posts`, `older_posts` | Its newest comments and reviews, oldest first, and how many older ones you left out. |
| `threads`, `older_threads` | Its newest threads on the code, oldest first, and how many older ones you left out. |
| `viewer` | The login the adapter is signed in as. rho doesn't report that account's own posts as news. |
| `merged_by`, `merge_commit` | Who merged it, and the commit it merged as. |
| `custom_actions`, `scheduled` | Which [custom actions](#custom-actions) the account can't do now, and what the forge will do on its own. |

```json
{
  "repo": { "owner": "team", "name": "app" },
  "number": 12,
  "title": "Fix login",
  "url": "https://git.example.com/team/app/pulls/12",
  "state": "open",
  "rollup": "failing",
  "head_oid": "8f2c1d7b0e6a4c539d1f7e2a6b8c0d4e5f6a7b8c",
  "author": "ana",
  "head": "fix/login",
  "base": "main",
  "body": "Keeps the session after a redirect.",
  "review": "changes_requested",
  "mergeable": "clean",
  "merge_methods": ["squash", "merge"],
  "checks": [
    {
      "name": "test",
      "status": "failed",
      "workflow": "ci",
      "url": "https://git.example.com/team/app/actions/runs/7",
      "required": true
    }
  ],
  "posts": [
    {
      "id": "review-31",
      "author": "ben",
      "at": "2026-12-21T20:00:00Z",
      "body": "One question on the redirect.",
      "verdict": "changes_requested",
      "url": "https://git.example.com/team/app/pulls/12#issuecomment-31"
    }
  ],
  "threads": [
    {
      "id": "58",
      "path": "src/login.rs",
      "line": 40,
      "side": "new",
      "state": "open",
      "comments": [
        { "id": "58", "author": "ben", "at": "2026-12-21T20:00:00Z", "body": "Why 302?" }
      ]
    }
  ],
  "viewer": "ana"
}
```

- **Check.** `name` and `status` are required. `status` is `failed`, `running`, `pending`, `cancelled`, `passed`, `neutral` or `skipped`.
- **Post.** `id` and `at` are required. An `id` stays the same on every read and differs from every other post's on the pull request. Some forges number comments and reviews apart, so add a prefix there. A review has a `verdict`: `approved`, `changes_requested`, `commented` or `dismissed`.
- **Thread.** `id`, `path`, `state` and `comments` are required. `state` is `open`, `outdated` or `resolved`. Leave `line` out for a thread on a whole file. `side` says which version of the file `line` counts in: `old`, the one before the pull request, for a line it removes, or `new`. Without it, clients open the file and not the line, so leave it out only when the forge doesn't say. If there are too many comments, give the ones that start the thread and the newest, and count the rest in `more_comments`.

### `diff`

`diff` reads what `summary` reads, and prints what the pull request changes, so clients can show it without a browser. Without this verb, they can't.

```json
{
  "head_oid": "8f2c1d7b0e6a4c539d1f7e2a6b8c0d4e5f6a7b8c",
  "files": 3,
  "patch": "diff --git a/src/login.rs b/src/login.rs\nindex 83db48f..bf269f4 100644\n--- a/src/login.rs\n+++ b/src/login.rs\n@@ -40 +40 @@\n-    redirect(302)\n+    redirect(303)\ndiff --git a/logo.png b/logo.png\nindex 1b2c3d4..5e6f7a8 100644\nBinary files a/logo.png and b/logo.png differ\n",
  "left_out": [
    { "path": "Cargo.lock", "additions": 9120, "deletions": 8744, "why": "no_text" }
  ]
}
```

| Field | Value |
| --- | --- |
| `head_oid` | Required. The head commit the changes were read at. |
| `files` | Required. How many files the pull request changes, as the forge counts them. |
| `patch` | Required. The changes since the pull request left its base, as `git diff` prints them. Empty when there are none to show. |
| `left_out` | The files that aren't in `patch`, each with `path`, `additions`, `deletions` and `why`, all required. |

- **Leave nothing out silently.** Each file is in `patch`, or in `left_out`. One the forge doesn't even name is only counted in `files`, so a client can say that some are missing. rho refuses an answer with more files than `files`.
- **`patch`.** Each file starts with its `diff --git a/<path> b/<path>` line. rho looks for that line, so a forge that gives only the hunks needs it written, with `rename from` and `rename to` lines for a renamed file. A pure rename or an empty file is in the patch with its header alone. A binary file needs the `Binary files ... differ` line too, or it reads as empty: one your forge doesn't tell apart belongs in `left_out`, as `no_text`.
- **`why`.** `no_text` when the forge gives no text for a file, as for one that is too large, or when its text isn't UTF-8, which JSON can't hold. `limit` when it doesn't fit in the 8 MiB of an answer. Leave out whole files, and count what JSON's escapes add. rho cuts the patch further when a client asks for less.
- **`head_oid`.** When the forge's diff doesn't say which commit it is of, read the head before and after, and read again if it moved.
- **Several repositories.** For a pull request with [`repos`](#pull-requests-across-repositories), print the changes in `repo`, and its head there.

What some forges give:

| Forge | The patch | The files and their counts |
| --- | --- | --- |
| GitLab | `merge_requests/<number>/raw_diffs`. GitLab's diff limits apply to it, so compare its files with the count. | `diffStatsSummary` and `diffStats` in GraphQL. `diffs` marks a file without text as `too_large` or `collapsed`. |
| Gitea, Forgejo | `pulls/<number>.diff`, which is git's own. | `pulls/<number>/files`, by page. |
| Bitbucket Cloud | `pullrequests/<number>/diff`, after a redirect. | `pullrequests/<number>/diffstat`, by page. |

### `status`

```json
{
  "version": "0.1.0",
  "accounts": [{ "login": "ana" }]
}
```

`accounts` is required, and empty when the adapter is signed out. An account may have `active`, which is `false` for one the adapter isn't using, and `error`, which says why it doesn't work.

### `act`

`act` changes the pull request. rho asks only for the actions `describe` lists in `actions` or `custom_actions`:

```json
{
  "host": "git.example.com",
  "repo": { "owner": "team", "name": "app" },
  "number": 12,
  "action": { "kind": "comment", "body": "Fixed in the last commit." }
}
```

| `kind` | What to do |
| --- | --- |
| `comment` | Post `body`, in Markdown, on the pull request. |
| `ready` | Mark it ready for review. |
| `draft` | Turn it back into a draft. |
| `merge` | Merge it with `method`, only at `head_oid`. |
| `custom` | Do the [custom action](#custom-actions) `id`, only at `head_oid` when it is `pinned`. |

Print `{}` once the forge has taken the action. That includes a merge the forge put in a queue. The pull request stays `open` until it merges. An answer with an `error` counts as a failure even if the adapter exits 0.

## Merging

rho merges only the commit the person saw:

1. An adapter that lists `merge` gives `head_oid` for every pull request that is `open` or `draft`, and one with a `pinned` custom action for every one in a state it offers that action for. rho reports an error when it is missing. An adapter that lists `merge` also answers `detail`, whose `merge_methods` are the methods rho offers.
2. Just before a merge, rho reads the summary again and refuses if `head_oid` has changed.
3. rho runs `act`:

```json
{
  "host": "git.example.com",
  "repo": { "owner": "team", "name": "app" },
  "number": 12,
  "action": {
    "kind": "merge",
    "method": "squash",
    "head_oid": "8f2c1d7b0e6a4c539d1f7e2a6b8c0d4e5f6a7b8c"
  }
}
```

Pass `head_oid` to the forge, so that it refuses a commit pushed after rho looked. Gitea takes it as `head_commit_id`, and GitLab as `sha`. Bitbucket Cloud's merge call takes no commit. There, read the head again right before you merge and fail if it differs. A push between those two calls can still get in.

## Pull requests across repositories

Some forges have one review for a change to several repositories. An adapter for one lists the repositories in each summary of such a review:

```json
{
  "repo": { "owner": "team", "name": "app" },
  "number": 12,
  "title": "Move login to the shared client",
  "url": "https://git.example.com/reviews/12",
  "state": "open",
  "head_oid": "8f2c1d7b0e6a4c539d1f7e2a6b8c0d4e5f6a7b8c",
  "repos": [
    { "repo": { "owner": "team", "name": "app" }, "head_oid": "8f2c1d7b0e6a4c539d1f7e2a6b8c0d4e5f6a7b8c" },
    { "repo": { "owner": "team", "name": "client" }, "head_oid": "0123456789abcdef0123456789abcdef01234567" }
  ]
}
```

- **`repos`.** Each repository the pull request changes, each once, with `head_oid`, its head there. It may hold `repo`. Each `head_oid` is required when `head_oid` is: when the adapter can [merge](#merging) or offers a `pinned` action.
- **Its head.** `head_oid` stays the head in `repo`, and clients show it as the pull request's head. They also get `repos`, so they show every repository it changes. rho reads the detail again when any repository's head moves, and refuses a merge or a pinned action that the person saw before that push.
- **`act`.** A merge, or a pinned custom action, sends the summary's own `head_oid`, which the person saw, and `repos`, each with the head the person saw there. Pass each to the forge as you would `head_oid`.

```json
{
  "host": "git.example.com",
  "repo": { "owner": "team", "name": "app" },
  "number": 12,
  "action": {
    "kind": "merge",
    "method": "squash",
    "head_oid": "8f2c1d7b0e6a4c539d1f7e2a6b8c0d4e5f6a7b8c",
    "repos": [
      { "repo": { "owner": "team", "name": "app" }, "head_oid": "8f2c1d7b0e6a4c539d1f7e2a6b8c0d4e5f6a7b8c" },
      { "repo": { "owner": "team", "name": "client" }, "head_oid": "0123456789abcdef0123456789abcdef01234567" }
    ]
  }
}
```

- **An older rho.** A rho from before `repos` reads a summary without it, and asks `act` with `head_oid` alone. It has checked that one head, and no other. So when the pull request changes more than one repository and a merge or a pinned action comes without `repos`, refuse it: fail with a message that says to update rho. Don't merge at `head_oid` alone.

Without `repos`, rho reads and acts as before.

## Links and references

rho reads a pull request's URL in its own forms on the forge's host ([below](#what-rho-does-with-it)). A forge whose pull requests show on another host, at another path, or by an id such as `PR-123`, says so in `describe`, and answers `resolve`:

```json
{
  "protocol": 1,
  "name": "Review",
  "verbs": ["detail", "resolve"],
  "link_hosts": ["review.example.com", "*.review.example.com"],
  "reference_pattern": "PR-[0-9]+"
}
```

- `link_hosts` are the hosts of its links, in lowercase, with no scheme, port or path. `*.review.example.com` is each subdomain of `review.example.com`, not that host itself. Links on hosts handled by another forge (github.com, gitlab.com, an enabled extension's host, or a host configured in `[forges]`) always belong to that forge and are never sent to another adapter.
- `reference_pattern` is a regular expression, of up to 512 characters, in the syntax of Rust's `regex` crate. rho matches it against the whole reference, trimmed, as if it began with `^` and ended with `$`, and refuses a `describe` whose pattern doesn't compile by itself or is too large.

rho asks `resolve` about each link on one of `link_hosts`, and each text the pattern matches, wherever a pull request is named: by a person, a client, or a session's agent. It reads:

```json
{ "host": "git.example.com", "reference": "https://review.example.com/reviews/PR-123/revisions/1#/details" }
```

`host` is the host of the entry, and `reference` the text as given, trimmed, with a URL's query and fragment. Read it as data: anyone may have written it, and rho sends one of up to 2048 characters. Print the pull request it names, or `null` when it names none of yours:

```json
{ "repo": { "owner": "team", "name": "app" }, "number": 123 }
```

The pull request is then on the entry's host, and the other verbs read it by that `repo` and `number`. A reference an adapter claims is never read as GitHub's or another forge's: when `resolve` answers `null` or fails, rho says so. While `describe` fails, what it last answered still holds. If it hasn't answered since the daemon started or its entry changed, rho can't tell what the adapter claims, so it refuses `#12`, `owner/name#12` and URLs on the entry's host. rho asks a failing adapter again after 30 seconds. When two adapters claim one reference, rho refuses it and names both. Claims come only from the adapters in your own `config.toml`, never from a repository.

## Custom actions

A forge may do more than rho's own actions: merge once the pipeline succeeds, merge without the approvals it requires, or publish once its checks pass. rho knows none of these. The adapter names each in `describe`, rho shows it to clients as the adapter gave it, and sends its `id` back to `act`.

```json
{
  "protocol": 1,
  "name": "GitLab",
  "verbs": ["detail"],
  "actions": ["comment", "merge"],
  "groups": [{ "id": "merge", "label": "Merge" }],
  "custom_actions": [
    {
      "id": "merge_when_green",
      "label": "Merge when the pipeline succeeds",
      "pinned": true,
      "group": "merge"
    },
    {
      "id": "merge_admin",
      "label": "Merge without approvals",
      "description": "Skips the approvals the branch requires.",
      "pinned": true,
      "destructive": true,
      "group": "merge"
    },
    {
      "id": "cancel_merge_when_green",
      "label": "Cancel the automatic merge"
    },
    {
      "id": "publish_when_green",
      "label": "Publish when checks pass",
      "states": ["draft"]
    }
  ]
}
```

| Field | Value |
| --- | --- |
| `id` | Required. 1 to 64 lowercase letters, digits, `_`, `-` and `.`, starting with a letter. rho keeps the first of two with one `id`. |
| `label` | Required. What its button says: 1 to 80 characters. |
| `description` | What it does, for people: up to 500 characters. |
| `pinned` | `true` when it must act only at the commit the person saw, as `merge` does. rho then reads the summary again, refuses if `head_oid` has changed or the state no longer offers the action, and sends `head_oid`. Default `false`. |
| `destructive` | `true` when it can't be undone or skips a safeguard, so a client asks first. Default `false`. |
| `states` | The `state`s of the pull requests it is offered for. Default `open` and `draft`. |
| `group` | The `id` of the group it shows in. Default none: it shows on its own. |
| `order` | Where it goes in its place, lowest first, then as `custom_actions` lists them. Default 0. |

`label`, `description`, a `reason` and a scheduled step's `label` are plain text: clients show them as they are, never as Markdown, HTML or links. None may hold a control character, a newline included, and rho reports one that does, or that is too long, as it does any wrong field. A `reason` or a step's `label` may quote the forge, whose text anyone with access to the pull request may have written, so cut it to fit and replace its newlines before you print it.

### Who can do them

Only a person can. rho offers custom actions to a person's client, which does one when they press it, through `rho/forge/act`. They are not tools of a session's model, and an agent's connection or a linked machine is refused that call. A pull request's comments and titles are text anyone may write, and a model that reads them must not be talked into an action the forge defines, such as a merge that skips its approvals.

The actions come from the adapter in your own `config.toml`, never from a repository. rho asks `act` only for an `id` that `describe` offers, checks the head of a `pinned` one as it does for a merge, and clients ask before a `destructive` one.

### Groups

A group is a menu, such as a split button. Each in `groups` has an `id`, spelled as an action's, a `label` and an `order` among the groups and the actions on their own. An action naming a group that `groups` doesn't list shows on its own. rho leaves out a group whose actions are all unavailable, with those actions. It keeps those in `merge`, with each `reason`, while the adapter can merge the pull request, because the merge control shows anyway: when the adapter lists `merge` and `detail`, and the pull request is `open` or `draft`.

The group `merge` is the merge control: its actions show in one menu with the methods of `merge_methods`. It needs no entry in `groups`, and an entry names its button. rho's own methods are at `order` 0, so they come first unless an action's `order` is below 0. In the example, the Merge menu holds the repository's merge methods, then "Merge when the pipeline succeeds" and "Merge without approvals".

### In `detail`

`detail` says which actions the account can't do now, and what the forge will do on its own:

```json
{
  "custom_actions": [
    { "id": "merge_admin", "available": false, "reason": "Only maintainers can merge without approvals." },
    { "id": "merge_when_green", "available": false, "reason": "The merge is set already." }
  ],
  "scheduled": [
    {
      "label": "Merges when the pipeline succeeds",
      "since": "2026-12-21T21:30:00Z",
      "by": "ana",
      "cancel": "cancel_merge_when_green"
    }
  ]
}
```

An action `detail` leaves out is available. An entry has `id` and `available`, both required, and `reason`, why it isn't, up to 500 characters. A `scheduled` step has `label`, required and up to 80 characters, `since`, when it was set, `by`, the login that set it, and `cancel`, the action that cancels it. rho ignores an `id` or `cancel` that `describe` doesn't offer for the pull request's state. Without `detail`, every action is available and nothing is scheduled.

### In `act`

```json
{
  "host": "git.example.com",
  "repo": { "owner": "team", "name": "app" },
  "number": 12,
  "action": {
    "kind": "custom",
    "id": "merge_when_green",
    "head_oid": "8f2c1d7b0e6a4c539d1f7e2a6b8c0d4e5f6a7b8c"
  }
}
```

`head_oid` is there only for a `pinned` action. Pass it to the forge as for a [merge](#merging). Print `{}` once the forge has taken it, as for any action. rho refuses an `id` that `describe` doesn't offer before it runs `act`.

## Errors

An adapter that can't answer exits nonzero and prints:

```json
{ "error": { "kind": "signed_out", "message": "Set GITEA_TOKEN to a Gitea access token." } }
```

| `kind` | When |
| --- | --- |
| `signed_out` | There is no sign-in for the host, or the forge refused it. |
| `not_found` | There is no such repository or pull request, or the account can't see it. |
| `failed` | Anything else. |

The person sees `message`, so say what to do about it, and never put a token in it. If stdout isn't JSON, rho reports `failed` with the last line of stderr that isn't empty. For a Python traceback, that is the error itself.

## The smallest useful adapter

This Python program answers the three required verbs for a Gitea or Forgejo server. It takes the server's address as `--url`:

```python
#!/usr/bin/env python3
import json, os, sys, urllib.error, urllib.parse, urllib.request

request = json.load(sys.stdin)
server = sys.argv[sys.argv.index("--url") + 1].rstrip("/")


def fail(kind, message):
    print(json.dumps({"error": {"kind": kind, "message": message}}))
    sys.exit(1)


def get(path):
    call = urllib.request.Request(f"{server}/api/v1/{path}")
    if token := os.environ.get("GITEA_TOKEN"):
        call.add_header("Authorization", f"token {token}")
    try:
        with urllib.request.urlopen(call, timeout=30) as answer:
            return json.load(answer)
    except urllib.error.HTTPError as error:
        kind = {401: "signed_out", 404: "not_found"}.get(error.code, "failed")
        fail(kind, f"Gitea answered {error.code} {error.reason}.")
    except OSError as error:
        fail("failed", f"Could not reach {server}: {error}")
    except ValueError:
        fail("failed", f"{server} did not answer with JSON.")


def summary(pull):
    if pull["merged"]:
        state = "merged"
    elif pull["state"] == "closed":
        state = "closed"
    else:
        state = "draft" if pull["draft"] else "open"
    return {
        "repo": request["repo"],
        "number": pull["number"],
        "title": pull["title"],
        "url": pull["html_url"],
        "state": state,
        "head_oid": pull["head"]["sha"],
        "updated_at": pull["updated_at"],
        "opened_at": pull["created_at"],
        "merged_at": pull["merged_at"],
    }


def pulls():
    repo = request["repo"]
    owner, name = (urllib.parse.quote(repo[key], safe="") for key in ("owner", "name"))
    return f"repos/{owner}/{name}/pulls"


match sys.argv[-1]:
    case "describe":
        answer = {"protocol": 1, "name": "Gitea"}
    case "summary":
        answer = summary(get(f"{pulls()}/{request['number']}"))
    case "branch":
        # Looks at the 50 pull requests that changed last, in this repository
        # only: a fork's pull request in its parent repository is not found.
        found = [
            pull
            for pull in get(f"{pulls()}?state=all&sort=recentupdate&limit=50")
            if pull["head"]["label"] == request["branch"]
            and pull["head"]["repo_id"] == pull["base"]["repo_id"]
        ]
        found.sort(key=lambda pull: (pull["state"] == "open", pull["number"]), reverse=True)
        answer = summary(found[0]) if found else None
    case verb:
        fail("failed", f"This adapter has no {verb}.")

print(json.dumps(answer))
```

With only these verbs rho shows the pull request's title, state and link, and can tell a session when it merges or closes. Add `detail` to show its description, checks and conversation, then `act`.

## What rho does with it

- **Links.** On a host with an adapter, rho takes a pull request's URL when it ends in `/pull/12`, `/pulls/12`, `/merge_requests/12` or `/pull-requests/12`, or has a tab after that. In a workspace whose `origin` is there, `#12` and `owner/name#12` work too.
- **rho's own URL.** For a pull request named by `#12`, `owner/name#12`, an id, or a link that `resolve` reads and that has a query or fragment, rho makes up a URL, `https://git.example.com/owner/name#12`, until it has read the one your adapter gives. In the owner and the name it percent-encodes all but ASCII letters, digits, `-`, `.`, `_`, `~` and the owner's `/`. That URL names the pull request in any session on the machine while one of them has it linked. Otherwise rho reads it as any other URL, and it is refused or, when `resolve` answers `null`, not found: it may as well be line 12 of a file.
- **Branches.** rho asks `branch` for the branch a session has checked out, unless git says it is the default branch of `origin`. With `"lookup": "commit"` it also asks for a detached head and the default branch ([by commit](#by-commit)).
- **Checks.** Without `rollup` and `checks`, rho says that the checks are unknown. With `rollup` alone it shows one check for them all, and with a `rollup` of `failing` and no failed check it adds one. While `checks_total` is more than `checks` lists, or `rollup` is `pending`, rho never tells a session that they all passed.
- **How often.** rho reads a watched pull request's summary every minute, one on screen every 30 seconds, and one in a list every 5 minutes, every minute while `mergeable` is `undetermined`, or every hour once it has merged. One that is neither watched nor on screen, and whose `updated_at` was a day old at the last read, is read every hour, and at once when a client opens its session. It reads the detail when the summary has changed, while checks run, and otherwise every 10 minutes. Give `updated_at`, or a new comment may take those 10 minutes to show
- **When the forge is down.** A call that takes 5 seconds or more and then fails may mean that the forge is down, unless its answer was `not_found`, `signed_out` or JSON that breaks the format. Once every running call has failed that way, rho tries one call for each of up to 8 other repositories. If those fail that way too, or there are none, the rest of that read fails without a call, until the next read. Give your requests a timeout: giving up takes one or two times that long, and without one up to 2 minutes.

### Addresses rho misreads

Without `resolve`, rho takes everything between the host and the repository's name as the owner. That is wrong in two cases:

| Address | rho reads the owner as | It should be |
| --- | --- | --- |
| A forge served under a path: `https://git.example.com/git/team/app/pulls/12` | `git/team` | `team` |
| Bitbucket Data Center: `https://git.example.com/projects/TEAM/repos/app/pull-requests/12` | `projects/TEAM/repos` | `TEAM` |

rho then asks your adapter for a repository that normally doesn't exist. rho still links the pull request, and clients get your adapter's error for it, not its state. `watch_pull_request` refuses with that error.

To have them read right, list the forge's own host in `link_hosts` and answer [`resolve`](#links-and-references). Otherwise, name the pull request as `team/app#12`, in a workspace whose `origin` is on that host. This works in both cases. Unlink the misread one if it was linked: it never reads as merged, so it keeps rho from marking the session done.

An HTTPS `origin` with such a path, such as `https://git.example.com/git/team/app.git` or Bitbucket's `https://git.example.com/scm/team/app.git`, is misread the same way. `#12` alone then fails too, and `branch` gets the wrong owner. An `origin` without the path, as SSH ones usually are, is read correctly. Your adapter can also drop the path from the owner `branch` gives it, and answer with the right `repo`: rho uses that one for this pull request from then on.

## Checking an adapter

`rho forge check` runs an adapter as the daemon would, against a pull request you give:

```bash
rho forge check https://git.example.com/team/app/pulls/12 -- rho-forge-gitea --url https://git.example.com
```

It runs `describe`, then each verb that `describe` lists, `resolve` only when the adapter claims what you give. With `"lookup": "commit"` it also asks `branch`, with no `branch`, about a commit no repository has, which must find nothing, and about the pull request's `head_oid`, which should find it. When the adapter claims what you give, the check reads the pull request through `resolve`, as the daemon does. For a link on another host, or an id, name the entry's host: `rho forge check --host git.example.com PR-123 -- <command>`. It names every field that doesn't match the format, warns about fields rho doesn't know, which are often typos, and checks the rules that span answers. It never runs `act`, which would change the pull request. It exits 1 when anything is wrong.

It gives the adapter the variables that `env_from_env` names under the host in `config.toml`. Before you have an entry, name them with `--env GITEA_TOKEN`, or `--env GITEA_TOKEN=WORK_TOKEN` to read another one.

Any JSON Schema validator that knows draft 2020-12 can check an adapter. The schema has a definition for what each verb reads and prints, such as `summary_input` and `summary_output`, and one for an error, `failure`. The file as a whole accepts anything, so point a small schema at the definition you want:

```bash
echo '{ "$ref": "forge-adapter.json#/$defs/summary_output" }' > summary.json
echo '{"host": "gitea.com", "repo": {"owner": "gitea", "name": "tea"}, "number": 1}' \
  | rho-forge-gitea --url https://gitea.com summary > answer.json
check-jsonschema --schemafile summary.json answer.json
```

A schema can't check the rules that span two answers: `head_oid` when the adapter can merge, and a `repo` and `number` that match the request.

## What was tried

One adapter was tried with rho, on Gitea 28.5.0. It answered every verb, and rho showed, commented on, drafted, readied and squash-merged its pull requests. Gitea refused a merge when a commit was pushed after rho looked. The small program above was tried there too.

Nothing else was tried:

- No adapter was written for GitLab, Bitbucket or Forgejo. What this page says about them comes from their documentation.
- On Gitea, these were not tried: merging with `merge` or `rebase`, a merge that has conflicts or that branch protection holds back, a scheduled merge, resolved and outdated threads, and a server behind HTTPS.
- [Custom actions](#custom-actions) were tried only with the test adapters in rho's own tests, not on a forge.
- [`diff`](#diff) was tried only with the test adapters in rho's own tests. The calls its table names were read once each on gitlab.com, codeberg.org and bitbucket.org.
- [Lookups by commit](#by-commit) were tried only with the test adapters in rho's own tests, not on a forge.
