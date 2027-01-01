//! Cards for the calls that act on sessions the daemon has: every action
//! of `session_control`. Results name the session's `title` where it has
//! one; a card names a session by its title, else its short id. A `new`
//! call's card reads as an `agent` call's does, since both start a child:
//! the agent it runs as, then `starting session` or `started session`.

use std::{collections::BTreeMap, path::Path};

use rho_protocol::{
    display::{ToolBody, ToolCard, ToolCardStatus, ToolFact, ToolFamily},
    Ask, InputRequest, JobState, QuestionAsk, QueuePlace, SessionId, TurnOutcome,
};
use serde::{de::DeserializeOwned, Deserialize};
use serde_json::Value;

use super::{body, child_card, quoted_first_line, result, session_arg, short_id, string_arg, Verb};
use crate::agent::agent_display_name_on;
use crate::session::command::{
    params::{
        AnswerResult, ListResult, NamedSessionResult, NewResult, PromptResult, PromptedTurn,
        ReadResult, SteerResult, Titled, WaitResult,
    },
    Action,
};
use crate::{
    presentation::{label::plural, tool_output::strip_escapes},
    tools::session_call::answer::listed,
};
use rho_other_agents::agent_runtime::AgentRuntime;
use rho_other_agents::paths::dir_name;

fn verb(action: Action) -> Verb {
    match action {
        Action::List => Verb::new("listing", "listed"),
        Action::Read => Verb::new("reading", "read"),
        Action::New => Verb::new("starting", "started"),
        Action::Prompt => Verb::new("prompting", "prompted"),
        Action::Steer => Verb::new("steering", "steered"),
        Action::Done => Verb::new("marking done", "marked done"),
        Action::Cancel => Verb::new("cancelling", "cancelled"),
        Action::Wait => Verb::new("waiting on", "waited"),
        Action::Answer => Verb::new("answering", "answered"),
    }
}

/// The card before the result: a new session's (see [`new_card`]), else
/// one naming the session the arguments name, shortened.
pub(super) fn preview_card(action: Action, arguments: &Value, status: ToolCardStatus) -> ToolCard {
    let named = |target: String| {
        ToolCard::new(
            status,
            ToolFamily::Default,
            verb(action).header(status, target),
        )
    };
    match action {
        Action::List => named("sessions".to_owned()),
        Action::New => new_card(arguments, status),
        Action::Read
        | Action::Prompt
        | Action::Steer
        | Action::Done
        | Action::Cancel
        | Action::Wait
        | Action::Answer => named(session_arg(arguments)),
    }
}

/// A `new` call's card, as an `agent` call's: the agent the session runs as,
/// then what the call did, and its first prompt, whose first line leads the
/// facts, since a finished call's card shows its body only when expanded.
/// A session on rho's default agent is named `session`, so the detail says
/// no more than the verb.
fn new_card(arguments: &Value, status: ToolCardStatus) -> ToolCard {
    let did = match status {
        ToolCardStatus::Error => "could not start",
        _ => verb(Action::New).tense(status),
    };
    let (identity, detail) = match agent_label(arguments) {
        Some(agent) => (agent, format!("{did} session")),
        None => ("session".into(), did.to_owned()),
    };
    let prompt = string_arg(arguments, "prompt");
    let mut card = child_card(status, identity, detail, prompt.as_deref());
    if let Some(prompt) = &prompt {
        card.push_fact(ToolFact::Meta {
            text: quoted_first_line(prompt).0,
        });
    }
    card
}

/// What a call's title names after its action where its card's header
/// does not: a new session's first prompt, quoted, then the agent it runs
/// as, since the header's detail is only the verb.
pub(super) fn title_target(action: Action, arguments: &Value) -> Option<String> {
    match action {
        Action::New => {
            let prompt = string_arg(arguments, "prompt").map_or_else(
                || "session".to_owned(),
                |prompt| quoted_first_line(&prompt).0,
            );
            Some(match agent_label(arguments) {
                Some(agent) => format!("{prompt} ({agent})"),
                None => prompt,
            })
        }
        Action::List
        | Action::Read
        | Action::Prompt
        | Action::Steer
        | Action::Done
        | Action::Cancel
        | Action::Wait
        | Action::Answer => None,
    }
}

/// The agent a new session runs as, as a person is shown it: the agent the
/// call names, with the runtime it names, else that runtime's own agent;
/// none for rho's default agent (see [`agent_display_name_on`]).
fn agent_label(arguments: &Value) -> Option<std::borrow::Cow<'_, str>> {
    let runtime = arguments
        .get("runtime")
        .and_then(Value::as_str)
        .and_then(|name| name.parse::<AgentRuntime>().ok())
        .unwrap_or_default();
    let agent = arguments
        .get("agent")
        .and_then(Value::as_str)
        .or(runtime.session_agent())?;
    agent_display_name_on(agent, runtime)
}

