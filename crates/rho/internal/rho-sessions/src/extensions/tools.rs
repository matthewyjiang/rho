//! The tools extensions give the agent.
//!
//! A session lists them when it opens. Each call reads the file again, so a
//! file that was turned off or edited since doesn't run. The call is authorized
//! as a whole, whatever the tool's access, before its script starts: that one
//! request is what hooks, the permission mode and the classifier decide on.
use std::{path::PathBuf, sync::Arc, time::Duration};

use anyhow::{Context as _, Result};
use futures_util::FutureExt as _;
use rho_script::{
    language::{Access, Loading, Tool as Declared},
    Argument, Question, Unanswered,
};
use rho_sdk::{
    model::ToolSpec,
    tool::{
        OperationKind, PreparedToolInvocation, Tool, ToolContext, ToolError, ToolErrorKind,
        ToolInvocation, ToolMetadata, ToolOutput, ToolPreparationContext, ToolPrepareFuture,
        ToolSecurity,
    },
    CapabilityKind, CapabilityRequest, CapabilitySource, ToolAccess, ToolUse,
};
use rho_tools::{Rendered, SharedProcessEnvironment, DEFAULT_MAX_OUTPUT_BYTES};
use serde_json::{json, Map, Value as Json};

use super::{bounded, engine, inventory, settings, Loaded, Source};
use crate::{
    session_environment::SessionEnvironment, session_secrets::SecretFilter,
    tools::sdk_registry::StaticToolBundle,
};

/// How long one call may take, with all its programs. As long as a call of an
/// MCP server's tool.
pub(super) const DEADLINE: Duration = Duration::from_secs(120);

/// The tools of one extension that is on.
pub(crate) struct ExtensionTools {
    description: String,
    always: Vec<Arc<dyn Tool>>,
    on_demand: Vec<Arc<dyn Tool>>,
}

impl ExtensionTools {
    /// The tools whose names aren't `taken`.
    pub(crate) fn without(mut self, taken: impl Fn(&str) -> bool) -> Self {
        for tools in [&mut self.always, &mut self.on_demand] {
            tools.retain(|tool| !taken(&tool.spec().name));
        }
        self
    }

    pub(crate) fn bundles(self) -> impl Iterator<Item = StaticToolBundle> {
        let always = (!self.always.is_empty()).then(|| StaticToolBundle::new(self.always));
        let names: Vec<_> = self
            .on_demand
            .iter()
            .map(|tool| format!("`{}`", tool.spec().name))
            .collect();
        let on_demand = (!names.is_empty()).then(|| {
            let summary = format!("{}: {}", names.join(", "), self.description);
            StaticToolBundle::script_only(self.on_demand, summary)
        });
        always.into_iter().chain(on_demand)
    }
}

/// What the extensions that are on give a session with `environment`.
pub(crate) fn for_session(environment: &SessionEnvironment) -> Vec<ExtensionTools> {
    let session = Session {
        environment: environment.process(),
        secrets: environment.secrets_view().filter(),
    };
    let home = rho_other_agents::paths::rho_dir();
    let listed = home.and_then(|home| inventory::Active::new(&home).current());
    match listed {
        Ok(sources) => list(sources, &session),
        Err(error) => {
            tracing::warn!(%error, "could not load the tools of extensions");
            Vec::new()
        }
    }
}

fn list(sources: Vec<Arc<Source>>, session: &Session) -> Vec<ExtensionTools> {
    let mut names = std::collections::HashSet::new();
    let mut extensions = Vec::new();
    for file in sources {
        // Most extensions have none, and aren't worth evaluating yet.
        let declared = inventory::source(&file.entry.path)
            .and_then(|source| inventory::parse(&file.entry.path, source));
        if declared.is_ok_and(|(_, definition)| definition.tools.is_empty()) {
            continue;
        }
        let loaded = match file.load(&Default::default(), /*guard_only*/ false) {
            Ok(Some(loaded)) => loaded,
            Ok(None) => continue,
            Err(error) => {
                tracing::warn!(%error, extension = file.entry.id, "extension gives no tools");
                continue;
            }
        };
        let mut tools = ExtensionTools {
            description: one_line(&loaded.definition.description),
            always: Vec::new(),
            on_demand: Vec::new(),
        };
        for declared in &loaded.definition.tools {
            if !names.insert(declared.name.clone()) {
                tracing::warn!(
                    extension = file.entry.id,
                    tool = declared.name,
                    "another extension already has a tool of this name"
                );
                continue;
            }
            let tool = Arc::new(ScriptTool {
                spec: spec(declared),
                file: file.clone(),
                session: session.clone(),
            });
            match declared.loading {
                Loading::Always => tools.always.push(tool),
                Loading::OnDemand => tools.on_demand.push(tool),
            }
        }
        extensions.push(tools);
    }
    extensions
}

fn spec(declared: &Declared) -> ToolSpec {
    ToolSpec {
        name: declared.name.clone(),
        description: declared.description.clone(),
        input_schema: declared.schema(),
    }
}

/// A description stands in a list of the system prompt.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[derive(Clone)]
struct Session {
    environment: SharedProcessEnvironment,
    secrets: SecretFilter,
}

struct ScriptTool {
    /// As the file had it when the session opened.
    spec: ToolSpec,
    file: Arc<Source>,
    session: Session,
}

/// One call of a tool, with the version of its file it started with.
pub(super) struct Call {
    script: Arc<Loaded>,
    pub(super) tool: Declared,
    pub(super) arguments: Map<String, Json>,
    settings: Map<String, Json>,
}

