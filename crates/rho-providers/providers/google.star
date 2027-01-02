extension(
    name = "Google",
    version = "0.1.0",
    api = "experimental-1",
    description = "Use Gemini models with an API key",
    providers = [provider(
        id = "google",
        format = Format.GEMINI,
        url = "https://generativelanguage.googleapis.com/v1beta",
        catalog = "google",
        default_model = "gemini-3.1-flash-lite",
        logins = [api_key(
            env = "GEMINI_API_KEY",
            label = "Gemini API key",
            page = "https://aistudio.google.com/app/apikey",
        )],
        gzip = ["/models/*:generateContent", "/models/*:streamGenerateContent"],
    )],
)
