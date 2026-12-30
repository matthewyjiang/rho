//! Background results delivered at one turn boundary, rendered once for both
//! the model and the transcript.
//!
//! The TUI and the headless hosts (ACP, `rho run`) deliver the same finished
//! work: subagent messages and results, workflows, and background processes.
//! Rendering both views here keeps the saved display rows describing exactly
//! the input the model received, whichever host delivered it.

use crate::{
    app::{
        boundary_sources::Reserved,
        lost_processes::{self, LostProcess},
        lost_subagents::{self, SubagentEnd},
        lost_work::LostBatch,
        subagent_messaging::{NoticeDelivery, SubagentNotice},
    },
    display_transcript::{DisplayRow, DisplayTranscript, NotificationRow},
    notification_info::notification_item,
    tools::agent::{SubagentManager, SubagentNotification},
};
use rho_other_agents::subagent::RunState;
use rho_protocol::{
    display::{
        NotificationCard, NotificationDelivery, NotificationOutcome, NotificationPreview,
        NotificationSubject, NotificationTone, NotificationVisibility,
    },
    BackgroundStatus, SessionId,
};
use rho_pull_requests::News;

fn pull_request_row(news: &News) -> NotificationRow {
    let (card, subject, events) = news.notification();
    let items = events
        .into_iter()
        .map(|(outcome, tone, text)| notification_item(outcome, tone, subject.clone(), text))
        .collect();
    NotificationRow::typed(card, subject, items)
}

/// Finished background work drained for one boundary.
pub(crate) struct BoundaryResults<'a> {
    /// What the session's subagents told it before they finished.
    pub(crate) notices: &'a [SubagentNotice],
    /// The results the boundary took, one batch per source, in the order
    /// the model reads them.
    pub(crate) reserved: &'a [Reserved],
}

/// Model input sections and display rows for one boundary, in delivery order.
/// Hosts may append their own sections before joining them.
pub(crate) struct BoundaryMessage {
    pub(crate) model: Vec<String>,
    pub(crate) rows: Vec<DisplayRow>,
}

impl BoundaryMessage {
    /// `None` when nothing was delivered.
    pub(crate) fn finish(self) -> Option<(String, DisplayTranscript)> {
        (!self.model.is_empty()).then(|| (self.model.join("\n\n"), DisplayTranscript(self.rows)))
    }
}

impl BoundaryResults<'_> {
    /// Renders every result. `manager` resolves subagent task titles so saved
    /// and live cards name the same task.
    pub(crate) fn render(&self, manager: Option<&SubagentManager>) -> BoundaryMessage {
        let mut model = Vec::new();
        let mut rows = Vec::new();
        if !self.notices.is_empty() {
            model.push(format!(
                "Earlier child messages in send order. Any terminal result below supersedes that child's planning and progress; preserve substantive findings.\n\n{}",
                crate::app::subagent_messaging::notice_prompt(self.notices),
            ));
            for notice in self.notices {
                let event = match notice.delivery {
                    NoticeDelivery::NextTurn => AgentEvent::Update,
                    NoticeDelivery::ParentActionRequired => AgentEvent::ActionRequired,
                };
                let run = CardRun::known(
                    manager,
                    &notice.run_id,
                    &notice.agent_id,
                    /*title*/ None,
                );
                rows.push(DisplayRow::Notification(Box::new(agent_row(
                    run,
                    event,
                    notice.message.clone(),
                ))));
            }
        }
        for reserved in self.reserved.iter().filter(|reserved| !reserved.is_empty()) {
            match reserved {
                Reserved::Subagents(_, notifications) => {
                    model.push(crate::tools::agent::notification_prompt(notifications));
                    for notification in notifications {
                        let snapshot = &notification.snapshot;
                        let run = CardRun::known(
                            manager,
                            &snapshot.id,
                            &snapshot.agent_id,
                            snapshot.title.as_deref(),
                        );
                        rows.push(DisplayRow::Notification(Box::new(subagent_result_row(
                            run,
                            notification,
                        ))));
                    }
                }
                Reserved::Workflows(_, notifications) => {
                    model.push(crate::tools::workflow_tracker::notification_prompt(
                        notifications,
                    ));
                    rows.extend(notifications.iter().map(|notification| {
                        DisplayRow::Notification(Box::new(notification.row()))
                    }));
                }
                Reserved::Processes(_, notifications) => {
                    model.push(crate::tools::process::notification_prompt(notifications));
                    rows.extend(notifications.iter().map(|notification| {
                        DisplayRow::Notification(Box::new(notification.row()))
                    }));
                }
                Reserved::LostWork(_, lost) => {
                    let cards = lost_work(lost, &mut model);
                    rows.extend(
                        cards
                            .into_iter()
                            .map(|row| DisplayRow::Notification(Box::new(row))),
                    );
                }
                Reserved::Surfaces(_, actions) => {
                    for crate::tools::ui::SurfaceAction {
                        surface, action, ..
                    } in actions
                    {
                        model.push(format!(
                            "The user acted on surface `{surface}`, which the `ui` tool showed. The A2UI action:\n\n{action}"
                        ));
                    }
                    rows.push(DisplayRow::Notification(Box::new(
                        crate::tools::ui::answered_row(actions),
                    )));
                }
                Reserved::PullRequests(inbox, news) => {
                    model.push(crate::app::pull_request_news::prompt(
                        &news.news,
                        news.dropped,
                        inbox.may_watch(),
                    ));
                    rows.extend(
                        news.news
                            .iter()
                            .map(|news| DisplayRow::Notification(Box::new(pull_request_row(news)))),
                    );
                }
                Reserved::Triggers(_, runs) => {
                    model.push(runs.prompt());
                    rows.extend(
                        runs.rows()
                            .map(|row| DisplayRow::Notification(Box::new(row))),
                    );
                }
                Reserved::Peers(_, notices) => {
                    model.push(notices.prompt());
                    rows.extend(
                        notices
                            .rows()
                            .into_iter()
                            .map(|row| DisplayRow::Notification(Box::new(row))),
                    );
                }
                Reserved::Answers(_, answers) => {
                    model.push(answers.prompt());
                    rows.extend(
                        answers
                            .answers()
                            .map(|answer| DisplayRow::Notification(Box::new(answer.row()))),
                    );
                }
            }
        }
        BoundaryMessage { model, rows }
    }
}

