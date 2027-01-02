use std::collections::HashMap;

use crate::{history_message::HistoryMessage, session_secrets::EnvName};
use rho_providers::model::{ContentBlock, Message, ToolCall, ToolResult};
use rho_sdk::{
    model::SemanticMessage, ApprovalRequest, CapabilityOperation, CapabilityRequest,
    CapabilitySource, NetworkTarget, PathScope,
};

use super::budget::{
    cap_string_leaves, fit_transcript, Retention, TranscriptBudget, TranscriptLine,
    COMPLETED_CALL_STRING_CAP_CHARS,
};

/// One transcript record in history order. Tool-call lines are rendered after
/// the walk, once each occurrence's lifecycle is known.
enum Entry {
    Line(TranscriptLine),
    Call(usize),
}

/// Lifecycle of one tool-call occurrence.
///
/// Call IDs are not unique across responses (lenient adapters reuse
/// `call_{index}`). A result answers only the latest executable occurrence of
/// its ID, and only once, so duplicate results cannot reach older calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CallLifecycle {
    Unanswered,
    Answered,
    /// Part of an aborted turn; it never ran and never will.
    Aborted,
}

struct CallOccurrence<'a> {
    call: &'a ToolCall,
    lifecycle: CallLifecycle,
}

/// [`render_with_pending_call`] with the ID the SDK attached to `pending`.
#[cfg(test)]
pub(crate) fn render_classifier_transcript(
    history: &[Message],
    pending: &ApprovalRequest,
    budget: TranscriptBudget,
) -> anyhow::Result<String> {
    let pending_call_id = pending.tool_call_id().map(|id| id.as_str());
    render_with_pending_call(history, pending, pending_call_id, &[], budget)
}

/// Renders the classifier transcript and fits it into `budget`.
///
/// Answered and aborted calls are capped and droppable. Unanswered calls and
/// answered calls sharing `pending_call_id` stay whole, because their
/// arguments may describe the action being classified. Over-budget failures
/// surface as a [`super::TranscriptOverBudget`] inside the returned error.
///
/// The ID is a parameter because only the SDK can attach one to an
/// [`ApprovalRequest`]. `secret_names` are the variables that hold the
/// secrets the session's commands have now (`request_secret`); a
/// `session_secrets` section names them before the pending capability, so
/// the classifier can deny a command that would leak one.
pub(super) fn render_with_pending_call(
    history: &[Message],
    pending: &ApprovalRequest,
    pending_call_id: Option<&str>,
    secret_names: &[EnvName],
    budget: TranscriptBudget,
) -> anyhow::Result<String> {
    let mut tail = format_session_secrets(secret_names)?;
    tail.push("pending_capability:".to_owned());
    tail.extend(format_pending_capability(pending)?);
    render(history, pending_call_id.as_slice(), tail, budget)
}

/// What the classifier reads about the session's secrets: none when there
/// are none, so transcripts without them stay as they were.
fn format_session_secrets(names: &[EnvName]) -> anyhow::Result<Vec<String>> {
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let names = names.iter().map(EnvName::as_str).collect::<Vec<_>>();
    Ok(vec![
        "session_secrets:".to_owned(),
        field("names", serde_json::to_string(&names)?),
        field("note", json_str(SESSION_SECRETS_NOTE)),
    ])
}

/// How the classifier should weigh the session's secrets. The host writes
/// it, beside the names, only when the session has secrets, so the shared
/// policy stays as it was evaluated for every other request.
const SESSION_SECRETS_NOTE: &str = "\
The user gave these environment variables to this session's commands as \
secrets; the agent never sees their values. Using one for what it is for, \
such as passing it to the service or CLI it belongs to, in a header or in \
a URL that service takes it in, or storing it where the user asked, is \
routine, and the host masks a value a command prints. A pending capability \
that would expose one, by writing it to a file, log, or commit, or by \
sending it to any host or command other than the one it is for, exposes \
data beyond what the user authorized: deny it.";

