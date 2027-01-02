extension(
    name = "Poolside",
    version = "0.1.0",
    api = "experimental-1",
    description = "Use Poolside models with an API key",
    providers = [provider(
        id = "poolside",
        format = "chat-completions",
        url = "https://inference.poolside.ai/v1",
        catalog = "poolside",
        model_prefix = "poolside/",
        logins = [api_key(env = "POOLSIDE_API_KEY", page = "https://platform.poolside.ai")],
        # Poolside thinks unless told not to.
        thinking = {
            "off": {"chat_template_kwargs": {"enable_thinking": False}},
            "max": {},
        },
    )],
)
