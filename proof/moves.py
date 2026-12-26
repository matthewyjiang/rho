"""Old services move into rho's one service, on the real service manager of this machine: Linux, macOS, Windows.

    moves.py <old rho> <new rho> <debug|release> <part>...

Each part starts from nothing but the old release: the bridge its own `rho daemon bridge setup` installs, an
MCP server as the docs have a person set it up by hand, a device that stays connected, and a second rho home
linked as another machine. Then rho is updated in place. `debug` builds end themselves at a step of the move.
Refuses to run outside a throwaway machine (rho_box). Prints no environment, no service file and no token.
"""
import base64, json, os, plistlib, shutil, socket, subprocess, sys, threading, time

OLD, NEW, FLAVOR, PARTS = os.path.abspath(sys.argv[1]), os.path.abspath(sys.argv[2]), sys.argv[3], sys.argv[4:]
TEST = "rho-test-box"
os.environ["RHO_CREDENTIAL_STORE"] = "file"
os.environ.pop("RHO_HOME", None)
if FLAVOR == "debug":
    # Without a name a debug build has no service; and it opens no port it is not told to.
    os.environ.update(RHO_TEST_SERVICE=TEST, RHO_TEST_LISTEN_PORT="28766")
from rho_box import *

BRIDGE, MCP, HAND, OTHER = 28766, 28765, 28767, 28768
BIN = os.path.join(HOME, "rho-proof", "bin", "rho" + EXE)
ELSEWHERE = os.path.join(HOME, "rho-other")
OTHER_BIN = os.path.join(ELSEWHERE, "bin", "rho" + EXE)
LOGS = os.path.join(HOME, "rho-proof")
rho = Rho(BIN)
one = manager(TEST if FLAVOR == "debug" else None)
bridge = TaskScheduler("rho-daemon-http") if WINDOWS else Launchd("dev.rho.daemon-http") if MAC else Systemd("rho-daemon-http")
mcp = None if WINDOWS else Launchd("dev.rho.mcp") if MAC else Systemd("rho-mcp")
B, M = ("rho-daemon-http", None) if WINDOWS else ("dev.rho.daemon-http", "dev.rho.mcp") if MAC else (bridge.unit, mcp.unit)
DEFINITION = os.path.join(HOME, "AppData", "Local", "rho", "rho-daemon-http.xml") if WINDOWS else bridge.file
MOVED = {B: "moved"} if WINDOWS else {B: "moved", M: "moved"}
PATHS = "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin"
KEPT = {k: os.environ[k] for k in ("RHO_CREDENTIAL_STORE", "RHO_TEST_SERVICE", "RHO_TEST_LISTEN_PORT") if k in os.environ}


def quiet(*args, **more):
    flags = {"creationflags": 0x00000208} if WINDOWS else {"start_new_session": True}  # detached, own group
    return subprocess.Popen(args, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, **flags, **more)


def other(*args, timeout=90):
    """rho on the second home: the new rho, listening itself."""
    return sh(OTHER_BIN, *args, timeout=timeout, env=other_env())


def other_env():
    env = {k: v for k, v in os.environ.items() if not k.startswith("RHO_TEST")}
    return {**env, "RHO_HOME": os.path.join(ELSEWHERE, "home"), "RHO_DAEMON_RUNTIME_DIR": os.path.join(ELSEWHERE, "run")}


def pid_on(port):
    if WINDOWS:
        for line in sh("netstat", "-ano", "-p", "tcp").stdout.splitlines():
            words = line.split()
            if len(words) == 5 and words[1].endswith(f":{port}") and words[2].endswith(":0"):
                return int(words[4])
        return None
    if MAC:
        found = sh("/usr/sbin/lsof", "-nP", f"-iTCP:{port}", "-sTCP:LISTEN", "-t").stdout.split()
        return int(found[0]) if found else None
    out = sh("ss", "-ltnpH", f"sport = :{port}").stdout
    return int(out.split("pid=")[1].split(",")[0]) if "pid=" in out else None