/// The card of a call that succeeded with `content`, if it reads as the
/// action's result.
pub(super) fn finished_card(action: Action, arguments: &Value, content: &str) -> Option<ToolCard> {
    let status = ToolCardStatus::Ok;
    let card = |target: String| {
        ToolCard::new(
            status,
            ToolFamily::Default,
            verb(action).header(status, target),
        )
    };
    let meta = |text: String| ToolFact::Meta { text };
    // The session a titled result `T` names, and the result.
    fn titled<T: DeserializeOwned>(
        content: &str,
        session: impl Fn(&T) -> &SessionId,
    ) -> Option<(String, T)> {
        let titled: Titled<T> = result(content)?;
        let name = titled
            .title
            .unwrap_or_else(|| short_id(session(&titled.result).as_str()));
        Some((name, titled.result))
    }
    Some(match action {
        Action::List => list_card(card, listed(content)?, arguments),
        Action::New => {
            let started: NewResult = result(content)?;
            let mut card = new_card(arguments, status);
            let mut place = vec![
                short_id(started.session.as_str()),
                dir_name(&started.workspace),
            ];
            place.extend(
                started
                    .worktree
                    .map(|tree| format!("worktree {}", tree.branch)),
            );
            card.push_fact(meta(place.join(" · ")));
            if let Some(model) = string_arg(arguments, "model") {
                card.push_fact(meta(model));
            }
            card
        }
        Action::Prompt | Action::Steer => {
            let mut card = if action == Action::Steer {
                card(titled(content, |steered: &SteerResult| &steered.session)?.0)
            } else {
                let (name, prompt) = titled(content, |prompt: &PromptResult| &prompt.session)?;
                let mut card = card(name);
                match prompt.turn {
                    PromptedTurn::Started => {}
                    PromptedTurn::Queued => card.push_fact(meta("queued".into())),
                    PromptedTurn::Joined => card.push_fact(meta("joined running turn".into())),
                }
                card
            };
            // NEXT_MAJOR(rho mcp serve): read `prompt` alone once its `text` alias goes.
            let message = string_arg(arguments, "prompt").or_else(|| string_arg(arguments, "text"));
            if let Some(message) = &message {
                card.push_fact(meta(quoted_first_line(message).0));
            }
            push_message_body(&mut card, message);
            card
        }
        Action::Done => card(titled(content, |done: &NamedSessionResult| &done.session)?.0),
        Action::Cancel => {
            let mut card =
                card(titled(content, |cancelled: &NamedSessionResult| &cancelled.session)?.0);
            card.push_fact(meta("its turn was asked to stop".to_owned()));
            card
        }
        Action::Answer => {
            let mut card = card(titled(content, |answered: &AnswerResult| &answered.session)?.0);
            push_answers(&mut card, arguments);
            card
        }
        Action::Read => {
            let (name, window) = titled(content, |read: &ReadResult| &read.session)?;
            let mut card = card(name);
            let mut summary = format!(
                "transcript · chars {}–{} of {}",
                window.start, window.end, window.total_chars
            );
            if window.next_start.is_some() {
                summary.push_str(" · more available");
            }
            card.push_fact(meta(summary));
            // Kept whole: the transcript names the commands the session ran.
            card.body = body(window.text.lines().map(str::to_owned).collect());
            card
        }
        Action::Wait => {
            let (name, waited) = titled(content, |waited: &WaitResult| &waited.session)?;
            wait_card(card, name, waited, arguments)
        }
    })
}

