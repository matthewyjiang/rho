use std::collections::{BTreeMap, BTreeSet};

use serde::{de::Error as _, Deserialize, Deserializer, Serialize};

use super::{
    AttemptNumber, InputName, NodeId, OutputSchema, ScopeInstanceId, ScopeResult, TaskInstanceId,
    WorkflowValue,
};

pub(crate) const FROZEN_WORKFLOW_SCHEMA_VERSION: u32 = 4;

#[derive(Clone, Debug, Hash, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Digest(pub String);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannerIdentity {
    pub name: String,
    pub(crate) format_version: u32,
    pub(crate) starlark_version: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceManifest {
    pub entry_label: String,
    pub modules: BTreeMap<String, SourceFile>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceFile {
    pub digest: Digest,
    pub bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrozenWorkflow {
    pub schema_version: u32,
    pub planner: PlannerIdentity,
    pub program_digest: Digest,
    pub sources: SourceManifest,
    pub inputs: BTreeMap<InputName, WorkflowValue>,
    pub program: super::WorkflowProgram,
    pub resolved_nodes: BTreeMap<NodeId, ResolvedNode>,
    pub scheduler: FrozenSchedulerSettings,
    pub(crate) runtime_limits: super::FrozenRuntimeLimits,
}

pub struct Leaf<'a> {
    pub node: &'a Node,
    pub execution: LeafExecution<'a>,
}

/// A selected definition and its matching frozen authority. Kind mismatches are
/// rejected at selection, so binding and execution need no impossible arms.
pub enum LeafExecution<'a> {
    Agent {
        node: &'a AgentNode,
        resolved: &'a ResolvedAgent,
    },
    Command {
        node: &'a CommandNode,
        resolved: &'a ResolvedCommand,
    },
}

impl<'a> Leaf<'a> {
    pub fn new(node: &'a Node, resolved: &'a ResolvedNode) -> Option<Self> {
        let execution = match (&node.execution, resolved) {
            (NodeExecution::Agent(node), ResolvedNode::Agent(resolved)) => {
                LeafExecution::Agent { node, resolved }
            }
            (NodeExecution::Command(node), ResolvedNode::Command(resolved)) => {
                LeafExecution::Command { node, resolved }
            }
            (NodeExecution::Agent(_), ResolvedNode::Command(_))
            | (NodeExecution::Command(_), ResolvedNode::Agent(_)) => return None,
        };
        Some(Self { node, execution })
    }
}

