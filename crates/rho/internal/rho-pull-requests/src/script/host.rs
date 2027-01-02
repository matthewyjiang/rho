//! [`HostScript`]: a `.star` file that connects a forge, with a function for
//! each verb. It runs the forge's own CLI, which keeps the sign-in.

use std::{path::PathBuf, sync::Arc};

use anyhow::{bail, ensure, Context as _};
use futures_util::FutureExt as _;
use rho_protocol::forge_adapter::{read_description, PROTOCOL};
use rho_script::{
    declaration::{data, fields, functions},
    AstModule, End, EngineLimits, Question, Script, Unanswered,
};
use serde::Serialize;
use serde_json::{json, Value as Json};
use tokio::process::Command;

use super::{
    answer::Offers,
    call::{CallFailed, FailedAs, Ready, Verb, ANSWER_MAX_BYTES, CALL_DEADLINE},
};
use crate::{
    forges::{ForgeHost, ForgeProgram},
    model::PrId,
    GITHUB,
};
use rho_host_process::supervised_command::{supervised_output_capped, CappedError, OutputCaps};
use rho_other_agents::{ambient::Ambient, executable::find_on};

/// The scripts that ship with rho, by name.
pub const BUILT_IN: [(&str, &str); 2] = [
    ("gitcafe", include_str!("../../scripts/gitcafe.star")),
    ("gitea", include_str!("../../scripts/gitea.star")),
];

/// Room for the longest answer as text and as values. Two real pages of 50
/// pull requests, 1.8 MB each (codeberg.org, 2027-01-01), took under 8 MiB.
const HEAP_MAX_BYTES: usize = 4 * ANSWER_MAX_BYTES;

/// What a forge's CLI gets besides the base variables: where it keeps its
/// settings and how it reaches the network. One that overrides its token or
/// host isn't here, so only the saved sign-in counts.
const CLI_VARIABLES: [&str; 15] = [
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
];

/// One host of a script.
pub struct HostScript {
    pub host: String,
    /// The programs it may run.
    runs: Vec<String>,
    /// The first of them, which it can't do without.
    pub(super) program: ForgeProgram,
    /// What an adapter's `describe` prints.
    description: Json,
    pub(super) offers: Arc<Offers>,
    /// The path of a pull request's page, such as
    /// `/{owner}/{repo}/pulls/{number}`.
    page: Option<String>,
    /// Or why the file's own statements failed, which each question tells.
    script: Result<Arc<Script>, String>,
}

/// One host as a file declares it.
struct Declared {
    host: String,
    description: Json,
    offers: Arc<Offers>,
    page: Option<String>,
}

/// The file of an extension that is on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptFile {
    pub name: String,
    pub source: String,
    pub origin: ScriptOrigin,
}

/// Whose a script is. A person's own goes before one that ships with rho.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScriptOrigin {
    BuiltIn,
    Own,
}

/// The built-in scripts, all on.
pub(crate) fn built_in() -> Vec<ScriptFile> {
    BUILT_IN
        .iter()
        .map(|(name, source)| ScriptFile {
            name: (*name).to_owned(),
            source: (*source).to_owned(),
            origin: ScriptOrigin::BuiltIn,
        })
        .collect()
}

/// The hosts `ast` connects, if its declaration is right. Runs nothing.
pub fn declared_hosts(ast: &AstModule) -> anyhow::Result<Vec<String>> {
    let (_, hosts) = declared(ast)?;
    Ok(hosts.into_iter().map(|declared| declared.host).collect())
}

impl HostScript {
    /// Every host `source` connects, in the file called `name`.
    pub fn read(name: &str, source: &str) -> anyhow::Result<Vec<Arc<Self>>> {
        let ast = rho_script::parse(name, source.to_owned())?;
        let (runs, hosts) = declared(&ast)?;
        let program = ForgeProgram::try_from(runs[0].clone()).map_err(anyhow::Error::msg)?;
        let script = Script::load(ast)
            .map(Arc::new)
            .map_err(|error| format!("{error:#}"));
        Ok(hosts
            .into_iter()
            .map(|declared| {
                Arc::new(Self {
                    host: declared.host,
                    runs: runs.clone(),
                    program: program.clone(),
                    description: declared.description,
                    offers: declared.offers,
                    page: declared.page,
                    script: script.clone(),
                })
            })
            .collect())
    }

    /// The URL of `pr`'s page, when the script says how it looks.
    pub(super) fn page(&self, pr: &PrId) -> Option<String> {
        let path = self
            .page
            .as_ref()?
            .replace("{number}", &pr.number.to_string())
            .replace("{owner}", &pr.repo.owner)
            .replace("{repo}", &pr.repo.name);
        Some(format!("https://{}{path}", self.host))
    }