class Watch(threading.Thread):
    """Whether something takes connections at `port`, 20 times a second: the gaps."""

    def __init__(self, port):
        super().__init__(daemon=True)
        self.port, self.gaps, self.down, self.on = port, [], None, True
        self.start()

    def run(self):
        while self.on:
            try:
                # Windows tries a closed port again for 2 s by itself.
                socket.create_connection(("127.0.0.1", self.port), .25).close()
                if self.down:
                    self.gaps.append(round(time.time() - self.down, 2))
                    self.down = None
            except OSError:
                self.down = self.down or time.time()
            time.sleep(.05)


class Device:
    """A client on a bridge with its token, as rho-ui is."""

    def __init__(self, secret, port):
        self.secret, self.port, self.s = secret, port, None

    def dial(self):
        """Connects and says hello: True, the HTTP status that refused it, or the error."""
        try:
            self.s = s = socket.create_connection(("127.0.0.1", self.port), 1)
            s.settimeout(10)
            key = base64.b64encode(os.urandom(16)).decode()
            s.sendall(f"GET /ws HTTP/1.1\r\nHost: 127.0.0.1:{self.port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\nAuthorization: Bearer {self.secret}\r\n\r\n".encode())
            head = b""
            while b"\r\n\r\n" not in head:
                got = s.recv(1)
                if not got:
                    return "closed"
                head += got
            status = int(head.split(b" ")[1])
            if status != 101:
                return status
            body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "rho/hello", "params": {"protocol": {"major": 0, "minor": 1}, "client": {"name": "proof", "version": "0"}, "role": "frontend", "capabilities": ["answer"]}}).encode()
            mask = os.urandom(4)
            s.sendall(bytes([0x81, 0xFE]) + len(body).to_bytes(2, "big") + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(body)))
            got = s.recv(4096)
            return True if got[:1] == b"\x81" and b'"result"' in got else "no answer"
        except OSError as error:
            return type(error).__name__


class Stay(threading.Thread):
    """A device that stays connected throughout and dials again as its connection drops."""

    def __init__(self, secret, port):
        super().__init__(daemon=True)
        self.device, self.drops, self.away, self.refused, self.on = Device(secret, port), [], None, {}, True
        self.first = self.device.dial()
        self.start()

    def run(self):
        up = self.first is True
        while self.on:
            if up:
                try:
                    self.device.s.settimeout(.5)
                    while self.on:
                        try:
                            got = self.device.s.recv(65536)
                        except socket.timeout:
                            continue
                        if not got or got[0] & 15 == 8:
                            break
                except OSError:
                    pass
                self.away, up = time.time(), False
            answered = self.device.dial()
            if answered is True:
                up = True
                if self.away:
                    self.drops.append(round(time.time() - self.away, 2))
                self.away = None
            else:
                self.refused[answered] = self.refused.get(answered, 0) + 1
                time.sleep(.1)

    def back(self, limit=30):
        return until(lambda: self.away is None, limit)[0]


def mcp_answers():
    try:
        s = socket.create_connection(("127.0.0.1", MCP), 5)
        s.settimeout(10)
        body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "p", "version": "0"}}})
        s.sendall(f"POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{MCP}\r\nAuthorization: Bearer {box['mcp']}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {len(body)}\r\nConnection: close\r\n\r\n{body}".encode())
        head = s.recv(4096).split(b"\r\n")[0]
        return b" 200 " in head or head
    except OSError as error:
        return type(error).__name__


def secret(run, *args):
    done = run(*args)
    found = [w for w in done.stdout.split() if w.startswith("rho_")]
    if not found:
        sys.exit(f"no token from {args[:3]} [{done.returncode}]")
    return found[0]


def moves():
    try:
        with open(os.path.join(STATE, "replaced-services", "moves.json"), encoding="utf-8") as file:
            return {m["service"]: m["stage"] for m in json.load(file)["moves"]}
    except (OSError, KeyError, ValueError):
        return {}


def old():
    services = (rho.status() or {}).get("old_services")
    return None if services is None else {s["name"]: s.get("reason") or s["state"] for s in services["services"]}


def linked():
    """What the other machine says of its link to this one."""
    done = other("machines", "list", "--json")
    try:
        return [m["state"]["kind"] for m in json.loads(done.stdout)["machines"]]
    except (ValueError, KeyError) as error:
        return f"{type(error).__name__} [{done.returncode}] {sorted(json.loads(done.stdout or '{}'))}"


def online(limit=60):
    return until(lambda: linked() == ["online"] or None, limit)


