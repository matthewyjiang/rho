"""A real service manager on a throwaway machine, for the proofs of PR 3 and PR 4.

Refuses to run anywhere but on a machine GitHub hosts, or in the bwrap sandbox of evidence/pr3/nest.sh.
The logs are public: nothing here prints an environment, a service file (it holds one) or a token.
"""
import json, os, re, shutil, subprocess, sys, time

HOSTED = os.environ.get("GITHUB_ACTIONS") == "true" and os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted"
SANDBOX = os.path.exists("/rho.bin") and not os.path.exists("/home/mjiang/.ssh")
if not (HOSTED or SANDBOX):
    sys.exit("runs only on a throwaway machine")

WINDOWS, MAC = os.name == "nt", sys.platform == "darwin"
HOME = os.path.expanduser("~")
RHO_HOME = os.path.join(HOME, ".rho")
STATE = os.path.join(RHO_HOME, "daemon")
EXE = ".exe" if WINDOWS else ""
if WINDOWS:
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")

bad = []


def check(name, ok, *info):
    print(("ok   " if ok else "FAIL ") + name, *info, flush=True)
    if not ok:
        bad.append(name)
    return ok


def section(title):
    print(f"\n== {title}", flush=True)


def sh(*args, timeout=90, env=None):
    began = time.time()
    # Files, not pipes: a daemon it starts may keep a pipe open.
    import tempfile
    with tempfile.TemporaryFile() as out, tempfile.TemporaryFile() as err:
        done = subprocess.run(args, stdin=subprocess.DEVNULL, stdout=out, stderr=err, timeout=timeout, env=env)
        out.seek(0), err.seek(0)
        done.stdout, done.stderr = (f.read().decode("utf-8", "replace") for f in (out, err))
    done.took = round(time.time() - began, 2)
    return done


def said(done):
    text = " | ".join((done.stdout + done.stderr).strip().splitlines())
    return f"{text} [{done.returncode}, {done.took} s]"


def until(found, limit):
    """What `found` returns once it is true, and how long that took."""
    began = time.time()
    while time.time() - began < limit:
        value = found()
        if value:
            return value, round(time.time() - began, 2)
        time.sleep(0.05)
    return None, round(time.time() - began, 2)


class Rho:
    """The rho at `path`, on this user's normal rho home."""

    def __init__(self, path):
        self.path = path

    def __call__(self, *args, timeout=90):
        return sh(self.path, *args, timeout=timeout)

    def say(self, *args):
        done = self(*args)
        print("$ rho", *args, "->", said(done), flush=True)
        return done

    def status(self):
        done = self("daemon", "status", "--json")
        return json.loads(done.stdout) if done.returncode == 0 else None

    def pid(self):
        return (self.status() or {}).get("pid")

    def service(self):
        return ((self.status() or {}).get("service") or {}).get("state")


class Systemd:
    kind = "systemd"
    back_after_crash, repeats = 5, 1

    def __init__(self, name):
        self.unit = f"{name}.service"
        self.file = os.path.join(HOME, ".config/systemd/user", self.unit)

    def _ctl(self, *args):
        return sh("systemctl", "--user", *args)

    def main(self):
        """The pid of the service's process, whether it runs the daemon or waits."""
        return int(self._ctl("show", self.unit, "-p", "MainPID", "--value").stdout.strip() or 0) or None

    def shown(self):
        return " ".join(self._ctl("show", self.unit, "-p", "LoadState,ActiveState,SubState,NRestarts").stdout.split())

    def at_login(self):
        self._ctl("stop", self.unit)
        return self._ctl("start", self.unit)

    def disable(self):
        return self._ctl("disable", self.unit)