impl Call {
    pub(super) fn new(
        script: Arc<Loaded>,
        name: &str,
        arguments: &Json,
        settings: Option<&std::path::Path>,
    ) -> Result<Self, ToolError> {
        let broken = |error: anyhow::Error| failed(format!("{error:#}"));
        let mut tools = script.definition.tools.iter();
        let tool = tools
            .find(|tool| tool.name == name)
            .with_context(|| format!("the extension no longer has a tool {name}"))
            .map_err(broken)?
            .clone();
        let arguments = tool.arguments(arguments).map_err(|error| {
            ToolError::new(ToolErrorKind::InvalidArguments, format!("{error:#}"))
        })?;
        let settings = settings::snapshot(&script.definition.settings, settings)
            .and_then(|settings| engine::settings_fields(&settings))
            .map_err(broken)?;
        Ok(Self {
            script,
            tool,
            arguments,
            settings,
        })
    }

    pub(super) fn spec(&self) -> ToolSpec {
        spec(&self.tool)
    }

    fn access(&self) -> ToolAccess {
        match self.tool.access {
            Access::Read => ToolAccess::Read,
            Access::Network => ToolAccess::Network,
            Access::Write => ToolAccess::Write,
        }
    }

    /// What the tool's function returns, as JSON.
    pub(super) async fn answer(
        self,
        cwd: PathBuf,
        runner: rho_script::Runner,
    ) -> Result<Json, ToolError> {
        let call = Argument::Parts(vec![
            ("args", Argument::Fields(self.arguments)),
            ("settings", Argument::Fields(self.settings)),
            ("cwd", Argument::Data(json!(cwd.to_string_lossy()))),
        ]);
        let question = Question::new(self.tool.run.function, [call], runner);
        let answer = self.script.script.clone().ask(question, DEADLINE).await;
        let answer = answer.map_err(|unanswered| match unanswered {
            Unanswered::Said(_, why) => failed(why),
            Unanswered::TimedOut => failed(format!(
                "{} timed out after {} s",
                self.tool.name,
                DEADLINE.as_secs()
            )),
            Unanswered::Broken(error) => failed(format!("{}: {error:#}", self.tool.name)),
        })?;
        serde_json::from_str(&answer).map_err(|error| failed(error.to_string()))
    }
}

fn failed(why: impl Into<String>) -> ToolError {
    ToolError::new(ToolErrorKind::Execution, why)
}

impl ScriptTool {
    async fn run(
        &self,
        call: Call,
        cwd: PathBuf,
        context: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let (script, session, at) = (call.script.clone(), self.session.clone(), cwd.clone());
        let runner: rho_script::Runner = Arc::new(move |run| {
            let (script, session, cwd) = (script.clone(), session.clone(), at.clone());
            async move {
                script.may_run(&run, DEADLINE)?;
                let environment = session.environment.current();
                engine::start(run, &cwd, &environment, &session.secrets).await
            }
            .boxed()
        });
        let metadata = metadata(call.tool.access);
        let answer = tokio::select! {
            answer = call.answer(cwd, runner) => answer?,
            () = context.cancellation().cancelled() => return Err(ToolError::cancelled()),
        };
        let answer = match answer {
            Json::Null => Rendered::text_only("no output".into()),
            Json::String(text) => Rendered::text_only(text),
            data => Rendered::new(format!("{data:#}"), data),
        };
        answer
            .map_text(|text| rho_tools::truncate(text, DEFAULT_MAX_OUTPUT_BYTES))
            .limit_data(DEFAULT_MAX_OUTPUT_BYTES)?
            .into_tool_output(metadata)
    }
}

fn metadata(access: Access) -> ToolMetadata {
    ToolMetadata::new().operation(match access {
        Access::Read => OperationKind::Read,
        Access::Network => OperationKind::Network,
        Access::Write => OperationKind::Execute,
    })
}

impl Tool for ScriptTool {
    fn spec(&self) -> ToolSpec {
        self.spec.clone()
    }

    fn security(&self) -> ToolSecurity {
        ToolSecurity::built_in([CapabilityKind::Tool])
    }

    fn prepare<'a>(
        &'a self,
        invocation: ToolInvocation,
        context: ToolPreparationContext,
    ) -> ToolPrepareFuture<'a> {
        let arguments = invocation.into_arguments();
        Box::pin(async move {
            let cwd = context.workspace_root().map(ToOwned::to_owned);
            let cwd = cwd.ok_or_else(|| failed("this tool needs a workspace"))?;
            let (file, name) = (self.file.clone(), self.spec.name.clone());
            let (title, call) = bounded(context.cancellation(), move |_| {
                let title = file.title();
                let script = file
                    .load(&Default::default(), /*guard_only*/ false)?
                    .with_context(|| {
                        format!(
                            "extension {title} is off or changed since it was turned on; a person can review it in /extensions"
                        )
                    })?;
                let settings = &file.entry.settings_path;
                Ok((title, Call::new(script, &name, &arguments, Some(settings))))
            })
            .await
            .map_err(|error| failed(format!("{error:#}")))?;
            let call = call?;
            let name = self.spec.name.clone();
            let used = Json::Object(call.arguments.clone());
            let capability = CapabilityRequest::tool_use(
                ToolUse::new(name.clone(), call.access(), used),
                CapabilitySource::built_in_tool(name),
            )
            .with_purpose(format!("Tool from extension {title}"));
            Ok(PreparedToolInvocation::exclusive_with_capabilities(
                [capability],
                metadata(call.tool.access),
                move |context| Box::pin(self.run(call, cwd, context)),
            ))
        })
    }
}

#[cfg(all(test, unix))]
#[path = "tools_tests.rs"]
mod tests;
