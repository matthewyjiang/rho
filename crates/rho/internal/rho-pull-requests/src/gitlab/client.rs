//! Transport for glab API calls. Never follow a URL supplied by a response.
use super::super::script::call::ANSWER_MAX_BYTES;
use super::{ReadError, GITLAB};
use rho_host_process::supervised_command::{supervised_output_capped, CappedError, OutputCaps};
use rho_other_agents::executable::find_on;
use rho_protocol::ClientEnvironment;
use serde::de::DeserializeOwned;
use std::{ffi::OsStr, path::PathBuf};
use tokio::process::Command;

pub(super) struct Page<T> {
    pub(super) rows: Vec<T>,
    pub(super) next: Option<u32>,
    pub(super) bytes: usize,
}

pub(super) struct GitLab {
    program: PathBuf,
    environment: ClientEnvironment,
}

fn variable<'a>(env: &'a ClientEnvironment, key: &str) -> Option<&'a OsStr> {
    env.iter()
        .find(|(name, _)| *name == key || (cfg!(windows) && name.eq_ignore_ascii_case(key)))
        .map(|(_, value)| OsStr::new(value))
}

pub(super) fn program(env: &ClientEnvironment) -> Option<PathBuf> {
    find_on("glab", variable(env, "PATH"))
}

impl GitLab {
    pub(super) fn new(environment: ClientEnvironment) -> Result<Self, ReadError> {
        let program = program(&environment).ok_or_else(|| {
            ReadError::NotInstalled("Install glab on the daemon machine and run `glab auth login --hostname gitlab.com`.".into())
        })?;
        Ok(Self {
            program,
            environment,
        })
    }

    async fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> Result<Option<Response>, ReadError> {
        let home = rho_other_agents::paths::home_dir_from_env(|name| {
            variable(&self.environment, name).map(OsStr::to_owned)
        })
        .filter(|path| path.is_absolute())
        .ok_or_else(|| {
            ReadError::Failed("No home directory in the daemon login environment.".into())
        })?;
        let mut command = Command::new(&self.program);
        command
            .env_clear()
            .envs(self.environment.iter())
            .current_dir(home)
            .kill_on_drop(true)
            .env("NO_COLOR", "1")
            .env("GLAB_CHECK_UPDATE", "false")
            .env("GIT_TERMINAL_PROMPT", "0")
            .args([
                "api",
                path,
                "--hostname",
                GITLAB,
                "--method",
                method,
                "--include",
            ]);
        let input = match body {
            Some(value) => {
                command.args(["--input", "-"]);
                value.to_string().into_bytes()
            }
            None => Vec::new(),
        };
        let caps = OutputCaps {
            stdout: ANSWER_MAX_BYTES,
            stderr_tail: 0,
        };
        let output = supervised_output_capped(&mut command, input, caps)
            .await
            .map_err(|error| match error {
                CappedError::TooLong => ReadError::Failed(format!(
                    "The GitLab response exceeded {ANSWER_MAX_BYTES} bytes."
                )),
                CappedError::Io(error) => ReadError::Failed(format!("Couldn't run glab: {error}")),
            })?;
        response(output.stdout, output.status.success())
    }

    pub(super) async fn get<T: DeserializeOwned>(
        &self,
        path: &str,
    ) -> Result<Option<T>, ReadError> {
        self.request("GET", path, None)
            .await?
            .map(|response| response.json())
            .transpose()
    }

    pub(super) async fn get_page<T: DeserializeOwned>(
        &self,
        path: &str,
    ) -> Result<Option<Page<T>>, ReadError> {
        self.request("GET", path, None)
            .await?
            .map(|response| {
                Ok(Page {
                    rows: response.json()?,
                    next: response.next,
                    bytes: response.body.len(),
                })
            })
            .transpose()
    }

    pub(super) async fn post<T: DeserializeOwned>(
        &self,
        path: &str,
        body: serde_json::Value,
    ) -> Result<T, ReadError> {
        self.write("POST", path, body).await
    }

    pub(super) async fn put<T: DeserializeOwned>(
        &self,
        path: &str,
        body: serde_json::Value,
    ) -> Result<T, ReadError> {
        self.write("PUT", path, body).await
    }

    async fn write<T: DeserializeOwned>(
        &self,
        method: &str,
        path: &str,
        body: serde_json::Value,
    ) -> Result<T, ReadError> {
        self.request(method, path, Some(body))
            .await?
            .ok_or_else(|| ReadError::Failed("GitLab could not find the merge request.".into()))?
            .json()
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Response {
    body: Vec<u8>,
    next: Option<u32>,
}

impl Response {
    fn json<T: DeserializeOwned>(&self) -> Result<T, ReadError> {
        serde_json::from_slice(&self.body)
            .map_err(|_| ReadError::Failed("Unexpected GitLab API response.".into()))
    }
}

// Only the HTTP status is safe to surface: both headers and errors can contain secrets.
fn response(mut bytes: Vec<u8>, success: bool) -> Result<Option<Response>, ReadError> {
    let first = bytes.split(|b| *b == b'\n').next().unwrap_or_default();
    let status = std::str::from_utf8(first)
        .ok()
        .filter(|line| line.starts_with("HTTP/"))
        .and_then(|line| line.split_ascii_whitespace().nth(1)?.parse::<u16>().ok());
    match status {
        Some(404) => return Ok(None),
        Some(401) => {
            return Err(ReadError::SignedOut(
                "Run `glab auth login --hostname gitlab.com` on the daemon machine.".into(),
            ))
        }
        Some(200..=299) if success => {}
        Some(code) => {
            return Err(ReadError::Failed(format!(
                "GitLab API request failed (HTTP {code})."
            )))
        }
        None => {
            return Err(ReadError::Failed(
                "No HTTP status from glab. Check `glab auth status --hostname gitlab.com`.".into(),
            ))
        }
    }
    let mut end = 0;
    let mut next = None;
    for line in bytes.split_inclusive(|byte| *byte == b'\n') {
        end += line.len();
        if line == b"\n" || line == b"\r\n" {
            return Ok(Some(Response {
                body: bytes.split_off(end),
                next,
            }));
        }
        if let Some((name, value)) = std::str::from_utf8(line)
            .ok()
            .and_then(|line| line.split_once(':'))
        {
            if name.eq_ignore_ascii_case("x-next-page") && !value.trim().is_empty() {
                next = Some(
                    value
                        .trim()
                        .parse()
                        .map_err(|_| ReadError::Failed("Invalid GitLab next page.".into()))?,
                );
            }
        }
    }
    Err(ReadError::Failed(
        "Incomplete glab response headers.".into(),
    ))
}

#[cfg(test)]
#[path = "client_tests.rs"]
mod tests;
