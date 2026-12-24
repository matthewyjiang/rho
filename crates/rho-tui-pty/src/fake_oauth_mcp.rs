//! A fake MCP server that is its own OAuth authorization server, for the
//! sign-in tests of rho's daemon and TUI: `fixtures/oauth_mcp.py`, run with
//! `python3` on loopback.

use std::{
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

use anyhow::{ensure, Context, Result};
use serde_json::Value;

const SCRIPT: &str = include_str!("../fixtures/oauth_mcp.py");

/// The running fake, stopped when dropped.
pub struct FakeOAuthMcp {
    child: Child,
    records: PathBuf,
    url: String,
}

impl FakeOAuthMcp {
    /// Starts it, with its script and its records under `root`.
    pub fn start(root: &Path) -> Result<Self> {
        let (script, records) = (root.join("oauth_mcp.py"), root.join("oauth_mcp.jsonl"));
        fs::write(&script, SCRIPT).context("write the fake OAuth MCP server")?;
        let mut child = Command::new("python3")
            .arg(&script)
            .arg(&records)
            .stdout(Stdio::piped())
            .spawn()
            .context("start the fake OAuth MCP server")?;
        let mut port = String::new();
        let stdout = child.stdout.take().context("the fake's output")?;
        BufReader::new(stdout).read_line(&mut port)?;
        // Dropping `child` would leave it running.
        let fake = Self {
            child,
            records,
            url: format!("http://127.0.0.1:{}/mcp", port.trim()),
        };
        ensure!(
            !port.trim().is_empty(),
            "the fake OAuth MCP server did not start"
        );
        Ok(fake)
    }

    /// Its MCP endpoint.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Which steps of a sign-in it saw, in order: `register` and
    /// `authorize`.
    pub fn kinds(&self) -> Result<Vec<String>> {
        self.records()?
            .iter()
            .map(|record| {
                record["kind"]
                    .as_str()
                    .map(str::to_owned)
                    .with_context(|| format!("a record without its kind: {record}"))
            })
            .collect()
    }

    /// What it recorded of `kind`, in order: a registration's body, or an
    /// authorization request's query.
    pub fn recorded(&self, kind: &str) -> Result<Vec<Value>> {
        Ok(self
            .records()?
            .into_iter()
            .filter(|record| record["kind"] == kind)
            .map(|record| record["value"].clone())
            .collect())
    }

    /// Each record, as `{"kind": ..., "value": ...}`.
    fn records(&self) -> Result<Vec<Value>> {
        fs::read_to_string(&self.records)
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).with_context(|| format!("a record: {line}")))
            .collect()
    }
}

impl Drop for FakeOAuthMcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
