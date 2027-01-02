//! Running rho on another machine over the person's own ssh, once, and why
//! it failed, as [`SshFailure`]: `rho machines link` puts it in words, and
//! the TUI's Machines page offers what fixes it.

use std::{
    ffi::OsStr,
    process::{Output, Stdio},
    time::{Duration, Instant},
};

use tokio::process::Command;

use super::host_key::{HostKeys, Refused};
use super::CONNECT_TIMEOUT;

/// The longest `ssh HOST rho machines link --json` runs.
//
// Tripwire, the sum of the waits it bounds and a fifth: ssh connects
// within CONNECT_TIMEOUT (10 s); sshd then gives a login at most its
// LoginGraceTime, 120 s by default, within which a password or host key
// prompt waits; rho there checks its executable within 10 s
// (`daemon::executable`), starts its daemon within 5 s (`daemon::spawn`),
// listens, waiting at most setup's PROBE_TIMEOUT (30 s) for its bridge,
// on a Mac reads its firewall in two reads of at most READ_TIMEOUT (5 s,
// `daemon_http::macos_firewall`), or on Windows in one of at most 10 s
// (`daemon_http::windows_firewall`), and mints a string in milliseconds.
// 185 s and a fifth is 222 s.
pub(super) const SSH_TIMEOUT: Duration = Duration::from_secs(222);

/// How a person installs Rho, as the docs say.
pub const INSTALL_COMMAND: &str = "curl -fsSL https://matthewyjiang.github.io/rho/install.sh | sh";

/// Who answers what ssh asks, such as for a password.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asks {
    /// The person, at the terminal the command runs in.
    Terminal,
    /// Nobody: ssh fails instead of asking, and takes only host keys that
    /// are in `known_hosts`.
    Nobody,
}

/// A host to run rho on, and the rho there, searched for unless named.
#[derive(Clone, Copy, Debug)]
pub struct Remote<'a> {
    pub host: &'a str,
    pub rho: Option<&'a str>,
    pub asks: Asks,
}

/// Why rho on another machine could not be run over ssh, or what it said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SshFailure {
    /// ssh could not be started here, as this says.
    NoSsh(String),
    /// It ran past its limit.
    TimedOut,
    /// ssh got no connection to the host, as it says.
    Unreachable(String),
    /// ssh took no host key, for this reason. Only with [`Asks::Nobody`].
    HostKey(Refused),
    /// The host took none of the person's ssh keys, as ssh says.
    KeyRejected(String),
    /// Any other failure of ssh's own, in its words.
    Ssh(String),
    /// No rho where one is searched for.
    RhoMissing,
    /// A rho that is there, or was named, did not start.
    RhoDidNotStart,
    /// The rho there does not know the command.
    RhoTooOld,
    /// The host runs Windows without a rho on its `PATH`.
    Windows,
    /// rho there refused, in its own words.
    Rho(String),
    /// What it printed is not what was asked for.
    Unreadable,
}

