use std::{ffi::OsStr, path::PathBuf, process::Output};

use rho_protocol::ClientEnvironment;
use serde::{de::DeserializeOwned, Deserialize};
use tokio::process::Command;

use super::{AdapterFailed, FailedAs, ReadError, RepoId, Site, ANSWER_MAX_BYTES};
use rho_host_process::supervised_command::{supervised_output_capped, CappedError, OutputCaps};
use rho_other_agents::executable::find_on;

fn variable<'a>(env: &'a ClientEnvironment, key: &str) -> Option<&'a OsStr> {
    env.iter()
        .find(|(name, _)| *name == key || (cfg!(windows) && name.eq_ignore_ascii_case(key)))
        .map(|(_, value)| OsStr::new(value))
}

pub(super) fn program(site: Site, env: &ClientEnvironment) -> Option<PathBuf> {
    find_on(site.program(), variable(env, "PATH"))
}

struct Cli {
    path: PathBuf,
    env: ClientEnvironment,
    site: Site,
}

impl Cli {
    async fn run(&self, args: &[&str]) -> Result<Output, ReadError> {
        let home = rho_other_agents::paths::home_dir_from_env(|name| {
            variable(&self.env, name).map(OsStr::to_owned)
        })
        .filter(|path| path.is_absolute())
        .ok_or_else(|| {
            ReadError::Failed("No home directory in the daemon login environment.".into())
        })?;
        let mut command = Command::new(&self.path);
        rho_host_process::child_env::apply_base(&mut command, /*rho_home*/ None, |name| {
            variable(&self.env, name).map(OsStr::to_owned)
        });
        command
            .current_dir(home)
            .kill_on_drop(true)
            .env("CAFE_NO_UPDATE_CHECK", "1")
            .env("NO_COLOR", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .args(args);
        // Keep CLI settings and network access, but not token or host overrides.
        for key in [
            "APPDATA",
            "LOCALAPPDATA",
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "DBUS_SESSION_BUS_ADDRESS",
            "HTTPS_PROXY",
            "https_proxy",
            "HTTP_PROXY",
            "http_proxy",
            "ALL_PROXY",
            "all_proxy",
            "NO_PROXY",
            "no_proxy",
            "SSL_CERT_FILE",
            "SSL_CERT_DIR",
        ] {
            if let Some(value) = variable(&self.env, key) {
                command.env(key, value);
            }
        }
        let caps = OutputCaps {
            stdout: ANSWER_MAX_BYTES,
            stderr_tail: ANSWER_MAX_BYTES,
        };
        supervised_output_capped(&mut command, Vec::new(), caps)
            .await
            .map_err(|error| match error {
                CappedError::TooLong => ReadError::Failed(format!(
                    "{} returned more than {ANSWER_MAX_BYTES} bytes.",
                    self.site.program()
                )),
                CappedError::Io(error) => {
                    ReadError::Failed(format!("Couldn't run {}: {error}", self.site.program()))
                }
            })
    }
}

#[derive(Deserialize)]
struct Login {
    name: String,
    url: String,
}

fn tea_login(site: Site, logins: Vec<Login>) -> Result<String, ReadError> {
    let origin = format!("https://{}", site.host());
    let mut matching = logins.iter().filter(|login| {
        login
            .url
            .trim_end_matches('/')
            .eq_ignore_ascii_case(&origin)
    });
    let login = matching.next().ok_or_else(|| site.signed_out())?;
    if login.name.trim().is_empty()
        || login.name.starts_with('-')
        || matching.next().is_some()
        || logins
            .iter()
            .filter(|other| other.name.eq_ignore_ascii_case(&login.name))
            .count()
            != 1
    {
        return Err(ReadError::Failed(format!(
            "Use `tea login list` to check for ambiguous logins for {}.",
            site.host()
        )));
    }
    Ok(login.name.clone())
}

pub(super) struct Api {
    cli: Cli,
    login: Option<String>,
}

impl Api {
    pub(super) async fn new(site: Site, env: ClientEnvironment) -> Result<Self, ReadError> {
        let path = program(site, &env).ok_or_else(|| {
            ReadError::Adapter(AdapterFailed {
                kind: FailedAs::NoProgram,
                message: format!(
                    "Install {} on the daemon machine. {}",
                    site.program(),
                    site.login_help()
                ),
            })
        })?;
        let cli = Cli { path, env, site };
        let login = match site {
            Site::GitCafe => None,
            Site::Gitea | Site::Codeberg => {
                let output = cli.run(&["login", "list", "--output", "json"]).await?;
                if !output.status.success() {
                    return Err(ReadError::Failed("Could not list tea accounts. Check `tea login list --output json` on the daemon machine.".into()));
                }
                let logins = serde_json::from_slice(&output.stdout).map_err(|_| site.invalid())?;
                Some(tea_login(site, logins)?)
            }
        };
        Ok(Self { cli, login })
    }

    pub(super) fn site(&self) -> Site {
        self.cli.site
    }

    pub(super) async fn account(&self) -> Result<String, ReadError> {
        #[derive(Deserialize)]
        struct Account {
            #[serde(alias = "handle")]
            login: String,
        }
        let path = if self.login.is_some() {
            "/user"
        } else {
            "/auth/principal"
        };
        self.fetch::<Account>(path)
            .await?
            .map(|a| a.login)
            .ok_or_else(|| self.site().signed_out())
    }

    pub(super) async fn get<T: DeserializeOwned>(
        &self,
        repo: &RepoId,
        suffix: &str,
    ) -> Result<Option<T>, ReadError> {
        let valid = |part: &str| {
            !matches!(part, "" | "." | "..")
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        };
        if repo.host != self.site().host() || !valid(&repo.owner) || !valid(&repo.name) {
            return Err(ReadError::Failed("Invalid forge repository.".into()));
        }
        self.fetch(&format!("/repos/{}/{}{suffix}", repo.owner, repo.name))
            .await
    }

    async fn fetch<T: DeserializeOwned>(&self, path: &str) -> Result<Option<T>, ReadError> {
        let site = self.site();
        let output = match &self.login {
            Some(name) => {
                self.cli
                    .run(&["api", "--login", name, "--method", "GET", "--include", path])
                    .await?
            }
            None => {
                self.cli
                    .run(&["api", path, "--host", "https://git.cafe/api", "--no-input"])
                    .await?
            }
        };
        let status = match &self.login {
            Some(_) if output.status.success() => tea_status(&output.stderr),
            Some(_) => None,
            None => match output.status.code() {
                Some(0) => Some(200),
                Some(3) => Some(401),
                Some(5) => Some(404),
                _ => None,
            },
        };
        match status {
            Some(200) => serde_json::from_slice(&output.stdout)
                .map(Some)
                .map_err(|_| site.invalid()),
            Some(404) => Ok(None),
            Some(401) => Err(site.signed_out()),
            Some(status) => Err(ReadError::Failed(format!(
                "{} returned HTTP {status}.",
                site.host()
            ))),
            None => Err(ReadError::Failed(format!(
                "{} API request failed. {}",
                site.program(),
                site.login_help()
            ))),
        }
    }
}

// tea api can exit successfully on HTTP errors. --include puts headers on stderr.
fn tea_status(headers: &[u8]) -> Option<u16> {
    let mut fields = std::str::from_utf8(headers)
        .ok()?
        .lines()
        .next()?
        .strip_prefix("HTTP/")?
        .split_ascii_whitespace();
    fields.next()?;
    fields.next()?.parse().ok()
}

#[cfg(test)]
#[path = "client_tests.rs"]
mod tests;