def there(m):
    return m._status() != "not registered" and os.path.exists(DEFINITION) if WINDOWS else os.path.exists(m.file)


def in_service():
    return one._status() == "Running" if WINDOWS else one.main() == rho.pid() and one.main()


def picture():
    print("     moves", moves(), "| old", old(), "| ports", {p: pid_on(p) for p in (BRIDGE, MCP, HAND)}, "| daemon", rho.pid(), "| rho's service", one.shown(), "| bridge", bridge.shown(), "| link", linked(), flush=True)


def alone(m, port):
    """The old service serves `port` on its own."""
    pid = pid_on(port)
    return (there(m) and pid and pid != rho.pid() and (WINDOWS or m.main() == pid)) or None


def shared_environment(on):
    """What a service manager gives everything it starts, so that debug builds have their name there too."""
    for name in ("RHO_TEST_SERVICE", "RHO_TEST_LISTEN_PORT", "RHO_CREDENTIAL_STORE"):
        value = os.environ.get(name) if on else None
        if MAC:
            sh("launchctl", *(["setenv", name, value] if value else ["unsetenv", name]))
        elif WINDOWS:
            import winreg
            with winreg.OpenKey(winreg.HKEY_CURRENT_USER, "Environment", 0, winreg.KEY_SET_VALUE) as key:
                if value:
                    winreg.SetValueEx(key, name, 0, winreg.REG_SZ, value)
                else:
                    try:
                        winreg.DeleteValue(key, name)
                    except OSError:
                        pass
        else:
            sh("systemctl", "--user", *(["set-environment", f"{name}={value}"] if value else ["unset-environment", name]))


def remove(m):
    if WINDOWS:
        sh("schtasks", "/end", "/tn", m.task), sh("schtasks", "/delete", "/f", "/tn", m.task)
        # What is left of it would read as a service a person disabled.
        definition = os.path.join(os.path.dirname(DEFINITION), m.task.split("\\")[-1] + ".xml")
        if os.path.exists(definition):
            os.remove(definition)
    elif MAC:
        m.bootout()
        until(lambda: m._print() is None, 10)
        sh("launchctl", "enable", m.target)
        if os.path.exists(m.file):
            os.remove(m.file)
    else:
        m._ctl("disable", "--now", m.unit)
        if os.path.exists(m.file):
            os.remove(m.file)
        shutil.rmtree(m.file + ".d", ignore_errors=True)
        m._ctl("daemon-reload"), m._ctl("reset-failed", m.unit)


def end_all():
    """Every rho of this proof."""
    if WINDOWS:
        for pid in [p[0] for p in TaskScheduler("rho").processes() if p[2] != "conhost.exe"]:
            kill(pid)
    else:
        for name in (BIN, OTHER_BIN):
            sh("pkill", "-9", "-f", name)


def clean():
    for m in (one, bridge, mcp):
        if m:
            remove(m)
    end_all()
    time.sleep(1)
    end_all()
    for path in (RHO_HOME, ELSEWHERE):
        for _ in range(20):
            shutil.rmtree(path, ignore_errors=True)
            if not os.path.exists(path):
                break
            time.sleep(.5)
        if os.path.exists(path):
            sys.exit("the last part's files are still in use")


def mcp_by_hand():
    """As docs/daemon.md has a person save it; the docs name no service for it on Windows, so it is started."""
    args = ["mcp", "serve", "--http", f"127.0.0.1:{MCP}"]
    if WINDOWS:
        quiet(BIN, *args)
    elif MAC:
        os.makedirs(os.path.dirname(mcp.file), exist_ok=True)
        with open(mcp.file, "wb") as file:
            plistlib.dump({"Label": M, "ProgramArguments": [BIN, *args], "EnvironmentVariables": {"PATH": PATHS, **KEPT},
                           "AbandonProcessGroup": True, "RunAtLoad": True, "KeepAlive": True,
                           "StandardErrorPath": os.path.join(LOGS, "rho-mcp.log")}, file)
        mcp.bootstrap()
    else:
        with open(mcp.file, "w") as file:
            kept = " ".join(f"{k}={v}" for k, v in KEPT.items())
            file.write(f"[Unit]\nDescription=rho MCP server\nAfter=network.target\n\n[Service]\nExecStart={BIN} {' '.join(args)}\nEnvironment=PATH=/usr/local/bin:/usr/bin:/bin {kept}\nKillMode=process\nRestart=always\nRestartSec=10\n\n[Install]\nWantedBy=default.target\n")
        mcp._ctl("daemon-reload"), mcp._ctl("enable", "--now", mcp.unit)