impl FrozenWorkflow {
    /// Resolve both halves of a frozen leaf; only root instances execute today.
    pub fn leaf(&self, task: &TaskInstanceId) -> Option<Leaf<'_>> {
        let definition = match task.scope() {
            ScopeInstanceId::ROOT => super::ScopeDefinitionId::Root,
            _ => return None,
        };
        Leaf::new(
            self.program
                .scope(definition)
                .nodes
                .get(task.definition())?,
            self.resolved_nodes.get(task.definition())?,
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub id: NodeId,
    pub display_name: String,
    pub needs: Vec<NodeId>,
    pub condition: Option<Condition>,
    pub execution: NodeExecution,
    pub access: WorkspaceAccess,
    pub allow_failure: bool,
    pub timeout_seconds: u64,
    pub max_output_bytes: u64,
}

impl Node {
    pub(crate) fn output_schema(&self) -> Option<&OutputSchema> {
        self.execution.output_schema()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum NodeExecution {
    Agent(AgentNode),
    Command(CommandNode),
}

impl NodeExecution {
    pub(crate) fn output_schema(&self) -> Option<&OutputSchema> {
        match self {
            Self::Agent(node) => node.output.as_ref(),
            Self::Command(node) => node.output(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceAccess {
    ReadOnly,
    Mutating,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentNode {
    pub agent: String,
    pub prompt: Template,
    pub output: Option<OutputSchema>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "invocation", rename_all = "snake_case")]
pub enum CommandNode {
    Direct {
        executable: String,
        arguments: Vec<Template>,
        cwd: String,
        output: Option<OutputSchema>,
    },
    Shell {
        executable: String,
        arguments: Vec<String>,
        command: String,
        cwd: String,
        output: Option<OutputSchema>,
    },
}

impl CommandNode {
    pub fn output(&self) -> Option<&OutputSchema> {
        match self {
            Self::Direct { output, .. } | Self::Shell { output, .. } => output.as_ref(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Template(pub Vec<TemplatePart>);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TemplatePart {
    Literal { value: String },
    Output { reference: OutputReference },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputReference {
    pub node: NodeId,
    pub path: OutputPath,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct OutputPath(pub Vec<String>);

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Condition {
    NodeStatus {
        node: NodeId,
        matches: BTreeSet<NodeTerminalState>,
    },
    CommandExit {
        node: NodeId,
        predicate: ExitCodePredicate,
    },
    Output {
        node: NodeId,
        path: OutputPath,
        predicate: ValuePredicate,
    },
    All {
        conditions: Vec<Condition>,
    },
    Any {
        conditions: Vec<Condition>,
    },
    Not {
        condition: Box<Condition>,
    },
}

// Match the planning budget so stored data cannot bypass the planning contract.
pub(crate) const CONDITION_DEPTH_LIMIT: usize = 2;

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ConditionWire {
    NodeStatus {
        node: NodeId,
        matches: BTreeSet<NodeTerminalState>,
    },
    CommandExit {
        node: NodeId,
        predicate: ExitCodePredicate,
    },
    Output {
        node: NodeId,
        path: OutputPath,
        predicate: ValuePredicate,
    },
    All {
        conditions: Vec<ConditionWire>,
    },
    Any {
        conditions: Vec<ConditionWire>,
    },
    Not {
        condition: Box<ConditionWire>,
    },
}

impl ConditionWire {
    fn into_condition(self) -> Condition {
        match self {
            Self::NodeStatus { node, matches } => Condition::NodeStatus { node, matches },
            Self::CommandExit { node, predicate } => Condition::CommandExit { node, predicate },
            Self::Output {
                node,
                path,
                predicate,
            } => Condition::Output {
                node,
                path,
                predicate,
            },
            Self::All { conditions } => Condition::All {
                conditions: conditions.into_iter().map(Self::into_condition).collect(),
            },
            Self::Any { conditions } => Condition::Any {
                conditions: conditions.into_iter().map(Self::into_condition).collect(),
            },
            Self::Not { condition } => Condition::Not {
                condition: Box::new(condition.into_condition()),
            },
        }
    }
}

impl<'de> Deserialize<'de> for Condition {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = serde_json::Value::deserialize(deserializer)?;
        let mut pending = vec![(&value, 1_usize)];
        while let Some((value, depth)) = pending.pop() {
            if depth > CONDITION_DEPTH_LIMIT {
                return Err(D::Error::custom(format!(
                    "condition depth {depth} exceeds limit {CONDITION_DEPTH_LIMIT}"
                )));
            }
            match value.get("type").and_then(serde_json::Value::as_str) {
                Some("all" | "any") => {
                    if let Some(conditions) = value
                        .get("conditions")
                        .and_then(serde_json::Value::as_array)
                    {
                        pending.extend(conditions.iter().map(|condition| (condition, depth + 1)));
                    }
                }
                Some("not") => {
                    if let Some(condition) = value.get("condition") {
                        pending.push((condition, depth + 1));
                    }
                }
                _ => {}
            }
        }
        serde_json::from_value::<ConditionWire>(value)
            .map(ConditionWire::into_condition)
            .map_err(D::Error::custom)
    }
}

impl Condition {
    pub(crate) fn referenced_nodes(&self, nodes: &mut BTreeSet<NodeId>) {
        match self {
            Self::NodeStatus { node, .. }
            | Self::CommandExit { node, .. }
            | Self::Output { node, .. } => {
                nodes.insert(node.clone());
            }
            Self::All { conditions } | Self::Any { conditions } => {
                for condition in conditions {
                    condition.referenced_nodes(nodes);
                }
            }
            Self::Not { condition } => condition.referenced_nodes(nodes),
        }
    }

    pub fn depth(&self) -> usize {
        match self {
            Self::All { conditions } | Self::Any { conditions } => {
                1 + conditions.iter().map(Self::depth).max().unwrap_or(0)
            }
            Self::Not { condition } => 1 + condition.depth(),
            Self::NodeStatus { .. } | Self::CommandExit { .. } | Self::Output { .. } => 1,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum ExitCodePredicate {
    Equals(i32),
    IsOneOf(BTreeSet<i32>),
    Succeeded,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum ValuePredicate {
    Equals(WorkflowValue),
    NotEquals(WorkflowValue),
    IsOneOf(BTreeSet<WorkflowValue>),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum ResolvedNode {
    Agent(Box<ResolvedAgent>),
    Command(Box<ResolvedCommand>),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedAgent {
    pub agent_id: String,
    pub fingerprint: String,
    pub runtime: AgentRuntime,
    pub source_origin: String,
    pub trust_required: bool,
    /// The agent came from a project Agent Plugin, so running the plan needs
    /// project plugin trust (`RHO_TRUST_PROJECT_PLUGINS`) again. Omitted when
    /// off so plans frozen before this field existed keep loading and hashing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub plugin_trust_required: bool,
    pub prompt_policy: String,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub reasoning: Option<String>,
    pub step_limit: u64,
    pub capabilities: BTreeSet<String>,
    pub permission_ceiling: String,
    pub auth_profile: Option<String>,
    /// Fast serving for a Rho agent, settled at plan time. Omitted when off
    /// so plans frozen before this field existed keep loading and hashing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fast: bool,
    pub executable: Option<String>,
    pub executable_identity: Option<ExecutableIdentity>,
    pub arguments: Vec<String>,
    /// The options an external runtime's agent opens its session with, from
    /// its definition: values by option id. Omitted when none so plans frozen
    /// before this field existed keep loading and hashing.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub options: BTreeMap<String, String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRuntime {
    Rho,
    ClaudeCli,
    Antigravity,
    Devin,
    Kiro,
    /// The Cursor runtime, removed in rho 3.10. Kept so plans and runs frozen
    /// before then still load, list, and cancel; binding refuses it.
    #[serde(rename = "cursor")]
    RetiredCursor,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedCommand {
    pub executable: String,
    pub executable_identity: ExecutableIdentity,
    pub exact_path: bool,
    pub cwd: String,
    pub cwd_identity: FrozenPathIdentity,
    pub environment_policy: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutableIdentity {
    pub file: FrozenPathIdentity,
    pub interpreter: Option<FrozenPathIdentity>,
    pub interpreter_arguments: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrozenPathIdentity {
    pub canonical_path: String,
    pub kind: FrozenPathKind,
    pub(crate) byte_len: u64,
    pub content_digest: Option<Digest>,
    pub(crate) platform_id: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrozenPathKind {
    File,
    Directory,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrozenSchedulerSettings {
    pub(crate) max_parallel_nodes: u32,
    pub(crate) max_parallel_agents: u32,
    pub(crate) max_parallel_commands: u32,
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeTerminalState {
    Success,
    Failure,
    Denial,
    Cancellation,
    Skipped,
    Blocked,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum NodeState {
    Pending,
    Ready,
    Running { attempt: AttemptNumber },
    Terminal { outcome: NodeTerminalState },
}

impl NodeTerminalState {
    /// The public terminal-outcome token, identical to the serialized form.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failure => "failure",
            Self::Denial => "denial",
            Self::Cancellation => "cancellation",
            Self::Skipped => "skipped",
            Self::Blocked => "blocked",
        }
    }
}

impl NodeState {
    pub fn terminal(&self) -> Option<NodeTerminalState> {
        match self {
            Self::Terminal { outcome } => Some(*outcome),
            _ => None,
        }
    }

    /// The public node-state token, flattening `Terminal` to its outcome.
    ///
    /// Shared by the model-facing workflow tool and workflow notifications so
    /// one node vocabulary cannot drift across call sites.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Ready => "ready",
            Self::Running { .. } => "running",
            Self::Terminal { outcome } => outcome.as_str(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CommandExit {
    Code { code: i32 },
    Signal { signal: i32 },
    Timeout,
    Cancellation,
    Abnormal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowOutcome {
    Success,
    Failure,
    Denial,
    Cancellation,
    Blocked,
}

impl WorkflowOutcome {
    /// The public run-outcome token, identical to the serialized form.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failure => "failure",
            Self::Denial => "denial",
            Self::Cancellation => "cancellation",
            Self::Blocked => "blocked",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunLifecycle {
    Planned,
    Running,
    Cancelling,
    Completed,
    NeedsRecovery,
}

impl RunLifecycle {
    /// True while an owner may still be driving the run (`Running` / `Cancelling`).
    ///
    /// Shared by TUI leave/cancel policy, delete guards, and matrix adapters so
    /// the live set cannot drift across call sites.
    pub const fn is_live(self) -> bool {
        matches!(self, Self::Running | Self::Cancelling)
    }

    /// The public lifecycle token, identical to the serialized form.
    ///
    /// Every model-facing, CLI, and hook surface renders lifecycle through this
    /// method so one vocabulary cannot drift across call sites. TUI prose
    /// (`finished`, `needs recovery`) is deliberately separate.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Planned => "planned",
            Self::Running => "running",
            Self::Cancelling => "cancelling",
            Self::Completed => "completed",
            Self::NeedsRecovery => "needs_recovery",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SchedulerCapacity {
    pub(crate) total: u32,
    pub(crate) agents: u32,
    pub(crate) commands: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SchedulerAction {
    FinishScope {
        scope: ScopeInstanceId,
        result: ScopeResult,
    },
    MarkReady {
        node: TaskInstanceId,
    },
    MarkTerminal {
        node: TaskInstanceId,
        outcome: NodeTerminalState,
    },
    Launch {
        node: TaskInstanceId,
        access: WorkspaceAccess,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeResetReason {
    InterruptedRecovery,
    CleanCancellation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TruthValue {
    True,
    False,
    Unavailable,
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