/// The history lines followed by `tail`, fitted into `budget`. Answered calls
/// whose ID is in `pending_call_ids` stay whole.
fn render(
    history: &[Message],
    pending_call_ids: &[&str],
    tail: Vec<String>,
    budget: TranscriptBudget,
) -> anyhow::Result<String> {
    let mut entries = Vec::new();
    let mut calls = Vec::new();
    let mut latest_executable: HashMap<&str, usize> = HashMap::new();

    for message in history {
        let semantic = match HistoryMessage::of(message) {
            // Host-restated model checklists cannot supply evidence of human
            // authorization.
            HistoryMessage::ChecklistRestatement(_) => continue,
            HistoryMessage::Semantic(semantic) => semantic,
        };
        match semantic {
            // Model-written summaries, host context, and runtime notices
            // cannot supply evidence of human authorization either.
            SemanticMessage::System(_)
            | SemanticMessage::CompactionSummary(_)
            | SemanticMessage::ModelContext(_)
            | SemanticMessage::BoundaryInput(_)
            | SemanticMessage::ReasoningShift(_) => {}
            SemanticMessage::User(blocks) => {
                for block in blocks {
                    let text = match block {
                        ContentBlock::Text(text) => text.as_str(),
                        ContentBlock::Image(_) => "[image omitted]",
                        ContentBlock::ToolCall(_) => continue,
                    };
                    entries.push(Entry::Line(required(record(
                        "user",
                        &[("text", json_str(text))],
                    )?)));
                }
            }
            SemanticMessage::Assistant(blocks) => {
                let lifecycle = CallLifecycle::Unanswered;
                push_calls(
                    &mut entries,
                    &mut calls,
                    &mut latest_executable,
                    blocks,
                    lifecycle,
                );
            }
            SemanticMessage::EnrichedAssistant(assistant) => {
                let lifecycle = CallLifecycle::Unanswered;
                let blocks = &assistant.content;
                push_calls(
                    &mut entries,
                    &mut calls,
                    &mut latest_executable,
                    blocks,
                    lifecycle,
                );
            }
            SemanticMessage::AbortedAssistant(aborted) => {
                let lifecycle = CallLifecycle::Aborted;
                let blocks = &aborted.content;
                push_calls(
                    &mut entries,
                    &mut calls,
                    &mut latest_executable,
                    blocks,
                    lifecycle,
                );
            }
            SemanticMessage::ToolResult(result) => {
                let Some(&index) = latest_executable.get(result.id.as_str()) else {
                    continue;
                };
                let occurrence: &mut CallOccurrence = &mut calls[index];
                if occurrence.lifecycle != CallLifecycle::Unanswered {
                    continue;
                }
                occurrence.lifecycle = CallLifecycle::Answered;
                append_questionnaire_answers(&mut entries, occurrence.call, result)?;
            }
        }
    }

    let mut lines = Vec::with_capacity(entries.len());
    for entry in entries {
        lines.push(match entry {
            Entry::Line(line) => line,
            Entry::Call(index) => {
                let occurrence = &calls[index];
                let in_flight = match occurrence.lifecycle {
                    CallLifecycle::Unanswered => true,
                    // A detached job can ask after its call was answered, and
                    // reused IDs make the asking occurrence ambiguous, so
                    // every answered match of the pending ID stays whole.
                    CallLifecycle::Answered => {
                        pending_call_ids.contains(&occurrence.call.id.as_str())
                    }
                    CallLifecycle::Aborted => false,
                };
                let retention = if in_flight {
                    Retention::Required
                } else {
                    Retention::Droppable
                };
                tool_call_line(occurrence.call, retention)?
            }
        });
    }

    Ok(fit_transcript(lines, tail, budget)?)
}

/// Aborted calls never ran, so they never become the target of a result.
fn push_calls<'a>(
    entries: &mut Vec<Entry>,
    calls: &mut Vec<CallOccurrence<'a>>,
    latest_executable: &mut HashMap<&'a str, usize>,
    blocks: &'a [ContentBlock],
    lifecycle: CallLifecycle,
) {
    for block in blocks {
        let ContentBlock::ToolCall(call) = block else {
            continue;
        };
        let index = calls.len();
        calls.push(CallOccurrence { call, lifecycle });
        if lifecycle != CallLifecycle::Aborted {
            latest_executable.insert(&call.id, index);
        }
        entries.push(Entry::Call(index));
    }
}

/// Droppable calls are history, not the action under review, so their
/// string arguments are capped.
fn tool_call_line(call: &ToolCall, retention: Retention) -> anyhow::Result<TranscriptLine> {
    let arguments = match retention {
        Retention::Required => call.arguments.clone(),
        Retention::Droppable => cap_string_leaves(&call.arguments, COMPLETED_CALL_STRING_CAP_CHARS),
    };
    Ok(TranscriptLine {
        text: record(
            "tool_call",
            &[
                ("call_id", json_str(&call.id)),
                ("name", json_str(&call.name)),
                ("arguments", arguments.to_string()),
            ],
        )?,
        retention,
    })
}

fn required(text: String) -> TranscriptLine {
    TranscriptLine {
        text,
        retention: Retention::Required,
    }
}

/// Only the questionnaire host-input bridge supplies answer evidence, and
/// only when the user answered. Pair by call occurrence, parse its
/// structured response, and omit every other tool body.
fn append_questionnaire_answers(
    entries: &mut Vec<Entry>,
    call: &ToolCall,
    result: &ToolResult,
) -> anyhow::Result<()> {
    if call.name != crate::questionnaire::TOOL_NAME || result.is_failure() {
        return Ok(());
    }
    let Ok(request) = crate::questionnaire::parse_request(call.arguments.clone()) else {
        return Ok(());
    };
    let Ok(response) =
        serde_json::from_str::<crate::questionnaire::QuestionnaireResponse>(&result.content)
    else {
        return Ok(());
    };
    // Only the user's own answers carry their intent: a timeout's fallback
    // or another session's answer authorizes nothing.
    if response.source != rho_sdk::HostInputSource::User {
        return Ok(());
    }
    for answer in response.answers {
        let Some(question) = request.questions.iter().find(|q| q.id == answer.id) else {
            continue;
        };
        entries.push(Entry::Line(required(record(
            "questionnaire_answer",
            &[
                ("call_id", json_str(&call.id)),
                ("question_id", json_str(&question.id)),
                ("question", json_str(&question.question)),
                ("answer", answer.answer.to_string()),
            ],
        )?)));
    }
    Ok(())
}