def ends_after(*steps):
    folder = os.path.join(STATE, "replaced-services")
    os.makedirs(folder, exist_ok=True)
    if not WINDOWS:
        os.chmod(folder, 0o700)
    with open(os.path.join(folder, "end-after"), "w", newline="\n") as file:
        file.write("".join(s + "\n" for s in steps))


box = {}


def runs_new(before):
    """The daemon started again since, onto the file now at BIN."""
    now = rho.status()
    return now and now["started_at"] > before and now


def begin(part, by_hand=False):
    section(f"PART {part}: the old release, setup's bridge and an MCP server by hand")
    clean()
    # From here on, all it starts knows its own rho home only.
    install(OLD, BIN), install(NEW, OTHER_BIN)
    os.makedirs(os.path.join(ELSEWHERE, "home")), os.makedirs(os.path.join(ELSEWHERE, "run"), mode=0o700)
    if part.startswith("notice"):
        # Set up as a person's is, so that the TUI opens on its transcript.
        os.makedirs(RHO_HOME)
        with open(os.path.join(RHO_HOME, "config.toml"), "w") as file:
            file.write('[model]\nprovider = "openai"\nmodel = "gpt-5.5"\nauth = "api-key"\n')
    if FLAVOR == "debug":
        # A release passes RHO_TEST_SERVICE to no daemon it starts.
        quiet(BIN, "daemon", "run")
    else:
        rho("daemon", "start")
    check("the daemon is up", until(rho.pid, 30)[0], rho("--version").stdout.strip())
    # An allowed host has loopback count as reached by others. Before setup's bridge is there: both rho homes are
    # this user's, so the other would take its service for its own.
    quiet(OTHER_BIN, "daemon", "run", env=other_env())
    until(lambda: other("daemon", "status").returncode == 0 or None, 30)
    done = other("daemon", "bridge", "setup", "--http", f"127.0.0.1:{OTHER}", "--allow-host", "laptop.example")
    check("the other machine listens", until(lambda: pid_on(OTHER), 30)[0], "" if done.returncode == 0 else done.stderr.strip()[-300:])
    other("machines", "rename", "laptop")
    done = rho("daemon", "bridge", "setup", "--http", f"127.0.0.1:{BRIDGE}")
    check("the old release sets its bridge up", done.returncode == 0, f"[{done.returncode}]", "" if done.returncode == 0 else done.stderr.strip()[-300:])
    phone = secret(rho, "daemon", "token", "rotate", "phone")
    box["mcp"] = secret(rho, "mcp", "token", "rotate", "host", "--scope", "read", "--workspace", HOME)
    mcp_by_hand()
    if by_hand:
        quiet(BIN, "daemon", "serve", "--http", f"127.0.0.1:{HAND}")
    check("all listen", until(lambda: pid_on(BRIDGE) and pid_on(MCP) and (not by_hand or pid_on(HAND)), 60)[0])
    box["phone"] = Stay(phone, BRIDGE)
    box["hand"] = Stay(phone, HAND) if by_hand else None
    check("a device gets in, and an MCP client", box["phone"].first is True and mcp_answers() is True, box["phone"].first, mcp_answers())
    offer = rho("machines", "link", "--json")
    try:
        string = next(v for v in json.loads(offer.stdout).values() if isinstance(v, str) and v.startswith("rho_pair_"))
        os.rename(DEFINITION, DEFINITION + ".hidden")
        done = other("machines", "link", string)
        os.rename(DEFINITION + ".hidden", DEFINITION)
        said_ = f"link failed [{done.returncode}]" if done.returncode else "linked"
    except (ValueError, StopIteration):
        said_ = f"no link string [{offer.returncode}]"
    linked_, took = online()
    check("another machine is linked, and online", linked_, said_, f"{took} s", linked())
    box["watch"] = {"bridge": Watch(BRIDGE), "mcp": Watch(MCP)}


