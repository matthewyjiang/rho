---
title: AWS Bedrock
---

Rho can run Anthropic Claude models through AWS Bedrock. It sends the Anthropic Messages body to Bedrock's `InvokeModelWithResponseStream` and `InvokeModel` APIs and signs each request with AWS Signature Version 4, using credentials from the AWS CLI. Rho stores no AWS credentials.

The provider is off until you add its table to `config.toml`. Until then Rho lists no Bedrock models and contacts no AWS endpoint.

## Provider details

| Setting | Value |
| --- | --- |
| Provider | `aws-bedrock` |
| Auth | `none` (credentials from `aws configure export-credentials`) |
| Turned on by | `[providers.aws-bedrock]` |
| Region | `region` in the table, else `AWS_REGION` or `AWS_DEFAULT_REGION` |
| Profile | `profile` in the table, else the AWS CLI's choice (`AWS_PROFILE`, then `default`) |
| Endpoint | The region's Bedrock runtime endpoint |
| Model source | Bedrock `ListInferenceProfiles` |
| Metadata | [models.dev `anthropic`](https://models.dev/providers/anthropic), by the Claude model each profile serves |
| Default model | None |

## Turn it on

Add the table. Both keys are optional:

```toml
[providers.aws-bedrock]
region = "us-west-2"
profile = "work"
```

Then run `/refresh-models` and pick a model, for example:

```text
/model aws-bedrock/us.anthropic.claude-sonnet-4-5-20250929-v1:0
```

Remove the table to turn the provider off again.

## Credentials

Rho needs AWS CLI v2 on `PATH`. Before the first request, and again five minutes before the credentials expire, Rho runs:

```bash
aws configure export-credentials --format process [--profile <profile>]
```

The command runs without a shell and must finish within 60 seconds. `--profile` is passed when the table sets `profile`. Otherwise the AWS CLI picks the profile from `AWS_PROFILE`, then `default`. Whatever the AWS CLI can sign in with works: IAM Identity Center, a role to assume (`role_arn` with `source_profile` or `credential_source`), web identity, static keys, `credential_process`, environment keys, container credentials, or the EC2 instance role. Rho reads no AWS config files itself.

Rho caches the exported credentials until five minutes before their `Expiration`. When Bedrock refuses a request with `ExpiredTokenException` or `InvalidSignatureException`, Rho exports again and resends the request once.

Rho runs the AWS CLI with the AWS variables of whoever runs the session. A daemon session uses its client's environment, not the daemon's.

If the AWS CLI is missing, or the export fails (for example because an IAM Identity Center session expired), the request fails with the AWS CLI's message. Sign in again, for example with `aws sso login --profile <name>`, and retry.

When `AWS_BEARER_TOKEN_BEDROCK` is set, Rho sends that Bedrock API key as a bearer token instead of signing, and does not run the AWS CLI.

## Permissions

The caller needs `bedrock:InvokeModelWithResponseStream`, or at least `bedrock:InvokeModel`, on the models it uses, and `bedrock:ListInferenceProfiles` for `/refresh-models`. If streaming is denied with `AccessDeniedException`, Rho sends the turn to `InvokeModel` and stays on it for that session, so replies arrive whole rather than as they are written.

## Models and wire shape

`/refresh-models` lists the region's system-defined inference profiles (`us.anthropic.…`, `global.anthropic.…`) and your account's application inference profiles, and keeps the active ones that serve a Claude model. An application profile is selected by its ARN. Throttled list requests are retried up to three times.

Context window and output limit come from the models.dev `anthropic` row of the Claude model a profile serves. Bedrock has no capabilities API, so reasoning levels follow the Anthropic Models API row for that model when Rho has one cached from an `anthropic` login. Without one, a reasoning level leaves the model's default thinking.

Prompt caching uses the same `cache_control` breakpoints as the [Anthropic provider](/providers/anthropic). Betas go in the body's `anthropic_beta` field.

## Environment and automation

```bash
export AWS_PROFILE=work # or profile in the table
export AWS_REGION=us-west-2 # or region in the table
rho --provider aws-bedrock \
  --model aws-bedrock/us.anthropic.claude-sonnet-4-5-20250929-v1:0 \
  run "review this project"
```

The `[providers.aws-bedrock]` table must still be in `config.toml`.
