---
title: AWS Bedrock
---

Rho can run Anthropic Claude models through AWS Bedrock. It sends the Anthropic Messages body to Bedrock's `InvokeModelWithResponseStream` and `InvokeModel` APIs and signs each request with AWS Signature Version 4, using the credentials the AWS CLI would use. Rho stores no AWS credentials.

The provider is off until you add its table to `config.toml`. Until then Rho lists no Bedrock models and contacts no AWS endpoint.

## Provider details

| Setting | Value |
| --- | --- |
| Provider | `aws-bedrock` |
| Auth | `none` (the AWS credential chain) |
| Turned on by | `[providers.aws-bedrock]` |
| Region | `region` in the table, else `AWS_REGION`, `AWS_DEFAULT_REGION`, or the profile's `region` |
| Endpoint | The region's Bedrock runtime endpoint |
| Model source | Bedrock `ListInferenceProfiles` |
| Metadata | [models.dev `anthropic`](https://models.dev/providers/anthropic), by the Claude model each profile serves |
| Default model | None |

## Turn it on

Add the table, with or without a region:

```toml
[providers.aws-bedrock]
region = "us-west-2"
```

Then run `/refresh-models` and pick a model, for example:

```text
/model aws-bedrock/us.anthropic.claude-sonnet-4-5-20250929-v1:0
```

Remove the table to turn the provider off again.

## Credentials

Rho reads the AWS settings of whoever runs the session. A daemon session uses its client's environment, not the daemon's. Rho looks for credentials in this order and uses the first it finds:

1. `AWS_ACCESS_KEY_ID` and `AWS_SECRET_ACCESS_KEY`, with `AWS_SESSION_TOKEN` for temporary credentials.
2. The profile named by `AWS_PROFILE` (default `default`) in `~/.aws/config` and `~/.aws/credentials`, or the files `AWS_CONFIG_FILE` and `AWS_SHARED_CREDENTIALS_FILE` name. A profile can use IAM Identity Center (`sso_session` or `sso_start_url`), static keys, or `credential_process`.
3. Container credentials from `AWS_CONTAINER_CREDENTIALS_RELATIVE_URI` or `AWS_CONTAINER_CREDENTIALS_FULL_URI`.
4. The EC2 instance role through IMDSv2. Set `AWS_EC2_METADATA_DISABLED=true` to skip it.

For IAM Identity Center, sign in with `aws sso login --profile <name>` first. Rho reads the cached token and does not refresh an expired one. A profile that assumes a role (`role_arn`) or uses a web identity token file fails with an error instead of falling through to other credentials. Wrap such a profile in `credential_process` if you need it.

When `AWS_BEARER_TOKEN_BEDROCK` is set, Rho sends that Bedrock API key as a bearer token instead of signing.

Credentials with an expiry are fetched again five minutes before they expire.

## Permissions

The caller needs `bedrock:InvokeModelWithResponseStream`, or at least `bedrock:InvokeModel`, on the models it uses, and `bedrock:ListInferenceProfiles` for `/refresh-models`. If streaming is denied with `AccessDeniedException`, Rho sends the turn to `InvokeModel` and stays on it for that session, so replies arrive whole rather than as they are written.

## Models and wire shape

`/refresh-models` lists the region's system-defined inference profiles (`us.anthropic.…`, `global.anthropic.…`) and your account's application inference profiles, and keeps the active ones that serve a Claude model. An application profile is selected by its ARN. Throttled list requests are retried up to three times.

Context window and output limit come from the models.dev `anthropic` row of the Claude model a profile serves. Bedrock has no capabilities API, so reasoning levels follow the Anthropic Models API row for that model when Rho has one cached from an `anthropic` login. Without one, a reasoning level leaves the model's default thinking.

Prompt caching uses the same `cache_control` breakpoints as the [Anthropic provider](/providers/anthropic). Betas go in the body's `anthropic_beta` field.

## Environment and automation

```bash
export AWS_PROFILE=work
export AWS_REGION=us-west-2
rho --provider aws-bedrock \
  --model aws-bedrock/us.anthropic.claude-sonnet-4-5-20250929-v1:0 \
  run "review this project"
```

The `[providers.aws-bedrock]` table must still be in `config.toml`.
