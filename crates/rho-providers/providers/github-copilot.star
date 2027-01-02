extension(
    name = "GitHub Copilot",
    version = "0.1.0",
    api = "experimental-1",
    description = "Use your GitHub Copilot plan",
    providers = [provider(
        id = "github-copilot",
        format = Format.CHAT_COMPLETIONS,
        url = "https://api.githubcopilot.com",
        catalog = "github-copilot",
        thinking = [],
        # Copilot only answers editors, so Rho says which one it is.
        headers = {
            "Accept": "application/json",
            "User-Agent": "rho/{version}",
            "Editor-Version": "rho/{version}",
            "Editor-Plugin-Version": "rho/{version}",
            "Copilot-Integration-Id": "vscode-chat",
        },
        logins = [account(
            id = "github-copilot",
            env = "GITHUB_COPILOT_TOKEN",
            label = "GitHub Copilot",
            client_id = "Iv1.b507a08c87ecfe98",
            scope = "read:user",
            device = "https://github.com/login/device/code",
            token = "https://github.com/login/oauth/access_token",
            # GitHub's token can't call a model: it gets one that can.
            key = account_key(
                url = "https://api.github.com/copilot_internal/v2/token",
                headers = {
                    "Authorization": "token {token}",
                    "User-Agent": "rho/{version}",
                },
                read = read_key,
            ),
        )],
    )],
)

def read_key(answer):
    # The address depends on the plan.
    return key(
        token = answer["token"],
        expires_at = answer["expires_at"],
        url = (answer.get("endpoints") or {}).get("api"),
    )
