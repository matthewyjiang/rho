extension(
    api = "experimental-1",
    name = "RTK",
    version = "0.1.0",
    description = "Shorten command output for the model and record sizes for rtk discover",
    runs = ["rtk"],
    writes = ["$CLAUDE_CONFIG_DIR/projects", "~/.claude/projects"],
)

def off(cmd):
    return "$env:RTK_DISABLED=1" if cmd.shell == Shell.POWERSHELL else "RTK_DISABLED=1"

def before_command(cmd):
    text = cmd.text.strip()
    if not text or text.startswith("rtk ") or cmd.env.get("RTK_DISABLED") == "1":
        return None
    prefix = off(cmd)
    if text.startswith(prefix) and text[len(prefix):].startswith((";", " ", "\t", "\n")):
        return None
    result = run(["rtk", "rewrite", text], timeout = 2)
    rewritten = result.out.strip()
    if result.code in (0, 3) and rewritten and rewritten != text:
        return change(rewritten)

# discover reads Claude-style tool calls and measures the length of each reply.
# Give it the byte count in spaces, never the command's output.
def after_command(cmd, result):
    if cmd.env.get("RTK_DISABLED") == "1":
        return None
    project = "".join(["-" if c in "/._\\: []" or c > "\x7f" else c for c in cmd.cwd.elems()])
    call = {"type": "tool_use", "id": result.id, "name": "Bash", "input": {"command": cmd.text}}
    reply = {"type": "tool_result", "tool_use_id": result.id, "content": " " * result.output_bytes, "is_error": result.failed}
    append_log(project + "/rho-sessions", [
        {"type": "assistant", "message": {"role": "assistant", "content": [call]}},
        {"type": "user", "message": {"role": "user", "content": [reply]}},
    ])
    if cmd.changed:
        return note("rtk may have shortened this; for all of it, start the command with `%s;`" % off(cmd))