/// Adds what the model reads of `lost` to `model`; a card for each piece.
fn lost_work(lost: &LostBatch, model: &mut Vec<String>) -> Vec<NotificationRow> {
    let (processes, subagents) = (lost.processes(), lost.subagents());
    let results: Vec<_> = subagents
        .iter()
        .filter_map(|subagent| match subagent.end {
            SubagentEnd::Finished(state) => Some((subagent.result(state), subagent.kept_in())),
            SubagentEnd::ByDaemon | SubagentEnd::OutOfSight => None,
        })
        .collect();
    if !processes.is_empty() {
        model.push(lost_processes::prompt(&processes));
    }
    model.extend(lost_subagents::cut_off_prompt(&subagents));
    if !results.is_empty() {
        model.push(crate::tools::agent::lost_results_prompt(&results));
    }
    let subagents = subagents.into_iter().map(|subagent| {
        let run = CardRun {
            id: &subagent.run,
            agent: subagent.agent_id(),
            task: subagent.task.clone(),
            session: subagent.session.clone(),
        };
        match subagent.end {
            SubagentEnd::Finished(state) => subagent_result_row(run, &subagent.result(state)),
            SubagentEnd::OutOfSight => agent_row(run, AgentEvent::LostWithDaemon, String::new()),
            SubagentEnd::ByDaemon => agent_row(run, AgentEvent::EndedWithDaemon, String::new()),
        }
    });
    let processes = processes.into_iter().map(LostProcess::row);
    let workflows = lost.workflows().map(|(run, status)| {
        let (row, text) = workflow_row(run, status);
        model.push(text);
        row
    });
    processes.chain(subagents).chain(workflows).collect()
}

fn workflow_row(run: &str, status: BackgroundStatus) -> (NotificationRow, String) {
    let (outcome, tone, body) = match status {
        BackgroundStatus::Cancelled => (
            NotificationOutcome::Cancelled,
            NotificationTone::Neutral,
            "The workflow was cancelled. Use workflow resume to continue.",
        ),
        BackgroundStatus::Completed => (
            NotificationOutcome::Completed,
            NotificationTone::Success,
            "The workflow completed. Use workflow status for results.",
        ),
        BackgroundStatus::Failed => (
            NotificationOutcome::Failed,
            NotificationTone::Error,
            "The workflow failed. Check workflow status before resuming.",
        ),
        _ => (
            NotificationOutcome::Interrupted,
            NotificationTone::Warning,
            "The daemon ended during the workflow. Check status and make sure no step \
             process is still running before using workflow resume with recover_uncertain: true.",
        ),
    };
    let text = format!("[workflow notification]\nrun_id: {run}\n{body}");
    let card = NotificationCard {
        title: format!("Workflow {run}"),
        sender: "workflow".into(),
        recipient: "parent".into(),
        delivery: NotificationDelivery::Received,
        tone,
        preview: NotificationPreview::Truncated,
        visibility: NotificationVisibility::Conversation,
        reference: Some(run.into()),
        subtitle: None,
        body: body.into(),
        output: None,
        details: Vec::new(),
    };
    let subject = NotificationSubject::Workflow { run: run.into() };
    (NotificationRow::single(card, subject, outcome), text)
}