/// A list: how many sessions, a tally of their states and the filters, and
/// a table of them to expand.
fn list_card(card: impl Fn(String) -> ToolCard, listed: ListResult, arguments: &Value) -> ToolCard {
    let count = listed.sessions.len();
    let mut card = card(match count {
        0 => "no sessions".to_owned(),
        count => plural(count, "session"),
    });
    let mut tally: Vec<(&str, usize)> = Vec::new();
    for entry in &listed.sessions {
        let state = state_name(entry.state);
        match tally.iter_mut().find(|(name, _)| *name == state) {
            Some((_, seen)) => *seen += 1,
            None => tally.push((state, 1)),
        }
    }
    let mut facts: Vec<String> = tally
        .into_iter()
        .map(|(state, count)| format!("{count} {state}"))
        .collect();
    if listed.more {
        facts.push("more not listed".to_owned());
    }
    if !facts.is_empty() {
        card.push_fact(ToolFact::Meta {
            text: facts.join(" · "),
        });
    }
    let filters = list_filters(arguments);
    if !filters.is_empty() {
        card.push_fact(ToolFact::Meta {
            text: filters.join(" · "),
        });
    }
    let standings: Vec<String> = listed
        .sessions
        .iter()
        .map(|entry| standing(entry.state, entry.queue.as_ref()))
        .collect();
    let state_width = standings
        .iter()
        .map(|standing| standing.chars().count())
        .max()
        .unwrap_or_default();
    let ids: Vec<String> = listed
        .sessions
        .iter()
        .map(|entry| short_id(entry.session.as_str()))
        .collect();
    let id_width = ids
        .iter()
        .map(|id| id.chars().count())
        .max()
        .unwrap_or_default();
    let rows = listed
        .sessions
        .iter()
        .zip(&standings)
        .zip(&ids)
        .map(|((entry, standing), id)| {
            let title = entry.title.as_deref().unwrap_or("untitled");
            let place = match &entry.worktree {
                Some(tree) => format!("worktree {}", tree.branch),
                None => dir_name(&entry.workspace),
            };
            format!(
                "{standing:state_width$}  {id:id_width$}  {:40}  {place}",
                super::truncate(title, 40),
            )
            .trim_end()
            .to_owned()
        });
    card.body = body(rows.collect());
    card
}

/// The filters a list's arguments set, as the card shows them.
fn list_filters(arguments: &Value) -> Vec<String> {
    let mut filters = Vec::new();
    if let Some(workspace) = string_arg(arguments, "workspace") {
        filters.push(format!("in {}", dir_name(Path::new(&workspace))));
    }
    let state = arguments
        .get("state")
        .and_then(|state| JobState::deserialize(state).ok());
    if let Some(state) = state {
        filters.push(format!("only {}", state_name(state)));
    }
    if let Some(opener) = string_arg(arguments, "opened_by") {
        filters.push(format!("opened by {opener}"));
    }
    if arguments.get("hide_idle").and_then(Value::as_bool) == Some(true) {
        filters.push("idle hidden".to_owned());
    }
    filters
}

/// A wait: the session and how it stands in the header, then what it
/// answered, failed with, or asks.
fn wait_card(
    card: impl Fn(String) -> ToolCard,
    name: String,
    waited: WaitResult,
    arguments: &Value,
) -> ToolCard {
    let standing = if !waited.done {
        match waited.state {
            JobState::Queued => standing(waited.state, waited.queue.as_ref()),
            _ => "still running".to_owned(),
        }
    } else {
        match waited.inputs.first().map(|input| &input.ask) {
            Some(Ask::Question(_)) => "needs an answer",
            Some(Ask::Approval(_) | Ask::PlanApproval(_)) => "needs approval",
            Some(Ask::Secret(_) | Ask::SessionSecret(_)) => "needs a secret",
            Some(_) | None => state_name(waited.state),
        }
        .to_owned()
    };
    let mut card = card(format!("{name} · {standing}"));
    let mut lines = Vec::new();
    match &waited.outcome {
        Some(TurnOutcome::Answered { text, .. }) => push_answer(&mut card, &mut lines, text),
        Some(TurnOutcome::MaxSteps { text }) => {
            card.push_fact(ToolFact::Meta {
                text: "stopped at its step limit".to_owned(),
            });
            push_answer(&mut card, &mut lines, text);
        }
        Some(TurnOutcome::Failed { error }) => {
            let message = strip_escapes(&error.message);
            let first = message.lines().next().unwrap_or_default();
            card.push_fact(ToolFact::Error {
                text: super::truncate(first, 160),
            });
            lines.extend(message.lines().map(str::to_owned));
        }
        Some(TurnOutcome::TimedOut { timeout_ms }) => card.push_fact(ToolFact::Meta {
            text: format!("timed out after {}s", timeout_ms / 1000),
        }),
        // No turn ended yet; `Cancelled`, which the header says; or
        // `Unknown` and outcomes a newer daemon sends, which it cannot.
        _ => {}
    }
    for input in &waited.inputs {
        push_input(&mut card, &mut lines, input);
    }
    if !waited.done && waited.outcome.is_none() {
        let waited_for = arguments.get("timeout_secs").and_then(Value::as_u64);
        card.push_fact(ToolFact::Meta {
            text: match waited_for {
                Some(secs) => format!("no answer yet after {secs}s"),
                None => "no answer yet".to_owned(),
            },
        });
    }
    card.body = body(lines);
    card
}

/// A final answer: its first line on the card, all of it to expand.
fn push_answer(card: &mut ToolCard, body: &mut Vec<String>, text: &str) {
    let text = strip_escapes(text);
    let first = text.lines().map(str::trim).find(|line| !line.is_empty());
    if let Some(first) = first {
        card.push_fact(ToolFact::Meta {
            text: super::truncate(first, 160),
        });
    }
    push_section(body, text.trim().lines().map(str::to_owned));
}