def update():
    section("an update in place")
    before = (rho.status() or {}).get("started_at", 0)
    time.sleep(1.1)
    install(NEW, BIN)
    got, took = until(lambda: runs_new(before) and rho.service(), 60)
    if FLAVOR == "debug" and not got:
        # The old release started it without the name of its service.
        print("     the daemon has no service's name; started again by hand")
        rho("daemon", "stop"), quiet(BIN, "daemon", "run")
        got, took = until(lambda: rho.service(), 60)
    check("the daemon is the new rho, and may have a service", got == "off", got, f"{took} s")
    check("the device is back", box["phone"].back(), box["phone"].drops)


def wait_moved(want=None, limit=420):
    want = MOVED if want is None else want
    got, took = until(lambda: moves() == want or None, limit)
    check(f"reaches {want}", got, f"{took} s", moves())
    picture()
    return got


def all_moved():
    daemon = rho.pid()
    check("rho serves the bridge's address", daemon and pid_on(BRIDGE) == daemon, daemon)
    if WINDOWS:
        check("the MCP server started by hand goes on", pid_on(MCP) not in (None, daemon))
    else:
        check("and the MCP server's", pid_on(MCP) == daemon)
    check("in its own service", in_service(), one.shown())
    check("the old services are gone", not there(bridge) and not (mcp and there(mcp)))
    check("the device that stayed is back", box["phone"].back(), box["phone"].drops)
    check("the same MCP token works", mcp_answers() is True, mcp_answers())
    check("the linked machine is online", online()[0], linked())


def says_old():
    """What a person reads of them, by status and doctor."""
    want = dict(MOVED)
    if WINDOWS:
        want["rho mcp serve --http"] = "no known service started it"
    check("status --json says so", until(lambda: old() == want or None, 200)[0], old())
    lines = [line.strip() for line in rho("daemon", "status").stdout.splitlines()]
    print("     status:", [line for line in lines if line.startswith(("old service", "service", "network", "listen"))])


def off_says(serving, moved=True):
    """`service off` names just the servers of `serving` (name, port, bridge)."""
    done = rho.say("daemon", "service", "off")
    lines = done.stdout.strip().splitlines()
    names = sorted(f"{name} still accepts connections on 127.0.0.1:{port}" for name, port, _ in serving)
    shut = "service off; the daemon stopped listening on the network"
    open_ = any(is_bridge for *_, is_bridge in serving)
    first = ["service off"] if open_ else [shut] if moved else [shut, "service off"]
    check("it says who can still connect", done.returncode == 0 and lines and lines[0] in first and sorted(lines[1:]) == names, f"[{done.returncode}]", lines)


HAND_MCP = [("rho mcp serve --http", MCP, False)] if WINDOWS else []


def gaps(note):
    for watch in box["watch"].values():
        until(lambda: watch.down is None, 5)
    print(f"     {note}: addresses down", {name: watch.gaps for name, watch in box["watch"].items()}, "s, the device away", box["phone"].drops, "s", flush=True)


def stays_down(seconds):
    began = time.time()
    while time.time() - began < seconds:
        if rho.pid():
            return False
        time.sleep(1)
    return True


def stop_and_dial(ports):
    """A person's stop holds, though a device and a linked machine dial all the while."""
    done = rho.say("daemon", "stop")
    seen = {name: dict(box[name].refused) for name in ports}
    link = until(lambda: linked() not in (["online"],) or None, 30)[0]
    held = stays_down(100 if WINDOWS else 45)
    tried = {name: {k: v - seen[name].get(k, 0) for k, v in box[name].refused.items() if v - seen[name].get(k, 0)} for name in ports}
    check("rho stays stopped", done.returncode == 0 and held, "the device was refused", tried)
    check("while both dialed", all(tried.values()) and link, linked())
    done = rho.say("daemon", "start")
    check("a person starts it again, in its service", until(lambda: rho.pid() and in_service() or None, 75)[0], one.shown())
    check("the device is back", box["phone"].back(), box["phone"].drops)
    check("and the linked machine", online(120)[0], linked())