    /// Asks the function for `verb`, and gives the JSON it returns.
    pub(super) async fn answer(
        &self,
        ready: &Ready<'_>,
        verb: Verb,
        request: &impl Serialize,
    ) -> Result<Vec<u8>, CallFailed> {
        if verb == Verb::Describe {
            return Ok(self.description.to_string().into_bytes());
        }
        let script = self
            .script
            .as_ref()
            .map_err(|error| CallFailed::bad_answer(verb, error))?;
        let input =
            serde_json::to_value(request).map_err(|error| CallFailed::bad_answer(verb, error))?;
        let cli = Arc::new(Cli {
            runs: self.runs.clone(),
            home: ready.home.clone(),
            environment: ready.environment.clone(),
        });
        let question = Question {
            function: verb.word(),
            input,
            limits: EngineLimits {
                max_heap_bytes: HEAP_MAX_BYTES,
                ..EngineLimits::default()
            },
            deadline: CALL_DEADLINE,
            runner: Arc::new(move |argv| Arc::clone(&cli).run(argv).boxed()),
        };
        match Arc::clone(script).ask(question).await {
            Ok(answer) => Ok(answer.into_bytes()),
            Err(Unanswered::Said(end, message)) => Err(CallFailed::new(
                match end {
                    End::SignedOut => FailedAs::SignedOut,
                    End::NotFound => FailedAs::NotFound,
                    End::Failed => FailedAs::Failed,
                },
                message,
            )),
            Err(Unanswered::TimedOut) => Err(CallFailed::timed_out(verb)),
            Err(Unanswered::Broken(error)) => Err(error
                .downcast()
                .unwrap_or_else(|error| CallFailed::bad_answer(verb, error))),
        }
    }
}

/// The programs a file names, the first its host's own, and its hosts.
fn declared(ast: &AstModule) -> anyhow::Result<(Vec<String>, Vec<Declared>)> {
    let (mut hosts, mut runs) = (Json::Null, Json::Null);
    for (field, value) in fields(ast)? {
        match field {
            "git_hosts" => hosts = data(value)?,
            "runs" => runs = data(value)?,
            _ => {}
        }
    }
    let Json::Object(hosts) = hosts else {
        bail!("git_hosts must be a dictionary of hosts")
    };
    ensure!(!hosts.is_empty(), "git_hosts must name a host");
    let runs: Vec<String> = serde_json::from_value(runs).context("runs")?;
    let program = runs.first().context("runs must name the host's program")?;
    ForgeProgram::try_from(program.clone()).map_err(anyhow::Error::msg)?;
    let defined: Vec<&str> = functions(ast).collect();
    let has = |verb: Verb| defined.contains(&verb.word());
    for verb in [Verb::Branch, Verb::Summary] {
        ensure!(has(verb), "a git host needs {}()", verb.word());
    }
    let verbs: Vec<&str> = [Verb::Detail, Verb::Diff, Verb::Status, Verb::Resolve]
        .into_iter()
        .filter(|verb| has(*verb))
        .map(Verb::word)
        .collect();
    let acts = has(Verb::Act);
    let hosts = hosts
        .into_iter()
        .map(|(host, mut description)| {
            let host = String::from(ForgeHost::try_from(host).map_err(anyhow::Error::msg)?);
            ensure!(host != GITHUB, "{GITHUB} is handled by Rho itself");
            let fields = description
                .as_object_mut()
                .with_context(|| format!("{host} must be a dictionary"))?;
            let page = match fields.remove("page") {
                Some(Json::String(page)) => Some(page),
                Some(_) => bail!("page for {host} must be a string"),
                None => None,
            };
            fields.insert("protocol".into(), PROTOCOL.into());
            fields.insert("verbs".into(), json!(verbs));
            let described = read_description(description.to_string().as_bytes())
                .map_err(|error| anyhow::anyhow!("{host}: {error}"))?;
            let offers = Offers::try_from(described).map_err(anyhow::Error::msg)?;
            ensure!(
                acts || offers.actions.is_empty(),
                "{host} offers actions, so it needs act()"
            );
            Ok(Declared {
                host,
                description,
                offers: Arc::new(offers),
                page,
            })
        })
        .collect::<anyhow::Result<_>>()?;
    Ok((runs, hosts))
}

/// Runs the programs a script names.
struct Cli {
    runs: Vec<String>,
    home: PathBuf,
    environment: Ambient,
}

impl Cli {
    async fn run(self: Arc<Self>, argv: Vec<String>) -> anyhow::Result<rho_script::Ran> {
        let (program, args) = argv.split_first().context("run() needs a program")?;
        ensure!(self.runs.contains(program), "{program} is not in runs");
        let failed = |message| CallFailed::new(FailedAs::Failed, message);
        let path = find_on(program, self.environment.path().as_deref()).ok_or_else(|| {
            CallFailed::new(FailedAs::NoProgram, format!("{program} isn't on the PATH."))
        })?;
        let mut command = Command::new(path);
        // First: it clears the environment.
        rho_host_process::child_env::apply_base(&mut command, /*rho_home*/ None, |name| {
            self.environment.read_os(name)
        });
        command.envs(
            CLI_VARIABLES
                .iter()
                .filter_map(|name| Some((name, self.environment.read_os(name)?))),
        );
        command
            .env("NO_COLOR", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .args(args)
            .current_dir(&self.home)
            .kill_on_drop(true);
        let caps = OutputCaps {
            stdout: ANSWER_MAX_BYTES,
            stderr_tail: ANSWER_MAX_BYTES,
        };
        let output = supervised_output_capped(&mut command, Vec::new(), caps)
            .await
            .map_err(|error| {
                failed(match error {
                    CappedError::TooLong => {
                        format!("{program} returned more than {ANSWER_MAX_BYTES} bytes.")
                    }
                    CappedError::Io(error) => format!("Couldn't run {program}: {error}"),
                })
            })?;
        Ok(rho_script::Ran {
            // A signal gives no code.
            code: output.status.code().unwrap_or(-1),
            out: String::from_utf8(output.stdout)
                .map_err(|_| failed(format!("{program} didn't print UTF-8.")))?,
            err: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }
}

#[cfg(all(test, unix))]
#[path = "host_tests.rs"]
mod tests;
