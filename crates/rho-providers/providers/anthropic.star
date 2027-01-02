extension(
    name = "Anthropic",
    version = "0.1.0",
    api = "experimental-1",
    description = "Use Claude models with an API key",
    providers = [provider(
        id = "anthropic",
        format = Format.ANTHROPIC,
        url = "https://api.anthropic.com/v1",
        catalog = "anthropic",
        default_model = "claude-sonnet-5-6",
        logins = [api_key(
            env = "ANTHROPIC_API_KEY",
            page = "https://platform.claude.com/settings/keys",
        )],
        # For models that the list gives no `thinking.types.disabled`. Remove
        # both once every model in the real list has one.
        listed_thinking = listed_thinking(
            can_turn_off = ["claude-opus-5", "claude-sonnet-5", "claude-haiku-5-5"],
            always_on = [
                "claude-opus-5-5",
                "claude-opus-5-6",
                "claude-sonnet-5-5",
                "claude-sonnet-5-6",
                "claude-fable-5",
                "claude-mythos-5",
                "claude-mythos-preview",
            ],
        ),
        prompt_cache_seconds = 300,
        gzip = ["/messages"],
    )],
)
