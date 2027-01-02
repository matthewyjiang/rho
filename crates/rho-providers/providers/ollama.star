extension(
    name = "Ollama",
    version = "0.1.0",
    api = "experimental-1",
    description = "Use models on your own Ollama server or on Ollama Cloud",
    providers = [
        provider(
            id = "ollama",
            local = True,
            format = Format.CHAT_COMPLETIONS,
            url = "http://127.0.0.1:11434/v1",
            catalog = "ollama",
            # OLLAMA_API_KEY is the one for Ollama Cloud.
            logins = [api_key(env = "RHO_OLLAMA_API_KEY")],
            # Ollama thinks unless told not to. Servers before 0.35 refuse
            # the levels left out here.
            effort = effort(
                field = EffortField.REASONING_EFFORT,
                off_as_none = True,
                unknown_levels = [
                    ReasoningLevel.OFF,
                    ReasoningLevel.LOW,
                    ReasoningLevel.MEDIUM,
                    ReasoningLevel.HIGH,
                    ReasoningLevel.MAX,
                ],
            ),
        ),
        provider(
            id = "ollama-cloud",
            name = "Ollama Cloud",
            format = Format.CHAT_COMPLETIONS,
            url = "https://ollama.com/v1",
            catalog = "ollama-cloud",
            logins = [
                api_key(env = "OLLAMA_API_KEY", page = "https://ollama.com/settings/keys"),
                device_key(connect = "https://ollama.com/connect"),
            ],
            effort = effort(
                field = EffortField.REASONING_EFFORT,
                off_as_none = True,
                unknown_levels = [
                    ReasoningLevel.OFF,
                    ReasoningLevel.LOW,
                    ReasoningLevel.MEDIUM,
                    ReasoningLevel.HIGH,
                    ReasoningLevel.MAX,
                ],
            ),
        ),
    ],
)
