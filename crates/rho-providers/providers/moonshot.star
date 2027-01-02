extension(
    name = "Moonshot AI",
    version = "0.1.0",
    api = "experimental-1",
    description = "Use Moonshot AI models with an API key",
    providers = [provider(
        id = "moonshot",
        format = Format.CHAT_COMPLETIONS,
        url = "https://api.moonshot.ai/v1",
        catalog = "moonshotai",
        logins = [api_key(env = "MOONSHOT_API_KEY", label = "Moonshot API key")],
        # kimi-k3 takes a level even when models.dev can't be read.
        effort = effort(field = EffortField.REASONING_EFFORT, send_unknown = ["kimi-k3"]),
    )],
)
