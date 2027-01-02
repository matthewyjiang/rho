extension(
    name = "OpenRouter",
    version = "0.1.0",
    api = "experimental-1",
    description = "Use OpenRouter models with a browser sign-in or an API key",
    providers = [provider(
        id = "openrouter",
        format = Format.CHAT_COMPLETIONS,
        url = "https://openrouter.ai/api/v1",
        catalog = "openrouter",
        # "anthropic/claude-sonnet-4" is "claude-sonnet-4" of "anthropic" on models.dev.
        models_by_maker = True,
        logins = [
            api_key(env = "OPENROUTER_API_KEY"),
            browser_key(
                env = "OPENROUTER_API_KEY",
                authorize = "https://openrouter.ai/auth",
                exchange = "https://openrouter.ai/api/v1/auth/keys",
            ),
        ],
        # Every thinking model can be told "none", and a model that models.dev
        # doesn't know gets the level as chosen.
        effort = effort(field = EffortField.REASONING_OBJECT, off_as_none = True, send_unknown = ["*"]),
    )],
)