impl Remote<'_> {
    /// Runs `rho ARGS` there. Its output, once it succeeded, or whatever
    /// its exit status when `ends_well` takes the output. It runs at most
    /// `limit`.
    pub(super) async fn run(
        &self,
        args: &str,
        limit: Duration,
        ends_well: impl Fn(&Output) -> bool,
    ) -> Result<Output, SshFailure> {
        let started = Instant::now();
        let output = tokio::time::timeout(limit, async {
            // A native Windows ssh host may have rho but no POSIX shell.
            let output = self.ssh(&self.command(args)).output().await?;
            if self.rho.is_none() && output.status.code() == Some(127) && output.stdout.is_empty()
            {
                self.ssh(&find_rho(args)).output().await
            } else {
                Ok(output)
            }
        })
        .await
        .map_err(|_| {
            tracing::warn!(target: "rho_coding_agent::app::machines_cli::ssh", host = %self.host, limit = ?limit, waited = ?started.elapsed(), "timed out running rho over ssh");
            SshFailure::TimedOut
        })?
        .map_err(|error| SshFailure::NoSsh(match error.kind() {
            std::io::ErrorKind::NotFound => "no `ssh` on this machine's PATH".to_owned(),
            _ => format!("could not run ssh: {error}"),
        }))?;
        if output.status.success() || ends_well(&output) {
            return Ok(output);
        }
        let (failure, host_key_refused) = classify(&output);
        if self.asks == Asks::Nobody && host_key_refused {
            return Err(SshFailure::HostKey(match HostKeys::of_this_user() {
                Some(keys) => keys.examine(self.host).await,
                None => Refused::Unverified,
            }));
        }
        Err(failure)
    }

    /// `rho ARGS` as the host's shell runs it: the path is quoted except
    /// for a leading `~/`, expanded there.
    pub(super) fn command(&self, args: &str) -> String {
        let rho = self.rho.unwrap_or("rho");
        let program = match rho.strip_prefix("~/") {
            Some(under) => format!("~/{}", shell_words::quote(under)),
            None => shell_words::quote(rho).into_owned(),
        };
        format!("{program} {args}")
    }

    fn ssh(&self, command: &str) -> Command {
        let mut ssh = match self.asks {
            Asks::Terminal => {
                let mut ssh = Command::new("ssh");
                // A password or host key prompt reads the terminal, not stdin.
                ssh.stdin(Stdio::null()).kill_on_drop(true);
                ssh.arg("-o").arg(connect_timeout());
                ssh
            }
            Asks::Nobody => {
                let mut ssh = batch(OsStr::new("ssh"));
                ssh.args(["-o", "StrictHostKeyChecking=yes"]);
                ssh
            }
        };
        ssh.arg("--").arg(self.host).arg(command);
        ssh
    }
}

impl SshFailure {
    /// It in words, for `rho machines link`: what failed on `remote`, and
    /// what to do. `args` are those rho was run with.
    pub fn said(&self, remote: &Remote<'_>, args: &str) -> String {
        let host = remote.host;
        match self {
            Self::NoSsh(why) => why.clone(),
            Self::TimedOut => format!(
                "ssh to {host} didn't finish; check that you can log in and run `{}` there",
                remote.command(args)
            ),
            // As ssh says once its ConnectTimeout passed, connecting or in
            // the banner exchange.
            Self::Unreachable(said) if said.contains("timed out") => {
                format!("can't reach {host}; check that it's awake and online")
            }
            Self::Unreachable(said) | Self::KeyRejected(said) | Self::Ssh(said) => {
                format!("ssh to {host} failed: {said}")
            }
            Self::HostKey(_) => format!("ssh to {host} failed: Host key verification failed."),
            Self::RhoMissing => format!("couldn't find Rho on {host}; pass --rho /path/to/rho or, if Rho isn't installed, run `{INSTALL_COMMAND}` there"),
            Self::RhoDidNotStart => match remote.rho {
                Some(path) => format!("could not run `{path}` on {host}; check the path or omit --rho to search for Rho"),
                None => format!("could not start Rho on {host}; check `rho --version` there or pass --rho /path/to/rho"),
            },
            Self::RhoTooOld => {
                format!("Rho on {host} is too old to link machines; run `rho update` there")
            }
            Self::Windows => format!("couldn't find Rho on {host}, which runs Windows; install Rho there, or link the two with a link code"),
            Self::Rho(said) => format!("on {host}: {said}"),
            Self::Unreadable => format!(
                "could not read the link code from {host}; check that `{}` prints only the code and its expiry",
                remote.command(args)
            ),
        }
    }
}

