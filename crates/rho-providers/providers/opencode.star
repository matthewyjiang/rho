extension(
    name = "OpenCode",
    version = "0.1.0",
    api = "experimental-1",
    description = "Use OpenCode Zen or your OpenCode Go plan with an API key",
    providers = [
        provider(
            id = "opencode",
            name = "OpenCode Zen",
            format = Format.CHAT_COMPLETIONS,
            formats_by_model = True,
            url = "https://opencode.ai/zen/v1",
            catalog = "opencode",
            session_header = "x-opencode-session",
            # Listed for everyone, but they only work in OpenCode itself.
            skip_free_models = True,
            logins = [api_key(
                # Not OPENCODE_API_KEY, which would list the models of both.
                env = "OPENCODE_ZEN_API_KEY",
                method = "Zen pay-as-you-go",
                page = "https://opencode.ai/auth",
            )],
        ),
        provider(
            id = "opencode-go",
            name = "OpenCode Go",
            format = Format.CHAT_COMPLETIONS,
            formats_by_model = True,
            url = "https://opencode.ai/inference/go/v1",
            catalog = "opencode-go",
            # Go refuses a request without it.
            session_header = "x-opencode-session",
            login_entry = "opencode",
            logins = [api_key(
                env = "OPENCODE_API_KEY",
                method = "Go subscription",
                shared_with = "opencode",
                page = "https://opencode.ai/auth",
            )],
            limits = limits(
                url = "https://opencode.ai/inference/go/v1/usage",
                read = read_limits,
            ),
        ),
    ],
)

def read_limits(answer):
    usage = answer.get("usage") or {}
    windows = [("5-hour", "rolling"), ("Weekly", "weekly"), ("Monthly", "monthly")]
    return [read_bar(name, usage[key]) for name, key in windows if usage.get(key)]

def read_bar(name, window):
    if window.get("percent") == None:
        return None
    return bar(
        window = name,
        left = 1 - window["percent"] / 100,
        resets = window.get("resetsAt"),
        note = "rate-limited" if window.get("status") == "rate-limited" else None,
    )
