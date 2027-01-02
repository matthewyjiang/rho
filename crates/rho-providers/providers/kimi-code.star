extension(
    name = "Kimi Code",
    version = "0.1.0",
    api = "experimental-1",
    description = "Use your Kimi Code plan",
    providers = [provider(
        id = "kimi-code",
        format = "chat-completions",
        url = "https://api.kimi.com/coding/v1",
        catalog = "kimi-code-plan-cn",
        # The plan has no prices of its own: "k3" counts as "kimi-k3" of the API.
        prices = {"catalog": "moonshotai", "prefix": "kimi-"},
        effort = {"field": "reasoning_effort", "send_unknown": ["*"]},
        login_entry = "moonshot",
        logins = [account(
            id = "kimi-oauth",
            env = "KIMI_ACCESS_TOKEN",
            client_id = "17e5f671-d194-4dfb-9706-5516cb48c098",
            device = "https://auth.kimi.com/api/oauth/device_authorization",
            token = "https://auth.kimi.com/api/oauth/token",
        )],
    )],
)
