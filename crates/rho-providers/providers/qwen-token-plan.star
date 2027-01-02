extension(
    name = "Qwen Token Plan",
    version = "0.1.0",
    api = "experimental-1",
    description = "Use Qwen models with a Token Plan key",
    providers = [provider(
        id = "qwen-token-plan",
        format = "chat-completions",
        # Singapore, for accounts outside China.
        url = "https://token-plan.ap-southeast-1.maas.aliyuncs.com/compatible-mode/v1",
        catalog = "alibaba-token-plan",
        logins = [api_key(env = "QWEN_TOKEN_PLAN_API_KEY")],
        # Qwen can leave out a tool call's id.
        tool_calls = "lenient",
    )],
)