/// Why `output`, of rho run over ssh, is a failure, and whether that is
/// ssh refusing the host's key.
//
// ssh exits 255 for each of its own failures, so its last line, which it
// writes in English whatever the locale, tells them apart. That only
// picks what is said and offered: whether a key may be trusted is
// `host_key`'s to find out.
fn classify(output: &Output) -> (SshFailure, bool) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let said = stderr
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .unwrap_or_default();
    let failure = match output.status.code() {
        // A remote shell exits 127 for a command it cannot find.
        Some(127) if said == NOT_FOUND => SshFailure::RhoMissing,
        Some(127) => SshFailure::RhoDidNotStart,
        Some(255) => {
            let unreachable = [
                "timed out",
                "Connection refused",
                "No route to host",
                "Network is unreachable",
                "Host is down",
                "Could not resolve hostname",
            ];
            let said = said.to_owned();
            if said == "Host key verification failed." {
                return (SshFailure::Ssh(said), true);
            } else if unreachable.iter().any(|why| said.contains(why)) {
                SshFailure::Unreachable(said)
            } else if said.contains(": Permission denied (") {
                SshFailure::KeyRejected(said)
            } else {
                SshFailure::Ssh(said)
            }
        }
        // How clap refuses a command or an option it does not know, after
        // whatever the shell there warned of.
        Some(2) if stderr.lines().any(|line| line.starts_with("error: ")) => SshFailure::RhoTooOld,
        // cmd.exe's and PowerShell's words for a program they can't find.
        _ if stderr.contains("is not recognized as") => SshFailure::Windows,
        _ => SshFailure::Rho(said.strip_prefix("Error: ").unwrap_or(said).to_owned()),
    };
    (failure, false)
}

fn connect_timeout() -> String {
    format!("ConnectTimeout={}", CONNECT_TIMEOUT.as_secs())
}

/// `program`, `ssh` or one of its tools, with nothing to ask a person
/// with: no terminal, no askpass program, and no display for one.
pub(super) fn without_prompts(program: &OsStr) -> Command {
    let mut command = Command::new(program);
    command
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .env("SSH_ASKPASS_REQUIRE", "never");
    // An ssh before 8.4 ignores the above, and asks where a display is set.
    for name in ["SSH_ASKPASS", "DISPLAY", "WAYLAND_DISPLAY"] {
        command.env_remove(name);
    }
    // A jump host's ssh takes none of the options here, but this too.
    #[cfg(unix)]
    rho_tools::process_session::start_new_session(command.as_std_mut());
    #[cfg(windows)]
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    command
}

/// `program`, an ssh about to connect, failing where it would ask.
pub(super) fn batch(program: &OsStr) -> Command {
    let mut command = without_prompts(program);
    command.arg("-T").arg("-o").arg(connect_timeout());
    for option in [
        "BatchMode=yes",
        // Else ssh adds the host's other keys to known_hosts by itself.
        "UpdateHostKeys=no",
        // A connection that broke without a word ends within 45 s (three
        // unanswered), rather than at the command's own limit.
        "ServerAliveInterval=15",
        // No banner, whose text is the host's, among what ssh says.
        "LogLevel=ERROR",
    ] {
        command.args(["-o", option]);
    }
    command
}

/// What [`find_rho`] says when it finds none.
const NOT_FOUND: &str = "rho not found";

/// Runs `rho ARGS` from where installers put it. It doesn't run another
/// copy when a program on PATH itself returned 127, and reports a search
/// miss separately from a failure running a found copy. `args` holds no
/// quotes.
pub(super) fn find_rho(args: &str) -> String {
    debug_assert!(!args.contains(['\'', '"']));
    format!(
        r#"sh -c 'if command -v rho >/dev/null 2>&1; then exit 127; fi
for dir in "$HOME/.local/bin" "${{MISE_DATA_DIR:-${{XDG_DATA_HOME:-$HOME/.local/share}}/mise}}/shims"; do
  if [ -f "$dir/rho" ] && [ -x "$dir/rho" ]; then exec "$dir/rho" {args}; fi
done
echo "{NOT_FOUND}" >&2
exit 127'"#
    )
}

#[cfg(all(test, unix))]
#[path = "ssh_tests.rs"]
mod tests;
