extension(
    name = "Meta",
    version = "0.1.0",
    api = "experimental-1",
    description = "Use Meta's models with an API key or your Muse subscription",
    providers = [provider(
        id = "meta",
        format = Format.CHAT_COMPLETIONS,
        url = "https://api.meta.ai/v1",
        catalog = "meta",
        default_model = "muse-spark-1.2",
        logins = [
            api_key(env = "MODEL_API_KEY", page = "https://dev.meta.ai/"),
            account(
                id = "meta-muse",
                env = "META_API_KEY",
                label = "Muse subscription",
                method = "Subscription",
                client_id = "1031625952748946",
                device = "https://auth.meta.com/oidc/device/authorization/",
                token = "https://auth.meta.com/oidc/device/token/",
                # The account's token can't call a model: it buys a key that can.
                key = account_key(
                    url = "https://api.meta.ai/muse-code/key",
                    body = {},
                    headers = {"x-api-version": "1.0.0"},
                    read = read_key,
                ),
            ),
        ],
    )],
)

def read_key(answer):
    if not answer.get("api_key"):
        return None
    # Meta doesn't say how long a key lasts. This is what was seen.
    return key(token = answer["api_key"], expires_in = 86400)
