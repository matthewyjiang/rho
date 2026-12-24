use pretty_assertions::assert_eq;
use rho_protocol::{ChildInfo, ChildRole, JobId, JobKind, JobSummary, SessionId};

use super::Tree;

/// A job of session `id`, started by job `parent` as `role`, with `agent`.
fn job(id: &str, started: Option<(&str, ChildRole, &str)>) -> JobSummary {
    let kind = match started {
        Some((_, ChildRole::Delegated, _)) => "subagent",
        _ => "session",
    };
    let mut job: JobSummary = serde_json::from_value(serde_json::json!({
        "id": format!("job-{id}"),
        "kind": kind,
        "state": "completed",
        "workspace": "/w",
        "session": id,
        "created_at": 0,
        "updated_at": 0,
    }))
    .unwrap();
    if let Some((parent, role, agent)) = started {
        job.parent = Some(JobId::new(format!("job-{parent}")));
        let mut child = ChildInfo::new(role).titled(format!("title {id}"));
        child.agent = Some(agent.into());
        job.child = Some(child);
    }
    job
}

// Covers: a session at some depth, or one a subagent started, is left out;
// another lead's work or an unrelated session is taken in; a workstream's
// sessions don't name it.
// Owner: pure logic.
#[test]
fn has_every_session_under_the_top_but_another_leads() {
    use ChildRole::{Delegated, Started};
    let jobs = [
        job("top", None),
        job("stream", Some(("top", Started, "orchestrator"))),
        job("other", None),
        job("worker", Some(("stream", Started, "pr-worker"))),
        job("deep", Some(("worker", Started, "default"))),
        job("helper", Some(("top", Delegated, "explorer"))),
        job("helped", Some(("helper", Started, "pr-worker"))),
        job("lead", Some(("top", Started, "lead"))),
        job("leads-own", Some(("lead", Started, "pr-worker"))),
        job("elsewhere", Some(("other", Started, "pr-worker"))),
    ];
    assert_eq!(jobs[5].kind, JobKind::Subagent);
    let tree = Tree::of(&SessionId::new("top"), &jobs);
    let members: Vec<_> = tree
        .members
        .iter()
        .map(|member| {
            let stream = member
                .stream
                .map(|stream| tree.members[stream].session.as_str());
            (member.session.as_str(), member.depth, stream)
        })
        .collect();
    assert_eq!(
        members,
        [
            ("top", 0, None),
            ("helped", 1, Some("helped")),
            ("stream", 1, Some("stream")),
            ("worker", 2, Some("stream")),
            ("deep", 3, Some("stream")),
        ]
    );
    assert_eq!(tree.leads, ["title lead"]);
}
