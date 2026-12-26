---
title: AWS Bedrock
---

Rho can run Anthropic Claude models through AWS Bedrock. It uses the Anthropic Messages API that the Bedrock runtime serves at `/anthropic/v1/messages`. Requests are signed with AWS Signature Version 4 using credentials from the AWS CLI, or carry a Bedrock API key.

Bedrock is off until you sign in with `/login aws-bedrock`, which writes `[providers.aws-bedrock]` to `config.toml`. Until then Rho lists no Bedrock models and contacts no AWS endpoint.

## Provider details

| Setting | Value |
| --- | --- |
| Provider | `aws-bedrock` |
| Auth | `aws-bedrock-api-key` (a Bedrock API key), `aws-login` (an AWS CLI profile). With no `auth` chosen, a key wins when there is one |
| Turned on by | `[providers.aws-bedrock]`, which `/login aws-bedrock` writes |
| Region | `region` in the table, else `AWS_REGION` or `AWS_DEFAULT_REGION` |
| Profile | `profile` in the table, else the AWS CLI's choice (`AWS_PROFILE`, then `default`) |
| Endpoint | The region's Bedrock runtime endpoint |
| Model source | Bedrock `ListInferenceProfiles` |
| Metadata | [models.dev `amazon-bedrock`](https://models.dev/providers/amazon-bedrock) |
| Default model | None |

## Sign in

Run `/login aws-bedrock` and pick a method.

**AWS login** asks for an AWS CLI profile, prefilled with the one already set up; leave it blank for the CLI's default credentials (`AWS_PROFILE`, environment keys, an instance role). Then it asks for a region, prefilled with the one already set up, else `AWS_REGION` or `AWS_DEFAULT_REGION`, else `us-east-1`. Rho then saves both in the table and checks that `aws configure export-credentials` works for the profile:

- If it works, the login is done, with no prompt, and the region's models are listed.
- If the profile's IAM Identity Center session expired, Rho runs `aws sso login --no-browser --profile <name>` for you and shows its link, as other logins show theirs. Over SSH, or anywhere without a browser, it adds `--use-device-code` and shows the code too. Once you approve, Rho checks again and lists the models. A login that shows no link within 30 seconds fails, and one you do not finish within 15 minutes ends.
- If the login fails, you cancel it, or you quit Rho or switch sessions before it ends, the table goes back to what it was, so a working setup stays.

Rho stores no AWS credentials for an AWS login.

**Bedrock API key** asks for a region, then the key, as Ollama's login asks for its address and then a key. The key is saved in the credential store like any other provider's key. Requests send it as `Authorization: Bearer <key>` and do not run the AWS CLI. `AWS_BEARER_TOKEN_BEDROCK` overrides a saved key, as each provider's variable does.

With a key, saved or in that variable, a new session that names no `auth` uses the key, even where the AWS CLI could sign in too. A session already open on the AWS login stays on it. To sign with the AWS login beside a key, set `auth = "aws-login"` next to the model, or pass `--auth aws-login`. An `[internal_agents.*]` entry on `aws-bedrock` that names no `auth` takes one chosen for the conversation when that is on Bedrock too, and otherwise picks the same way: a key when there is one, else the AWS login.

`rho login aws-bedrock-api-key` and other clients ask for no region: the key uses the one in the table, else `AWS_REGION` or `AWS_DEFAULT_REGION`, which a first setup records in the table. With neither, the key is refused and nothing is saved.

Then pick a model, for example:

```text
/model aws-bedrock/us.anthropic.claude-sonnet-4-5-20250929-v1:0
```

`/logout aws-bedrock`, with either method, removes the table and any saved key, which turns Bedrock off. It does not run `aws sso logout`: your AWS CLI session stays as it was.

`rho login aws-login` and the first-run setup sign in the same way, with the profile and region already in the table, or the ones your AWS settings select, which the login then records. Frontends write the table through the providers config table (`aws-bedrock`). You can also write it by hand; an open session picks up a change from its next prompt. Both keys are optional:

```toml
[providers.aws-bedrock]
region = "us-west-2"
profile = "work"
```

## Credentials

Rho needs AWS CLI v2 on `PATH`. Before the first request, and again five minutes before the credentials expire, Rho runs:

```bash
aws configure export-credentials --format process [--profile <profile>]
```

For an AWS login, the command runs without a shell, with the whole environment of whoever runs the session, must finish within 60 seconds, and may print at most 64 KiB. When it ends, is stopped or runs out of time, everything it started is stopped too. `--profile` is passed when the table sets `profile`. Otherwise the AWS CLI picks the profile from `AWS_PROFILE`, then `default`. Whatever the AWS CLI can sign in with works: IAM Identity Center, a role to assume (`role_arn` with `source_profile` or `credential_source`), web identity, static keys, `credential_process`, environment keys, container credentials, or the EC2 instance role. Rho reads no AWS config files itself.

Rho caches the exported credentials until five minutes before their `Expiration`. When Bedrock refuses a request with HTTP 401, Rho forgets them, so the next request exports again. A daemon session runs the CLI with its client's environment, not the daemon's.

If the AWS CLI is missing, the export fails (for example because an IAM Identity Center session expired), or no region is set, the turn fails with a message that says which. For an expired IAM Identity Center session it says that the AWS login expired. For another failed export it has the command and its exit status, but not what the AWS CLI printed, which may hold a secret. Run `aws sts get-caller-identity --profile <profile>` in a terminal to see that. A request Bedrock refuses (HTTP 401 or 403, as for a model the role may not invoke) says so instead.

The message is the same in every client and says to sign in to AWS Bedrock again. Rho in a terminal adds how: `/login aws-bedrock` in the TUI, `rho login aws-login` (or `rho login aws-bedrock-api-key`) for `rho run` and `rho attach`. Another client has its own sign-in for the provider.

## Permissions

The caller needs `bedrock:InvokeModel` on the models it uses, which covers streamed replies on the Messages API, and `bedrock:ListInferenceProfiles` for `/refresh-models`.

## Models and wire shape

`/refresh-models` lists the region's system-defined inference profiles (`us.anthropic.…`, `global.anthropic.…`) and keeps the active ones that serve a Claude model. Application inference profiles are not listed yet.

Context window, output limit and prices come from the models.dev `amazon-bedrock` row of each profile. Bedrock has no capabilities API, so reasoning levels follow the Anthropic Models API row for the Claude model a profile serves, when Rho has one cached from an `anthropic` login. Without one, the model offers no reasoning levels.

Requests and replies are the same as the [Anthropic provider](/providers/anthropic)'s: the same body, with the Bedrock model id as `model`, the same `anthropic-version` and `anthropic-beta` headers, and the same JSON or server-sent-event replies. Prompt caching uses the same `cache_control` breakpoints.

## Environment and automation

```bash
export AWS_PROFILE=work # or profile in the table
export AWS_REGION=us-west-2 # or region in the table
# or, for a Bedrock API key: export AWS_BEARER_TOKEN_BEDROCK=...
rho --provider aws-bedrock \
  --model us.anthropic.claude-sonnet-4-5-20250929-v1:0 \
  run "review this project"
```

The `[providers.aws-bedrock]` table must still be in `config.toml`; `rho login aws-login` writes it.
