extension(
    name = "Mistral AI",
    version = "0.1.0",
    api = "experimental-1",
    description = "Use Mistral models with an API key",
    providers = [provider(
        id = "mistral",
        format = Format.CHAT_COMPLETIONS,
        url = "https://api.mistral.ai/v1",
        catalog = "mistral",
        default_model = "mistral-medium-latest",
        logins = [api_key(
            env = "MISTRAL_API_KEY",
            label = "Mistral API key",
            page = "https://console.mistral.ai/api-keys",
        )],
        # Mistral refuses fields it doesn't know, "reasoning_content" included.
        past_thinking = PastThinking.CONTENT,
    )],
)
