extension(
    name = "Kimi Code",
    version = "0.1.0",
    api = "experimental-1",
    description = "Use your Kimi Code plan",
    providers = [provider(
        id = "kimi-code",
        format = Format.CHAT_COMPLETIONS,
        url = "https://api.kimi.com/coding/v1",
        catalog = "kimi-code-plan-cn",
        # The plan has no prices of its own: "k3" counts as "kimi-k3" of the API.
        prices = prices(catalog = "moonshotai", prefix = "kimi-"),
        effort = effort(field = EffortField.REASONING_EFFORT, send_unknown = ["*"]),
        login_entry = "moonshot",
        limits = limits(
            url = "https://api.kimi.com/coding/v1/usages",
            read = read_limits,
        ),
        logins = [account(
            id = "kimi-oauth",
            env = "KIMI_ACCESS_TOKEN",
            client_id = "17e5f671-d194-4dfb-9706-5516cb48c098",
            device = "https://auth.kimi.com/api/oauth/device_authorization",
            token = "https://auth.kimi.com/api/oauth/token",
        )],
    )],
)

def read_limits(answer):
    bars = [
        read_bar(limit["detail"], length(limit.get("window")))
        for limit in answer.get("limits") or []
    ]
    if answer.get("usage"):
        bars.append(read_bar(answer["usage"], "Weekly"))
    return bars

# Kimi writes some numbers as text, and says what is left or what is used.
def read_bar(detail, window):
    limit = float(detail["limit"])
    left = detail.get("remaining")
    if left == None and detail.get("used") != None:
        left = limit - float(detail["used"])
    if limit <= 0 or left == None:
        return None
    return bar(window = window, left = float(left) / limit, resets = detail["resetTime"])

def length(window):
    for unit, seconds in [("MINUTE", 60), ("HOUR", 60 * 60), ("DAY", 24 * 60 * 60)]:
        if window and unit in window["timeUnit"]:
            return window["duration"] * seconds
    return "Usage"