fn subagent_result_row(run: CardRun<'_>, notification: &SubagentNotification) -> NotificationRow {
    let snapshot = &notification.snapshot;
    let event = match snapshot.status.state {
        RunState::Queued | RunState::Starting | RunState::Running => AgentEvent::Update,
        RunState::Ok => AgentEvent::Completed,
        RunState::Error => AgentEvent::Failed,
        RunState::Stopped => AgentEvent::Stopped,
    };
    let body = snapshot
        .status
        .error
        .iter()
        .chain(snapshot.status.result.iter())
        .cloned()
        .collect::<Vec<_>>()
        .join("\n\n");
    let mut row = agent_row(run, event, body);
    row.card.details.push(format!(
        "elapsed: {:.1}s · turns: {}",
        snapshot.elapsed.as_secs_f64(),
        snapshot.status.turns
    ));
    if let Some(model) = crate::model_identity::PromptModel::from_run_status(&snapshot.status) {
        row.card
            .details
            .push(format!("model: {}", model.describe()));
    }
    row
}

/// Agent-specific policy becomes explicit, generic display data at this boundary.
enum AgentEvent {
    Update,
    ActionRequired,
    Completed,
    Failed,
    Stopped,
    EndedWithDaemon,
    LostWithDaemon,
}

/// The run a card is about.
struct CardRun<'a> {
    id: &'a str,
    agent: &'a str,
    task: String,
    /// Its own session, which lets a client open it.
    session: Option<rho_sdk::SessionId>,
}

impl<'a> CardRun<'a> {
    /// Run `id`, shown as `title`, else as `manager` names it.
    fn known(
        manager: Option<&SubagentManager>,
        id: &'a str,
        agent: &'a str,
        title: Option<&str>,
    ) -> Self {
        let identity = manager.and_then(|manager| manager.task_identity(id));
        let task = title
            .filter(|title| !title.trim().is_empty())
            .map(str::to_owned)
            .or_else(|| identity.as_ref().map(|identity| identity.task.clone()))
            .unwrap_or_else(|| "Delegated task".into());
        Self {
            id,
            agent,
            task,
            session: identity.and_then(|identity| identity.session),
        }
    }
}

/// A subagent's card, typed as one item about its run.
fn agent_row(run: CardRun<'_>, event: AgentEvent, body: String) -> NotificationRow {
    let CardRun {
        id: run_id,
        agent: sender,
        task,
        session,
    } = run;
    let (label, tone, preview, outcome) = match event {
        AgentEvent::Update => (
            "Update",
            NotificationTone::Accent,
            NotificationPreview::Truncated,
            NotificationOutcome::Update,
        ),
        AgentEvent::ActionRequired => (
            "Action requested",
            NotificationTone::Warning,
            NotificationPreview::Full,
            NotificationOutcome::ActionRequested,
        ),
        AgentEvent::Completed => (
            "Completed",
            NotificationTone::Success,
            NotificationPreview::Truncated,
            NotificationOutcome::Completed,
        ),
        AgentEvent::Failed => (
            "Failed",
            NotificationTone::Error,
            NotificationPreview::Full,
            NotificationOutcome::Failed,
        ),
        AgentEvent::Stopped => (
            "Stopped",
            NotificationTone::Accent,
            NotificationPreview::Truncated,
            NotificationOutcome::Stopped,
        ),
        AgentEvent::EndedWithDaemon => (
            "Ended with the daemon",
            NotificationTone::Warning,
            NotificationPreview::Truncated,
            NotificationOutcome::Interrupted,
        ),
        AgentEvent::LostWithDaemon => (
            "Lost with the daemon",
            NotificationTone::Warning,
            NotificationPreview::Truncated,
            NotificationOutcome::Interrupted,
        ),
    };
    let title = format!("{label} · {task}");
    let subject = NotificationSubject::Subagent {
        run: run_id.to_owned(),
        session: session.map(|session| SessionId::new(session.to_string())),
    };
    let card = NotificationCard {
        title,
        sender: sender.into(),
        recipient: "parent".into(),
        delivery: NotificationDelivery::Received,
        tone,
        preview,
        visibility: NotificationVisibility::Conversation,
        reference: Some(run_id.into()),
        subtitle: None,
        body,
        output: None,
        details: vec![format!("task: {task}")],
    };
    NotificationRow::single(card, subject, outcome)
}

#[cfg(test)]
#[path = "boundary_results_tests.rs"]
mod tests;