def again_at_login():
    """As close to a new login or a boot as this machine allows."""
    if WINDOWS:
        kill(rho.pid())
        one.at_login()
    elif MAC:
        one.at_login()
    elif SANDBOX:
        one.at_login()
    else:
        # The user's whole manager ends and starts anew, as at a boot with lingering on.
        print("     lingering:", sh("loginctl", "show-user", str(os.getuid()), "-p", "Linger").stdout.strip())
        done = sh("sudo", "systemctl", "restart", f"user@{os.getuid()}.service")
        print("     the user's manager started anew", f"[{done.returncode}]")
        shared_environment(FLAVOR == "debug")


def part_plain():
    begin("plain"), update(), wait_moved(), all_moved(), says_old(), gaps("the update and the move")
    section("a crash")
    before = rho.pid()
    kill(before)
    back, took = until(lambda: (lambda p: p and p != before and pid_on(BRIDGE) == p or None)(rho.pid()), 90)
    check("it is back and serves", back, f"{took} s")
    all_moved()
    section("a login")
    before = rho.pid()
    again_at_login()
    back, took = until(lambda: (lambda p: p and p != before and pid_on(BRIDGE) == p or None)(rho.pid()), 90)
    check("it serves again", back, f"{took} s")
    all_moved(), says_old()
    check("no old service came back", not there(bridge) and moves() == MOVED, moves())


def part_link():
    begin("link")


def part_stop():
    begin("stop", by_hand=True), update(), wait_moved()
    check("the bridge started by hand is left", until(lambda: (old() or {}).get("rho daemon serve --http") == "no known service started it" or None, 200)[0], old())
    section("a stop, while a device and a linked machine dial")
    stop_and_dial(["phone", "hand"])
    check("the bridge started by hand answered that rho was stopped", box["hand"].refused.get(503), box["hand"].refused)


def part_off():
    begin("off"), update(), wait_moved()
    section("service off after the move")
    off_says(HAND_MCP)
    check("the bridge's address closes", until(lambda: not pid_on(BRIDGE) or None, 10)[0])
    time.sleep(75 if WINDOWS else 15)
    check("no old service is back", not there(bridge) and not (mcp and there(mcp)) and not pid_on(BRIDGE) and (WINDOWS or not pid_on(MCP)))
    check("the device cannot connect", box["phone"].device.dial() is not True)
    if SANDBOX:
        outbound = sh("ss", "-tnpH", "state", "established", f"dport = :{OTHER}").stdout
        print("     connection to the linked machine's listener:", outbound.strip())
        check("an online link is outbound", linked() != ["online"] or f"pid={rho.pid()}," in outbound, linked())
    picture()


def part_offleft():
    begin("offleft", by_hand=True), update(), wait_moved()
    section("service off beside a bridge rho left alone")
    off_says([("rho daemon serve --http", HAND, True), *HAND_MCP])
    check("that bridge does serve", box["hand"].back() and pid_on(HAND))
    kill(pid_on(HAND))
    until(lambda: not pid_on(HAND) or None, 10)
    off_says(HAND_MCP, moved=False)


def part_offrace():
    begin("offrace"), update()
    section("service off as the first move begins")
    got, took = until(lambda: moves().get(B) or None, 420)
    done = rho("daemon", "service", "off")
    lines = done.stdout.strip().splitlines()
    print("     it said", lines, f"[{done.returncode}, {done.took} s]")
    time.sleep(15)
    picture()
    left = [(name, port) for name, m, port in ((B, bridge, BRIDGE), (M, mcp, MCP)) if m and alone(m, port)] + [(n, p) for n, p, _ in HAND_MCP]
    want = sorted(f"{name} still accepts connections on 127.0.0.1:{port}" for name, port in left)
    check("off, and it names each that serves", got and done.returncode == 0 and sorted(lines[1:]) == want and (lines[0] == "service off" or (B, BRIDGE) not in left), want)
    check("rho listens nowhere", rho.pid() not in (pid_on(BRIDGE), pid_on(MCP)))
    check("no move is left", moves() == {}, moves())


