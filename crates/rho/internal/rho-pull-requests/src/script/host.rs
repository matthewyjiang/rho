//! [`HostScript`]: a `.star` file that connects a forge, with a function for
//! each verb. It runs the forge's own CLI, which keeps the sign-in.

use std::{path::PathBuf, sync::Arc};

use anyhow::{bail, ensure, Context as _};
use futures_util::FutureExt as _;
use rho_protocol::{
    forge_adapter::{read_description, PROTOCOL},
    methods::ForgeSource,
};
use rho_script::{
    declaration::{data, fields, functions, literal},
    Argument, AstModule, End, Question, Run, Script, Unanswered,
};
use serde::Serialize;
use serde_json::{json, Value as Json};
use tokio::process::Command;

use super::{
    answer::Offers,
    call::{CallFailed, FailedAs, Ready, Verb, ANSWER_MAX_BYTES, CALL_DEADLINE},
    links::Links,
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

/// The shortest value that is masked in what a program prints. A shorter one,
/// such as `true`, also stands in ordinary answers.
const MASKED_FROM_CHARS: usize = 8;

/// In `git_hosts`, every server the file's `signed_in` says its program is
/// signed in to.
pub(crate) const ANY_HOST: &str = "*";

/// One host of a script.
#[derive(Clone)]
pub struct HostScript {
    /// [`ANY_HOST`] until [`Self::at`] says which.
    pub host: String,
    /// The programs it may run, the first of which it can't do without.
    runs: Vec<String>,
    /// The login environment's variables they get, by name.
    env: Vec<String>,
    /// What it declares of its host, as the format's `describe` answer.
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
    /// Whose it is: [`ForgeSource::BuiltIn`] or [`ForgeSource::Extension`].
    pub from: ForgeSource,
    /// Only built-in ones are given while off: they serve nothing, but tell
    /// how to turn them on.
    pub on: bool,
}

/// The built-in scripts, all on.
#[cfg(test)]
pub(crate) fn built_in() -> Vec<ScriptFile> {
    let file = |(name, source): (&str, &str)| ScriptFile {
        name: name.to_owned(),
        source: source.to_owned(),
        from: ForgeSource::BuiltIn,
        on: true,
    };
    BUILT_IN.map(file).into()
}

impl ScriptFile {
    /// The name people read, if this connects `host`. Runs nothing.
    pub(crate) fn connects(&self, host: &str) -> Option<String> {
        let ast = rho_script::parse(&self.name, self.source.clone()).ok()?;
        let (hosts, _) = declared_hosts(&ast).ok()?;
        let all = fields(&ast).ok()?;
        let name = all.into_iter().find(|(key, _)| *key == "name")?;
        let name = literal(name.1).ok()?.to_owned();
        hosts.iter().any(|named| named == host).then_some(name)
    }
}

/// The hosts `ast` connects and the variables its programs get, if its
/// declaration is right. Runs nothing.
pub fn declared_hosts(ast: &AstModule) -> anyhow::Result<(Vec<String>, Vec<String>)> {
    let (programs, hosts) = declared(ast)?;
    let hosts = hosts.into_iter().map(|declared| declared.host).collect();
    Ok((hosts, programs.env))
}

impl HostScript {
    /// Every host `source` connects, in the file called `name`.
    pub fn read(name: &str, source: &str) -> anyhow::Result<Vec<Arc<Self>>> {
        let ast = rho_script::parse(name, source.to_owned())?;
        let (Programs { runs, env }, hosts) = declared(&ast)?;
        let script = Script::load(ast)
            .map(Arc::new)
            .map_err(|error| format!("{error:#}"));
        Ok(hosts
            .into_iter()
            .map(|declared| {
                Arc::new(Self {
                    host: declared.host,
                    runs: runs.clone(),
                    env: env.clone(),
                    description: declared.description,
                    offers: declared.offers,
                    page: declared.page,
                    script: script.clone(),
                })
            })
            .collect())
    }

    /// The one of `scripts` for `host`: that names it, or else its `"*"`.
    pub fn covering(scripts: &[Arc<Self>], host: &str) -> Option<Arc<Self>> {
        let of = |named: &str| scripts.iter().find(|script| script.host == named);
        match of(host) {
            Some(script) => Some(Arc::clone(script)),
            None => of(ANY_HOST).map(|script| script.at(host)),
        }
    }

    /// This script for `host`, which its `"*"` covers.
    pub(crate) fn at(&self, host: &str) -> Arc<Self> {
        Arc::new(Self {
            host: host.to_owned(),
            ..self.clone()
        })
    }

    /// The program it can't do without.
    pub fn program(&self) -> &str {
        &self.runs[0]
    }

    /// The variables its programs get, with their values.
    pub(super) fn variables(
        &self,
        environment: &Ambient,
    ) -> Result<Vec<(String, String)>, CallFailed> {
        let value_of = |name: &String| {
            let value = environment.read(name).ok_or_else(|| {
                let why = format!("{name} isn't set in your login environment, which this extension needs. Set it in a file your login shell reads.");
                CallFailed::new(FailedAs::NoVariable, why)
            })?;
            Ok((name.clone(), value))
        };
        self.env.iter().map(value_of).collect()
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
            variables: self.variables(&ready.environment)?,
            home: ready.home.clone(),
            environment: ready.environment.clone(),
        });
        let mut question = Question::new(
            verb.word(),
            [Argument::Data(input)],
            Arc::new(move |run| Arc::clone(&cli).run(run).boxed()),
        );
        question.limits.max_heap_bytes = HEAP_MAX_BYTES;
        match Arc::clone(script).ask(question, CALL_DEADLINE).await {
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

/// What a file says of its programs: their names, the first its host's own,
/// and the variables they get.
struct Programs {
    runs: Vec<String>,
    env: Vec<String>,
}

fn declared(ast: &AstModule) -> anyhow::Result<(Programs, Vec<Declared>)> {
    let (mut hosts, mut runs, mut env) = (Json::Null, Json::Null, json!([]));
    for (field, value) in fields(ast)? {
        match field {
            "git_hosts" => hosts = data(value)?,
            "runs" => runs = data(value)?,
            "env" => env = data(value)?,
            _ => {}
        }
    }
    let Json::Object(hosts) = hosts else {
        bail!("git_hosts must be a dictionary of hosts")
    };
    ensure!(!hosts.is_empty(), "git_hosts must name a host");
    let runs: Vec<String> = serde_json::from_value(runs).context("runs")?;
    let program = runs.first().context("runs must name the host's program")?;
    ensure!(
        matches!(
            ForgeProgram::try_from(program.clone()),
            Ok(ForgeProgram::Named(_))
        ),
        "runs must hold names of programs on the PATH"
    );
    let env = serde_json::from_value(env)
        .ok()
        .filter(|names: &Vec<String>| names.iter().all(|name| is_variable_name(name)))
        .context(r#"env must be a list of variable names, such as ["GITLAB_TOKEN"]"#)?;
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
    ensure!(
        hosts.contains_key(ANY_HOST) == has(Verb::SignedIn),
        r#"signed_in() and "*" in git_hosts need each other"#
    );
    let hosts = hosts
        .into_iter()
        .map(|(host, mut description)| {
            let host = match host.as_str() {
                ANY_HOST => host,
                _ => ForgeHost::try_from(host)
                    .map_err(anyhow::Error::msg)?
                    .into(),
            };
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
                host != ANY_HOST || offers.links == Links::default(),
                r#"link_hosts and reference_pattern need a host's name, not "*""#
            );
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
    Ok((Programs { runs, env }, hosts))
}

fn is_variable_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(|first: char| first.is_ascii_digit())
        && name
            .chars()
            .all(|char| char.is_ascii_alphanumeric() || char == '_')
}

/// Runs the programs a script names.
struct Cli {
    runs: Vec<String>,
    /// What they get besides [`CLI_VARIABLES`]. The script never sees them.
    variables: Vec<(String, String)>,
    home: PathBuf,
    environment: Ambient,
}

impl Cli {
    /// `text` with each variable's value shown as `[secret NAME]`.
    fn masked(&self, text: String) -> String {
        let mut long: Vec<_> = self
            .variables
            .iter()
            .filter(|(_, value)| value.chars().count() >= MASKED_FROM_CHARS)
            .collect();
        // One value can be part of another.
        long.sort_by_key(|(_, value)| std::cmp::Reverse(value.len()));
        long.into_iter().fold(text, |text, (name, value)| {
            text.replace(value, &format!("[secret {name}]"))
        })
    }

    async fn run(self: Arc<Self>, run: Run) -> anyhow::Result<rho_script::Ran> {
        let (program, args) = run.argv.split_first().context("run() needs a program")?;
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
            // Last: what the person approved by name is passed as it is.
            .envs(self.variables.iter().map(|(name, value)| (name, value)))
            .args(args)
            .current_dir(&self.home)
            .kill_on_drop(true);
        let caps = OutputCaps {
            stdout: ANSWER_MAX_BYTES,
            stderr_tail: ANSWER_MAX_BYTES,
        };
        let input = run.stdin.unwrap_or_default().into_bytes();
        let output = supervised_output_capped(&mut command, input, caps)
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
                .map(|out| self.masked(out))
                .map_err(|_| failed(format!("{program} didn't print UTF-8.")))?,
            err: Some(self.masked(String::from_utf8_lossy(&output.stderr).into_owned())),
        })
    }
}

#[cfg(all(test, unix))]
#[path = "host_tests.rs"]
mod tests;
