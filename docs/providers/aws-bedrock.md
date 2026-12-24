---
title: AWS Bedrock
---

Rho can run Anthropic Claude models through AWS Bedrock. It uses the Anthropic Messages API that the Bedrock runtime serves at `/anthropic/v1/messages`. Requests are signed with AWS Signature Version 4 using credentials from the AWS CLI, or carry a Bedrock API key.

Bedrock is off until you sign in with `/login aws-bedrock`, which writes `[providers.aws-bedrock]` to `config.toml`. Until then Rho lists no Bedrock models and contacts no AWS endpoint.

## Provider details

| Setting | Value |
| --- | --- |
| Provider | `aws-bedrock` |
| Auth | `aws-login` (an AWS CLI profile), `aws-bedrock-api-key` (a Bedrock API key) |
| Turned on by | `[providers.aws-bedrock]`, which `/login aws-bedrock` writes |
| Region | `region` in the table, else `AWS_REGION` or `AWS_DEFAULT_REGION` |
| Profile | `profile` in the table, else the AWS CLI's choice (`AWS_PROFILE`, then `default`) |
| Endpoint | The region's Bedrock runtime endpoint |
| Model source | Bedrock `ListInferenceProfiles` |
| Metadata | [models.dev `anthropic`](https://models.dev/providers/anthropic), by the Claude model each profile serves |
| Default model | None |

## Sign in

Run `/login aws-bedrock` and pick a method.

**AWS login** lists the profiles `aws configure list-profiles` prints, plus **Default credentials** (the CLI's choice: `AWS_PROFILE`, environment keys, an instance role). Then pick a region. The list starts with the one already in the table, then `AWS_REGION`, `AWS_DEFAULT_REGION`, or the profile's `region`. Rho saves the profile and region in the table and checks that `aws configure export-credentials` works for the profile:

- If it works, the login is done and the region's models are listed.
- If the profile's IAM Identity Center session expired, Rho runs `aws sso login --no-browser --profile <name>` for you and shows its link, as other logins show theirs. Over SSH, or anywhere without a browser, it adds `--use-device-code` and shows the code too. Once you approve, Rho checks again and lists the models.

Rho stores no AWS credentials for an AWS login. When the profile's session expires later, `/login` lists AWS login as signed out again.

**Bedrock API key** asks for a region, then the key. The key is saved in the credential store like any other provider's key. Requests send it as `Authorization: Bearer <key>` and do not run the AWS CLI. `AWS_BEARER_TOKEN_BEDROCK` overrides a saved key, as each provider's variable does.

Then pick a model, for example:

```text
/model aws-bedrock/us.anthropic.claude-sonnet-4-5-20250929-v1:0
```

`/logout aws-bedrock` removes the table and the saved key, which turns Bedrock off. It does not run `aws sso logout`: your AWS CLI session stays as it was.

`rho login aws-login` and the first-run setup sign in the same way, with the profile and region already in the table or the ones your AWS settings select. You can also write the table by hand. Both keys are optional:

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

For an AWS login, the command runs without a shell and must finish within 60 seconds. `--profile` is passed when the table sets `profile`. Otherwise the AWS CLI picks the profile from `AWS_PROFILE`, then `default`. Whatever the AWS CLI can sign in with works: IAM Identity Center, a role to assume (`role_arn` with `source_profile` or `credential_source`), web identity, static keys, `credential_process`, environment keys, container credentials, or the EC2 instance role. Rho reads no AWS config files itself.

Rho caches the exported credentials until five minutes before their `Expiration`. When Bedrock refuses a request with `ExpiredTokenException` or `InvalidSignatureException`, Rho exports again and resends the request once.

Rho runs the AWS CLI with the AWS variables of whoever runs the session. A daemon session uses its client's environment, not the daemon's.

If the AWS CLI is missing, or the export fails (for example because an IAM Identity Center session expired), the request fails with the AWS CLI's message. Run `/login aws-bedrock` to sign in again, and retry.

## Permissions

The caller needs `bedrock:InvokeModel` on the models it uses, which covers streamed replies on the Messages API, and `bedrock:ListInferenceProfiles` for `/refresh-models`.

## Models and wire shape

`/refresh-models` lists the region's system-defined inference profiles (`us.anthropic.…`, `global.anthropic.…`) and your account's application inference profiles, and keeps the active ones that serve a Claude model. An application profile is selected by its ARN. Throttled list requests are retried up to three times.

Context window and output limit come from the models.dev `anthropic` row of the Claude model a profile serves. Bedrock has no capabilities API, so reasoning levels follow the Anthropic Models API row for that model when Rho has one cached from an `anthropic` login. Without one, a reasoning level leaves the model's default thinking.

Requests and replies are the same as the [Anthropic provider](/providers/anthropic)'s: the same body, with the Bedrock model id as `model`, the same `anthropic-version` and `anthropic-beta` headers, and the same JSON or server-sent-event replies. Prompt caching uses the same `cache_control` breakpoints.

## Environment and automation

```bash
export AWS_PROFILE=work # or profile in the table
export AWS_REGION=us-west-2 # or region in the table
# or, for a Bedrock API key: export AWS_BEARER_TOKEN_BEDROCK=... and pass --auth aws-bedrock-api-key
rho --provider aws-bedrock \
  --model us.anthropic.claude-sonnet-4-5-20250929-v1:0 \
  run "review this project"
```

The `[providers.aws-bedrock]` table must still be in `config.toml`; `rho login aws-login` writes it.