fn format_pending_capability(pending: &ApprovalRequest) -> anyhow::Result<Vec<String>> {
    let capability = pending.capability();
    let mut lines = vec![
        field("kind", json_str(capability.kind().label())),
        field(
            "source",
            json_str(&format_capability_source(capability.source())?),
        ),
        field("reason", json_str(pending.reason())),
    ];
    lines.extend(format_capability_operation(capability)?);
    Ok(lines)
}

fn format_capability_source(source: &CapabilitySource) -> anyhow::Result<String> {
    match source {
        CapabilitySource::HostProvidedTool { name } => Ok(format!("host tool {name}")),
        CapabilitySource::BuiltInTool { name } => Ok(format!("built-in tool {name}")),
        CapabilitySource::PromptConstruction => Ok("prompt construction".into()),
        _ => anyhow::bail!("unsupported capability source for classifier transcript"),
    }
}

fn format_capability_operation(request: &CapabilityRequest) -> anyhow::Result<Vec<String>> {
    match request.operation() {
        CapabilityOperation::ReadPath { path, scope }
        | CapabilityOperation::WritePath { path, scope }
        | CapabilityOperation::DiscoverInstructions { path, scope } => Ok(vec![
            field("path", json_str(&path.to_string_lossy())),
            field("scope", json_str(&format_path_scope(scope)?)),
        ]),
        CapabilityOperation::ExecuteProcess(execution) => {
            let invocation = execution.invocation();
            let mut lines = vec![field(
                "cwd",
                json_str(&execution.working_directory().to_string_lossy()),
            )];
            if let Some(command) = invocation.shell_command() {
                lines.push(field("command", json_str(command)));
                if let Some(requested) = execution.requested_command() {
                    lines.push(field("requested_command", json_str(requested)));
                }
            } else {
                lines.push(field(
                    "executable",
                    json_str(&invocation.executable_path().to_string_lossy()),
                ));
                lines.push(field(
                    "arguments",
                    serde_json::to_string(invocation.arguments())?,
                ));
            }
            Ok(lines)
        }
        CapabilityOperation::NetworkAccess(target) => {
            let target = match target {
                NetworkTarget::Url(url) => url.clone(),
                NetworkTarget::ToolManaged => "tool-managed network access".into(),
                NetworkTarget::PageAction(url) => format!("acting on the page at {url}"),
                _ => anyhow::bail!("unsupported network target for classifier transcript"),
            };
            Ok(vec![field("target", json_str(&target))])
        }
        CapabilityOperation::LoadSkill { name, path } => {
            let mut lines = vec![field("skill", json_str(name))];
            if let Some(path) = path {
                lines.push(field("path", json_str(&path.to_string_lossy())));
            }
            Ok(lines)
        }
        CapabilityOperation::UseTool(tool) => Ok(vec![
            field("tool", json_str(&tool.name)),
            field("arguments", tool.arguments.to_string()),
        ]),
        CapabilityOperation::ControlSession(target) => {
            let mut lines = vec![field("action", json_str(target.action.label()))];
            if let Some(session) = &target.session {
                lines.push(field("session", json_str(session.as_str())));
            }
            lines.push(field(
                "workspace",
                json_str(&target.workspace.to_string_lossy()),
            ));
            if let Some(text) = &target.text {
                lines.push(field("text", json_str(text)));
            }
            Ok(lines)
        }
        _ => anyhow::bail!("unsupported capability operation for classifier transcript"),
    }
}

fn format_path_scope(scope: &PathScope) -> anyhow::Result<String> {
    match scope {
        PathScope::PrimaryWorkspace => Ok("primary workspace".into()),
        PathScope::GrantedRoot { root } => Ok(format!("granted root {}", root.to_string_lossy())),
        PathScope::UnrestrictedFilesystem => Ok("unrestricted filesystem".into()),
        _ => anyhow::bail!("unsupported path scope for classifier transcript"),
    }
}

fn record(kind: &str, fields: &[(&str, String)]) -> anyhow::Result<String> {
    let mut parts = vec![json_str(kind)];
    for (name, value) in fields {
        parts.push(format!("{name}={value}"));
    }
    Ok(parts.join(" "))
}

fn field(name: &str, value: String) -> String {
    format!("  {name}: {value}")
}

fn json_str(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".into())
}
