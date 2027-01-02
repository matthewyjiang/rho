extension(
    name = "MiniMax",
    version = "0.1.0",
    api = "experimental-1",
    description = "Use MiniMax models with an API key",
    providers = [provider(
        id = "minimax",
        format = Format.ANTHROPIC,
        url = "https://api.minimax.io/anthropic/v1",
        catalog = "minimax",
        default_model = "MiniMax-M3",
        logins = [api_key(
            env = "MINIMAX_API_KEY",
            page = "https://platform.minimax.io/user-center/basic-information/interface-key",
        )],
    )],
)