class Launchd:
    kind = "launchd"
    # launchd starts an agent at most every 10 s by default.
    back_after_crash, repeats = 20, 1

    def __init__(self, name):
        self.label = name
        self.domain = f"gui/{os.getuid()}"
        self.target = f"{self.domain}/{name}"
        self.file = os.path.join(HOME, "Library/LaunchAgents", f"{name}.plist")

    def _print(self):
        # It also prints the agent's environment: only ever look for single lines.
        done = sh("launchctl", "print", self.target)
        return done.stdout if done.returncode == 0 else None

    def main(self):
        found = re.search(r"^\s*pid = (\d+)", self._print() or "", re.M)
        return int(found[1]) if found else None

    def shown(self):
        text = self._print()
        if text is None:
            return "not loaded"
        return ", ".join(line.strip() for line in text.splitlines()
                         if re.match(r"\s*(state|pid|runs|last exit code|spawn type|minimum runtime) =", line))

    def bootout(self):
        return sh("launchctl", "bootout", self.target)

    def bootstrap(self):
        return sh("launchctl", "bootstrap", self.domain, self.file)

    def at_login(self):
        """What a login does: load the agent from its file, with nothing of it loaded."""
        self.bootout()
        until(lambda: self._print() is None, 10)
        return self.bootstrap()

    def disable(self):
        return sh("launchctl", "disable", self.target)


class TaskScheduler:
    kind = "Task Scheduler"
    # The task starts its program again every minute.
    back_after_crash, repeats = 80, 60

    def __init__(self, name):
        self.task = f"\\rho\\{name}"
        self.file = None

    def _status(self):
        done = sh("schtasks", "/query", "/tn", self.task, "/fo", "csv", "/nh")
        if done.returncode:
            return "not registered"
        return done.stdout.strip().splitlines()[0].strip().strip('"').split('","')[-1]

    def processes(self):
        """rho's and conhost's: (pid, parent, name, command line)."""
        query = ("Get-CimInstance Win32_Process -Filter \"Name like 'rho%' or Name='conhost.exe'\" | "
                 "Select-Object ProcessId,ParentProcessId,Name,CommandLine | ConvertTo-Json -Compress")
        found = json.loads(sh("powershell", "-NoProfile", "-Command", query).stdout or "[]")
        found = [found] if isinstance(found, dict) else found
        return [(p["ProcessId"], p["ParentProcessId"], p["Name"], p["CommandLine"] or "") for p in found]

    def main(self):
        """The one `rho daemon run` while the task runs. It says nothing where two run."""
        if self._status() != "Running":
            return None
        daemons = [p[0] for p in self.processes() if p[2] != "conhost.exe" and " daemon" in p[3] and "run" in p[3]]
        return daemons[0] if len(daemons) == 1 else None

    def shown(self):
        return f"{self._status()}; " + ", ".join(
            f"{name} {pid}<{parent}" + (" --headless" if "--headless" in line else "")
            for pid, parent, name, line in self.processes() if name != "conhost.exe" or "--headless" in line)

    def at_login(self):
        return sh("schtasks", "/run", "/tn", self.task)

    def disable(self):
        return sh("schtasks", "/change", "/tn", self.task, "/disable")


def manager(name=None):
    if WINDOWS:
        return TaskScheduler(name or "rho")
    if MAC:
        return Launchd(name or "dev.rho")
    return Systemd(name or "rho")


def kill(pid):
    if WINDOWS:
        return sh("taskkill", "/f", "/pid", str(pid)).returncode == 0
    os.kill(pid, 9)
    return True


def install(source, target):
    """Puts the program at `target`, as an update does: the running file moves away or is replaced."""
    os.makedirs(os.path.dirname(target), exist_ok=True)
    shutil.copy2(source, target + ".new")
    # Another file to the daemon also where the content is the same.
    os.utime(target + ".new")
    if WINDOWS and os.path.exists(target):
        # As `rho update` names it.
        os.replace(target, f"{target.removesuffix('.exe')}.old-{time.time_ns()}-{os.getpid()}.exe")
    os.replace(target + ".new", target)


def warnings(limit=60):
    """The daemon's log, warnings only."""
    try:
        lines = open(os.path.join(RHO_HOME, "logs", "daemon.log"), encoding="utf-8", errors="replace").readlines()
    except FileNotFoundError:
        return "no log"
    return "".join(line for line in lines if " WARN " in line or "ERROR" in line or "making way" in line or "rho service" in line)[-limit * 200:]


def finish():
    section("rho's log, warnings")
    print(warnings())
    print(f"\n{'FAILED: ' + '; '.join(bad) if bad else 'ALL OK'}")
    sys.exit(bool(bad))