def part_offback():
    """`service off` in the middle of a move, with no daemon: it gives the address back, and says so."""
    # launchd starts it again at once the first time, which is over between two looks, and after 10 s the second.
    begin("offback"), ends_after(*["Stopped"] * (2 if MAC else 1)), update()
    if WINDOWS:
        # The task starts rho again within a minute.
        got, _ = until(lambda: moves().get(B) == "both" and not pid_on(BRIDGE) or None, 420)
        remove(one)
    elif MAC:
        ended = os.path.join(STATE, "replaced-services", "end-after")
        got, _ = until(lambda: moves().get(B) == "both" and os.path.getsize(ended) == 0 and not pid_on(BRIDGE) or None, 420)
        remove(one)
    else:
        # systemd starts it again after a second: it then waits for the lock that the move held.
        import fcntl
        got, _ = until(lambda: moves().get(B) == "both" or None, 420)
        with open(os.path.join(STATE, "replaced-services", "moves.lock"), "a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            remove(one)
    until(lambda: rho.pid() is None, 20)
    check("rho ended in the middle of the bridge's move", got and moves().get(B) == "both", moves())
    section("service off")
    others = HAND_MCP or [(M, MCP, False)]
    off_says([(B, BRIDGE, True), *others], moved=False)
    check("the bridge serves on its own", until(lambda: alone(bridge, BRIDGE), 60)[0], bridge.shown())
    check("no move is left", moves() == {}, moves())
    gaps("given back")


def part_busy():
    """The service manager fails for a while as rho turns its service on. macOS, where that was seen."""
    stubs, busy = os.path.join(LOGS, "stubs"), os.path.join(LOGS, "busy")
    os.makedirs(stubs, exist_ok=True)
    with open(os.path.join(stubs, "launchctl"), "w") as file:
        file.write(f'#!/bin/sh\nif [ -e "{busy}" ] && [ "$1" = bootstrap ]; then case "$*" in *{TEST}*) echo "Bootstrap failed: 5: Input/output error" >&2; exit 5;; esac; fi\nexec /bin/launchctl "$@"\n')
    os.chmod(os.path.join(stubs, "launchctl"), 0o755)
    path, os.environ["PATH"] = os.environ["PATH"], stubs + ":" + os.environ["PATH"]
    begin("busy")
    open(busy, "w").close()
    update()

    def failed():
        with open(os.path.join(RHO_HOME, "logs", "daemon.log"), encoding="utf-8") as log:
            return sum("could not change the rho service" in line for line in log)
    check("rho could not turn its service on", until(failed, 200)[0])
    check("both serve on their own", alone(bridge, BRIDGE) and alone(mcp, MCP) and box["phone"].back() and mcp_answers() is True)
    os.remove(busy)
    print("     the service manager works again; rho tries again within 10 minutes")
    wait_moved(limit=960), all_moved(), gaps("with the failure")
    os.environ["PATH"] = path


def part_remove():
    begin("remove"), update(), wait_moved()
    section("bridge remove after the move")
    rho.say("daemon", "bridge", "remove")
    check("only the bridge's address closes", until(lambda: not pid_on(BRIDGE) or None, 10)[0] and mcp_answers() is True)
    check("the bridge is forgotten", B not in moves() and not there(bridge), moves())


def part_back():
    begin("back"), update(), wait_moved(), all_moved()
    section("the old release again")
    before = (rho.status() or {}).get("started_at", 0)
    time.sleep(1.1)
    install(OLD, BIN)
    check("the daemon is the old rho", until(lambda: runs_new(before), 60)[0])
    check("the old bridge serves again", until(lambda: alone(bridge, BRIDGE), 90)[0])
    if mcp:
        check("and the MCP server", until(lambda: alone(mcp, MCP), 60)[0])
    picture()
    check("the device is back", box["phone"].back(60), box["phone"].drops)
    check("the same MCP token works", mcp_answers() is True, mcp_answers())
    check("the linked machine is online", online(120)[0], linked())
    check("nothing is left as moved", moves() == {}, moves())
    gaps("with the way back")
    section("and the new rho once more")
    install(NEW, BIN)
    wait_moved(), all_moved()


def broken(steps):
    begin(steps), ends_after(*steps.split(",")), update()
    if "," in steps:
        got, took = until(lambda: moves().get(B) == "failed" or None, 420)
        check("two starts cut short end in the old service", got, f"{took} s", moves())
        check("the bridge serves on its own", until(lambda: alone(bridge, BRIDGE), 60)[0])
        picture()
        check("the device is back", box["phone"].back(), box["phone"].drops)
        check("the linked machine is online", online(120)[0], linked())
    else:
        wait_moved(), all_moved()
    gaps(f"rho ended after {steps}")


def part_midlogin():
    """A move cut short as the machine goes down: both services start at the next login."""
    begin("midlogin"), ends_after("Recorded"), update()
    got, _ = until(lambda: moves().get(B) == "both" or None, 420)
    section("all goes down in the middle of a move, and a login")
    again_at_login()
    check("the bridge's address is served", got and until(lambda: pid_on(BRIDGE), 90)[0])
    restored = {**MOVED, B: "failed"}
    settled, _ = until(lambda: moves() in (MOVED, restored), 420)
    check("each address has an owner after login", settled, moves())
    picture()
    if moves() == restored:
        check("the old bridge serves again", alone(bridge, BRIDGE))
        check("the interruption is explained", "it ended twice" in (old() or {}).get(B, ""))
        check("the same device gets in", box["phone"].back())
        check("the machine stays linked", online(120)[0], linked())
        check("the MCP client gets in", mcp_answers() is True)
        if mcp:
            check("the daemon serves MCP", pid_on(MCP) == rho.pid() and not there(mcp))
    else:
        all_moved()
    gaps("with the login")


def screen(name, wants):
    """The first screen of a new TUI, in tmux, once it shows `wants`, and then its exit."""
    tmux = lambda *args: sh("tmux", "-u", "-L", "proof", *args)
    env = {**os.environ, "OPENAI_API_KEY": "sk-not-a-key", "TERM": "xterm-256color", "LANG": "C.UTF-8"}
    work = os.path.join(HOME, "project")
    os.makedirs(work, exist_ok=True)
    sh("tmux", "-u", "-L", "proof", "new-session", "-d", "-x", "104", "-y", "30", "-c", work, BIN, env=env)
    shown = lambda: tmux("capture-pane", "-p").stdout.rstrip()
    got, took = until(lambda: "Type a message" in shown() and all(want in " ".join(shown().split()) for want in wants) or None, 30)
    time.sleep(2)
    print(f"--- screen: {name}\n{shown()}\n--- end", flush=True)
    check(f"{name}: it shows {len(wants)} notices", got, f"{took} s")
    text = shown()
    tmux("kill-server")
    time.sleep(1)
    return text


ONE = "rho now runs as one service; addresses and pairings are unchanged"


def notices(by_hand, left):
    begin("notice", by_hand), update(), wait_moved()
    want = {**MOVED, **left}
    check("rho knows what became of them", until(lambda: old() == want or None, 200)[0], old())
    wants = [ONE, *(f"{name} still runs on its own: {why}" for name, why in left.items())]
    screen("the first TUI after the move", wants)
    text = screen("the next TUI", [])
    check("it says nothing of it again", ONE not in text and "still runs on its own" not in text)
    print(rho("daemon", "status").stdout)


def part_notice():
    notices(False, {})


def part_noticeleft():
    notices(True, {"rho daemon serve --http": "no known service started it"})


def run(part):
    try:
        globals()[f"part_{part}"]() if f"part_{part}" in globals() else broken(part)
    except Exception as error:
        import traceback
        # Its message could quote a command's output.
        check(f"{part} runs through", False, type(error).__name__, [f"{f.name}:{f.lineno}" for f in traceback.extract_tb(error.__traceback__)])
    failed = bool(bad)
    for watching in [box.get("phone"), box.get("hand"), *(box.get("watch") or {}).values()]:
        if watching:
            watching.on = False
    section("rho's log, warnings")
    print(warnings())
    print(f"RESULT {part}: {'FAILED: ' + '; '.join(bad) if failed else 'ok'}", flush=True)
    results[part] = not failed and results.get(part, True)
    bad.clear(), box.clear()


results = {}
print(one.kind, "|", FLAVOR, "build")
shared_environment(FLAVOR == "debug")
if not (WINDOWS or MAC or SANDBOX):
    sh("sudo", "loginctl", "enable-linger", str(os.getuid()))
for part in PARTS:
    run(part)
clean(), shared_environment(False)
print("\nALL OK" if all(results.values()) else f"\nFAILED: {[p for p, ok in results.items() if not ok]}")
sys.exit(not all(results.values()))