/// What a session waits on: a question's summary on the card and its
/// questions and choices to expand, or the approval it waits for.
fn push_input(card: &mut ToolCard, body: &mut Vec<String>, input: &InputRequest) {
    let text = match &input.ask {
        Ask::Question(ask) => {
            push_section(body, question_lines(ask));
            format!(
                "asks \"{}\" · {} · request {}",
                ask.title,
                plural(ask.questions.len(), "question"),
                input.id
            )
        }
        Ask::Approval(ask) if ask.reason.is_empty() => "waits for a person to approve".to_owned(),
        Ask::Approval(ask) => {
            let reason = strip_escapes(&ask.reason);
            let first = reason.lines().next().unwrap_or_default();
            format!(
                "waits for a person to approve: {}",
                super::truncate(first, 160)
            )
        }
        Ask::PlanApproval(_) => "waits for a person to approve its plan".to_owned(),
        Ask::Secret(ask) => format!(
            "waits for a person to give {} for MCP server {}",
            ask.name, ask.server
        ),
        Ask::SessionSecret(ask) => {
            format!("waits for a person to give {} for its commands", ask.name)
        }
        // `Unknown`, or an ask a newer daemon sends.
        _ => "waits for a person".to_owned(),
    };
    card.push_fact(ToolFact::Meta { text });
}

/// A question ask's reason, then its questions, each with its choices, the
/// default marked.
fn question_lines(ask: &QuestionAsk) -> Vec<String> {
    // Why it asks, which a person needs to choose.
    let mut lines: Vec<String> = ask
        .reason
        .iter()
        .flat_map(|reason| reason.lines())
        .map(str::to_owned)
        .collect();
    for question in &ask.questions {
        let label = question.header.as_deref().unwrap_or(&question.id);
        lines.push(format!("{label}: {}", question.prompt));
        let defaults = question
            .default
            .as_ref()
            .map_or(&[][..], |default| default.values.as_slice());
        for choice in &question.choices {
            let default = if defaults.contains(&choice.value) {
                " (default)"
            } else {
                ""
            };
            lines.push(format!("  • {}{default}", choice.label));
        }
    }
    lines
}

/// Appends `lines` to `body`, a blank line apart from what it holds.
fn push_section(body: &mut Vec<String>, lines: impl IntoIterator<Item = String>) {
    if !body.is_empty() {
        body.push(String::new());
    }
    body.extend(lines);
}

/// The whole message a call sent, to expand, when its quoted first line
/// left some out.
fn push_message_body(card: &mut ToolCard, message: Option<String>) {
    if let Some(message) = message.filter(|message| quoted_first_line(message).1) {
        card.body = ToolBody::Lines(message.lines().map(str::to_owned).collect());
    }
}

/// An answer's answers, `question: value, value` each, on one line, with
/// all of them to expand when that line left some out; or that it declined.
fn push_answers(card: &mut ToolCard, arguments: &Value) {
    let answers = arguments
        .get("answers")
        .and_then(|answers| BTreeMap::<String, Vec<String>>::deserialize(answers).ok());
    let Some(answers) = answers else {
        card.push_fact(ToolFact::Meta {
            text: "declined".to_owned(),
        });
        return;
    };
    let answers: Vec<String> = answers
        .iter()
        .map(|(question, values)| format!("{question}: {}", values.join(", ")))
        .collect();
    let whole = answers.join(" · ");
    let shown = super::truncate(&whole, 120);
    let cut = shown != whole;
    card.push_fact(ToolFact::Meta { text: shown });
    if cut {
        card.body = body(
            answers
                .iter()
                .flat_map(|answer| answer.lines())
                .map(str::to_owned)
                .collect(),
        );
    }
}

/// A session's state as cards say it, with its turn's place in line for
/// the agent budget while it is queued.
fn standing(state: JobState, queue: Option<&QueuePlace>) -> String {
    match queue {
        Some(place) => format!("{} #{}", state_name(state), place.position),
        None => state_name(state).to_owned(),
    }
}

/// A session state as cards say it.
fn state_name(state: JobState) -> &'static str {
    match state {
        JobState::Idle => "idle",
        JobState::Queued => "queued",
        JobState::Running => "running",
        JobState::WaitingForInput => "needs input",
        JobState::Completed => "completed",
        JobState::Failed => "failed",
        JobState::Cancelled => "cancelled",
        JobState::TimedOut => "timed out",
        JobState::Interrupted => "interrupted",
        // `Unknown`, or a state a newer daemon sends.
        _ => "unknown",
    }
}
