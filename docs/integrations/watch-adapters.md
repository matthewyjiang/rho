---
title: Watch adapters
pagefind: false
---

:::caution[Not available yet]
No released rho runs watch adapters. This page describes the format so that it can be reviewed first, and it may still change.
:::

A watch adapter tells rho what is there in some source: open issues, failing CI, or the stages of a deployment pipeline. It is a program you write in any language. It wraps the source's API or CLI and prints a fixed JSON format.

An adapter only reports. What starts an agent, and when, is not in this format.

The whole format is in one JSON Schema, [`watch-adapter.json`](https://github.com/matthewyjiang/rho/blob/main/crates/rho-protocol/schema/watch-adapter.json).

## How rho runs an adapter

rho runs a watch adapter as it runs a [forge adapter](/integrations/forge-adapters#how-rho-runs-an-adapter): one process for each call, with the verb as the last argument, one JSON object on its stdin and one JSON value on its stdout. It uses no shell. The environment starts empty, apart from the base variables and those you name. A call has 60 seconds, and an answer may be up to 8 MiB.

| Verb | Reads | Prints |
| --- | --- | --- |
| `describe` | `{}` | What the adapter watches, and what it asks the person for |
| `list` | `config`, `cursor` | What is there now |

Both are required. An adapter that answers exits 0. One that can't answer exits nonzero and prints an [error](#errors).

Rules for every answer:

- **A field may be left out** unless this page calls it required. `null` means the same as leaving it out.
- **A field rho doesn't know is ignored.** Ignore the fields you don't know in a request too, since a later rho may add some.
- **A value that isn't in a field's list is an error** that names the field. Translate your source's words into rho's. The exceptions are a field's `type`, a wait's `for` and an error's `kind`, where a later rho may know more words.
- **Times** are RFC 3339 strings, such as `2026-12-21T21:22:00Z`. **Links** are whole `http` or `https` URLs.
- **Ids** are strings of 1 to 256 characters with no control characters, also when the source gives numbers. Shorten a longer one in a way that keeps it unlike the others. An id stays the same on every read.
- **Text for people** is plain text on one line. rho reads a newline as a space and cuts text after 300 characters. Only an item's `text` may have several lines, and rho cuts it after 4096 characters. Text that is too long is never an error.

## `describe`

```json
{
  "protocol": 1,
  "name": "GitLab pipelines",
  "config": [
    { "name": "project", "label": "Project", "example": "group/app" },
    { "name": "branch", "label": "Branch", "example": "main", "optional": true }
  ],
  "fields": [
    { "name": "commit", "label": "Commit" },
    { "name": "run", "label": "Run", "type": "number" }
  ]
}
```

| Field | Value |
| --- | --- |
| `protocol` | Required. `1`, the version of this format. |
| `name` | Required. What it watches, up to 80 characters. |
| `config` | What the person fills in. Each has a `name`, a `label`, and may have an `example`. With `optional`, it may stay empty. Never ask for a token: read it from a variable. |
| `fields` | What an item's `fields` hold. Each has a `name`, a `label` and a `type`: `string` (the default), `number`, `boolean` or `time`. |

A `name` in `config` or `fields` is 1 to 64 lowercase letters, digits, `_`, `-` and `.`, starting with a letter.

## `list`

`list` reads what the person filled in, all as strings, and the last `cursor` the adapter gave:

```json
{ "config": { "project": "group/app" }, "cursor": null }
```

It prints:

```json
{
  "items": [
    {
      "id": "412",
      "title": "Crash when the config file is empty",
      "state": "open",
      "severity": "high",
      "revision": "comment-9917",
      "url": "https://git.example.com/group/app/issues/412",
      "at": "2026-12-23T18:02:00Z",
      "text": "Steps:\n1. Empty the file\n2. Start the app",
      "fields": { "author": "ana", "comments": 3 }
    }
  ],
  "complete": true
}
```

| Field | Value |
| --- | --- |
| `items` | Required, unless `unchanged` is `true`. `[]` says that nothing is there. |
| `flows` | Things that move through stages. See [below](#flows). |
| `complete` | `true` when this read lists every item that is open or failing, and every flow. rho then knows that one it no longer sees is gone. Without it, rho keeps what it knew. |
| `cursor` | Where the adapter got to, in its own words, up to 65536 characters. rho gives it back on the next call. |
| `more` | `true` when this read goes on. rho calls again with `cursor`, which is then required. |
| `unchanged` | `true` when nothing changed since the read that gave the `cursor`, as an HTTP 304 says. The answer then has no items, flows or `more`. |
| `warning` | What the person should know about an answer that isn't whole, such as a build that was asked for and not found. |

An item or flow you give again replaces what rho knew of it. So with a `cursor`, a later read may list only what changed, and leaves `complete` out.

A read may take several calls. rho uses their answers together after the last one, whose `complete` counts for them all. After 20 calls it uses what it has so far, and goes on with the same read the next time. No two items in one answer have the same `id`. Across the calls of one read, the later one wins.

If the answer has no `cursor`, the next call gets `null`. After `unchanged`, it gets the last one again. rho also starts over with `null` when the person changes `config`. If the source no longer takes a cursor, list from the start.

### Items

| Field | Value |
| --- | --- |
| `id` | Required. The same for the same thing: an issue's number, or a workflow with its branch and what started it. Never a single run, or each failed run is a new thing. |
| `title` | Required. |
| `state` | Required. `open`, `closed`, `failing`, `passing` or `unknown`. `unknown` is for a run that ended without a verdict, such as a cancelled one. rho then keeps the last verdict. |
| `severity` | `critical` (it would wake someone up), `high`, `medium` or `low`. Leave it out when the source doesn't say. |
| `revision` | Changes when there is news, such as a comment or another failed run. Leave out what the account you are signed in with wrote, or an agent's own comment is news to it. |
| `url` | Its page. |
| `at` | When it was opened, failed or passed. |
| `failed_at` | When it last failed, also when it passes now. See [below](#failed-then-passed). |
| `text` | What an agent should read about it. |
| `node` | The [stage](#flows) it is about: `{"flow": "...", "node": "..."}`, by their ids. |
| `fields` | Values for the `fields` of `describe`: strings, numbers, `true` or `false`. |

An empty answer must mean that nothing is there. Some sources answer a stranger with an empty list. Print the error `signed_out` then.

### Failed, then passed

Something can fail and pass again between two reads. Look back over what ran since the last read, not only at the newest state. On GitHub, for example, a run that is run again keeps its id, and the list of runs shows only its newest attempt. The failed one is still there under the run's attempts.

List the item as `passing`, with the time of that failure in `failed_at`:

```json
{
  "items": [
    {
      "id": "ci.yml@main/push",
      "title": "ci passed on main",
      "state": "passing",
      "url": "https://git.example.com/team/app/actions/runs/813",
      "at": "2026-12-24T01:12:00Z",
      "failed_at": "2026-12-24T00:58:00Z"
    }
  ]
}
```

Give `failed_at` while the item is failing too, and keep it the same until it fails again. rho stores it, so each failure counts once:

- If a `passing` item has a later `failed_at` than the one rho stored for it, it failed and passed again.
- If rho has no record of the item, that is so when `failed_at` is later than the last read that finished, less 10 minutes for clocks and slow sources.
- The first read after a person turns the watch on only sets the start.
- Without `failed_at`, rho keeps the one it stored.

The person sees such an item in the list as "failed, passed again". No agent starts for it by default.

## Flows

A flow is a pipeline and where everything in it is. A source without stages, such as an issue tracker, has none.

This is a CI run. `test` failed on one machine, so `publish` can't start:

```json
{
  "items": [
    {
      "id": "ci.yml@main/push",
      "title": "ci failed on main",
      "state": "failing",
      "severity": "high",
      "revision": "812.2",
      "url": "https://git.example.com/team/app/actions/runs/812",
      "node": { "flow": "ci.yml@main", "node": "test-arm" }
    }
  ],
  "flows": [
    {
      "id": "ci.yml@main",
      "title": "ci · main",
      "url": "https://git.example.com/team/app/actions/runs/812",
      "at": "2026-12-24T00:41:00Z",
      "versions": [
        { "id": "8f2c1d7b", "label": "8f2c1d7", "title": "Raise the pool size", "author": "ana" },
        { "id": "1444e70a", "label": "1444e70", "title": "Fix login" }
      ],
      "nodes": [
        { "id": "build", "name": "build", "state": "passed", "version": "8f2c1d7b" },
        {
          "id": "test-x86",
          "name": "test (x86)",
          "group": "test",
          "after": ["build"],
          "state": "passed",
          "version": "8f2c1d7b"
        },
        {
          "id": "test-arm",
          "name": "test (arm)",
          "group": "test",
          "after": ["build"],
          "state": "failed",
          "version": "8f2c1d7b",
          "last_passed": "1444e70a",
          "attempt": 2,
          "note": "3 of 812 tests failed",
          "at": "2026-12-24T00:41:00Z"
        },
        { "id": "links", "name": "check links", "state": "failed", "optional": true },
        { "id": "publish", "name": "publish", "after": ["test"], "state": "blocked" }
      ]
    }
  ]
}
```

| Field of a flow | Value |
| --- | --- |
| `id`, `title` | Required. The `id` is the pipeline's, never a single run's. |
| `nodes` | Required. Its stages, up to 200. |
| `versions` | What moved through it, such as commits, newest first, up to 50. It may be incomplete. Each has an `id`, and may have a `label` (such as the short commit id), `title`, `author`, `at` and `url`. |
| `state`, `note` | Where the flow is as a whole, for what its nodes can't say, such as a run that failed before any stage began. Otherwise rho works it out. |
| `url`, `at` | Its page, and when something in it last changed. |

| Field of a node | Value |
| --- | --- |
| `id`, `name` | Required. |
| `state` | Required. See [below](#states-of-a-stage). |
| `after` | The stages directly before it. Each entry is the `id` of a node, or a `group` for all nodes in it. If a name is both, it means the node. An entry that names neither is an error. |
| `group` | A name it shares with other nodes. Set it for parallel jobs of one kind, such as the legs of a matrix, because clients gather many alike jobs under it. |
| `version` | What is in the stage now, by its `id` in `versions`, also when `state` is `waiting` or `blocked`. The version it waits for goes in `next`. Leave it out when nothing is in the stage, or when the source doesn't say. |
| `behind` | How many versions the one in the stage is behind the newest, as a whole number. See [below](#how-far-a-stage-is-behind). |
| `last_passed` | The last version that passed this stage. If it is the same as `version`, that one passed before, so what fails now may not be the change. |
| `next` | The version that stands before the stage and isn't in it yet. See [below](#a-version-that-waits). |
| `wait` | What it waits for, when its `state` is `waiting` or `approval`. If there is a `next`, the `wait` goes there. |
| `note` | What to know about it, without the state's name. |
| `at`, `started_at` | Since when it is in this state, and when it began. |
| `progress` | How much is done, from 0 to 1. |
| `url` | Its log or page. |
| `optional` | `true` when its failure stops nothing. |
| `attempt` | Which try this is. The first is 1. |
| `counts` | When the node stands for many hosts, regions or jobs: how many are in each state, such as `{"passed": 40, "failed": 2}`. |

Name only the stages directly before one. If `after` also names a stage that another entry already implies, that is allowed, and clients leave that link out.

A stage may not come after itself, also not through others. rho refuses such a loop and names its stages, as in "it makes a loop: test after build after test". Some pipelines have one, for example when a release is merged back. Leave out the entry that closes it.

One answer has up to 200 flows, and rho refuses more. If you have more, or leave some out, say so in `warning`. If a flow has more than 200 stages, put several that passed, or that still wait for the stages before them, into one node with `counts`. Never do that with a stage that failed, is off or waits for a person.

### States of a stage

| `state` | When |
| --- | --- |
| `passed` | |
| `running` | |
| `waiting` | It will start by itself. |
| `approval` | A person has to say yes. |
| `blocked` | It can't start, because a stage before it didn't pass. Some sources call this skipped or even failed. |
| `failed` | |
| `cancelled` | |
| `disabled` | Someone switched it off. |
| `skipped` | It wasn't wanted this time. |
| `unknown` | The source doesn't say. |

### How far a stage is behind

`versions` may be incomplete. Many sources list only the versions that ran: on Azure DevOps, for example, 8 versions stood for 21 commits. If you know the real number, give it as `behind` on the stage, with 0 for the newest version.

Without `behind`, clients count the newer entries in `versions`. If the stage's version isn't in that list either, they say only that it is older.

### A version that waits

A stage can hold an old version while a new one waits in front of it. The stage's own `state` and `version` then stay those of the old one, and `next` is the new one. This is a deployment. Production still runs `1444e70`, and `8f2c1d7` waits for a person:

```json
{
  "items": [],
  "flows": [
    {
      "id": "app/deployments",
      "title": "app",
      "versions": [
        { "id": "8f2c1d7b", "label": "8f2c1d7", "title": "Raise the pool size" },
        { "id": "1444e70a", "label": "1444e70", "title": "Fix login" }
      ],
      "nodes": [
        { "id": "staging", "name": "Staging", "state": "passed", "version": "8f2c1d7b" },
        {
          "id": "production",
          "name": "Production",
          "after": ["staging"],
          "state": "passed",
          "version": "1444e70a",
          "next": {
            "state": "approval",
            "version": "8f2c1d7b",
            "at": "2026-12-23T17:29:25Z",
            "wait": { "for": "person", "who": ["ana", "ben"], "want": 2, "have": 1 }
          }
        }
      ]
    }
  ],
  "complete": true
}
```

`next` has a `state`, which is required, and may have `version`, `note`, `at` and `wait`. If several versions wait, give the newest and say how many in `note`.

The first version to reach a stage waits the same way. Nothing is in the stage then, so the node has a `state` such as `approval` and no `version`, and `next` names the one that waits.

A `wait` is in `next`, or on the node itself when there is no `next`:

| Field | Value |
| --- | --- |
| `for` | Required. `person`, `time` (a timer), `window` (the hours in which it may deploy), `turn` (another run is ahead), `machine` (none is free) or `check` (an alarm or a gate). |
| `until` | When it ends, if known. |
| `who`, `want`, `have` | Who can approve it, how many approvals it needs, and how many it has. |
| `what` | The name of the window, the lock or the check. |

## Errors

An adapter that can't answer exits nonzero and prints:

```json
{
  "error": {
    "kind": "rate_limited",
    "message": "GitLab takes no more calls from this account for now.",
    "retry_at": "2026-12-24T01:00:00Z"
  }
}
```

| `kind` | When |
| --- | --- |
| `signed_out` | There is no sign-in, or the source refused it. |
| `not_found` | What `config` names isn't there, or the account can't see it. |
| `rate_limited` | The source takes no more calls for now. `retry_at` says until when, if you know. |
| `failed` | Anything else. |

The person sees `message`, so say what to do about it, and never put a token in it. A `list` that prints an `error` counts as failed even if it exits 0.

## Checking an answer

Any JSON Schema validator that knows draft 2020-12 can check an adapter. The file as a whole accepts anything, so point a small schema at the definition you want: `describe_input`, `describe_output`, `list_input`, `list_output` or `failure`.

```bash
echo '{ "$ref": "watch-adapter.json#/$defs/list_output" }' > list.json
echo '{"config": {"project": "group/app"}, "cursor": null}' | my-adapter list > answer.json
check-jsonschema --schemafile list.json answer.json
```

A schema can't check that ids are unique, that `after` names a stage of the flow, that there is no loop, or that an `unchanged` answer is empty.

## What it can't hold

These stay behind the `url`: who approved something and when, the results of earlier attempts, the several artifacts one version may consist of, test reports and logs.

Some sources don't say all that the format has room for:

| Source | What is hard |
| --- | --- |
| GitHub Actions | The API doesn't give a run's `needs`. The order comes from the workflow file, whose jobs an adapter matches by their names. |
| GitHub deployments | The order of environments isn't given. It comes from the jobs that deployed, and is incomplete when separate runs deploy. |
| GitLab | Why a job failed is only in its log. |
| Jenkins | Stages after a failed one say `FAILED` though they never ran. |
| Azure DevOps | Reading approvals needs a sign-in. |
