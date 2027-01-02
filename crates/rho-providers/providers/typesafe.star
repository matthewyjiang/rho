extension(
    name = "TypeSafe",
    version = "0.1.0",
    api = "experimental-1",
    description = "Use TypeSafe's Jev decision models with an API key",
    providers = [provider(
        id = "typesafe",
        format = Format.SYSTEM_ONE,
        url = "https://api.typesafe.ai/v1",
        catalog = "typesafe",
        logins = [api_key(env = "TYPESAFE_API_KEY")],
        # TypeSafe answers 400 `max_tokens_exceeded` past its context: 32,507
        # input tokens passed and 33,4xx failed. The permission screen's own
        # text takes under 1,024, and a token of state can be 1.5 of Rho's
        # estimated ones: (32,507 - 1,024) / 1.5 = 20,988, rounded down.
        max_state_tokens = 20500,
        # The paths seen to read gzip request bodies.
        gzip = ["/systemone"],
    )],
)
