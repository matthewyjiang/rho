use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;
use crate::methods::{DaemonId, JobState, SessionAddress};

// Covers: a listed session travels with its absent optionals left out, and
// one of another machine with what started it, so
// ACP's session/list and the TUI's hub read one shape (#1670, #1667).
// Owner: protocol wire contract.
#[test]
fn a_session_list_page_round_trips_through_its_wire_form() {
    let mac = DaemonId::new("1b4e28ba-2fa1-11d2-883f-0016d3cca427").unwrap();
    let mut full =
        SessionSummary::new(SessionId::new("s2"), "/w/app", 1_792_000_001, 1_792_133_984);
    full.added_dirs = vec!["/w/lib".into()];
    full.title = Some("Fix login".into());
    full.first_user_message = Some("fix the login bug".into());
    full.last_user_message = Some("now add a test".into());
    full.agent = Some("worker".into());
    full.engine = AgentRuntime::ClaudeCli;
    full.started_by = Some(Starter::Session {
        machine: None,
        session: SessionId::new("s1"),
    });
    full.mark = Some(SessionMark::Done { at: 1_792_133_990 });
    let bare = SessionSummary::new(SessionId::new("s1"), "/w/app", 1_792_000_000, 1_792_000_000);
    let mut page = SessionListResponse::new(vec![full, bare], Some("opaque".into()));
    page.remote = vec![RemoteSessionSummary::new(
        SessionAddress::new(mac.clone(), SessionId::new("s3")),
        "workstation",
        Starter::OutsideAgent {
            machine: None,
            via: Some("grok".into()),
        },
        "/w".into(),
        7,
    )
    .heard(Some("Fix it".into()), Some(JobState::Running))];
    let wire = json!({
        "sessions": [
            {
                "session": "s2",
                "cwd": "/w/app",
                "added_dirs": ["/w/lib"],
                "title": "Fix login",
                "first_user_message": "fix the login bug",
                "last_user_message": "now add a test",
                "updated_at": 1_792_133_984,
                "created_at": 1_792_000_001,
                "agent": "worker",
                "engine": "claude-cli",
                "started_by": {"kind": "session", "session": "s1"},
                "mark": {"kind": "done", "at": 1_792_133_990},
            },
            {
                "session": "s1",
                "cwd": "/w/app",
                "added_dirs": [],
                "updated_at": 1_792_000_000,
                "created_at": 1_792_000_000,
                "engine": "rho",
            },
        ],
        "next_cursor": "opaque",
        "remote": [{
            "address": {"machine": mac, "session": "s3"},
            "machine": "workstation",
            "started_by": {"kind": "outside_agent", "via": "grok"},
            "cwd": "/w",
            "title": "Fix it",
            "state": "running",
            "updated_at": 7,
        }],
    });
    assert_eq!(serde_json::to_value(&page).unwrap(), wire);
    assert_eq!(
        serde_json::from_value::<SessionListResponse>(wire).unwrap(),
        page
    );
}

// Covers: a search page's wire form, which rho-ui's fake daemon builds and
// its client reads: highlights as `{start,end}` byte ranges, locations
// tagged by `kind`, and absent optionals and a false `indexing` left out.
// Owner: protocol wire contract.
#[test]
// Highlights are a list of byte ranges; one match is a list of one.
#[allow(clippy::single_range_in_vec_init)]
fn a_search_page_round_trips_through_its_wire_form() {
    let mut session =
        SessionSummary::new(SessionId::new("s1"), "/w/app", 1_792_133_000, 1_792_133_984);
    session.title = Some("Fix login".into());
    let page = SessionSearchResponse::new(
        vec![SessionSearchHit::new(
            session,
            3,
            vec![
                SearchExcerpt::new(
                    ExcerptRole::User,
                    "fix the login bug",
                    vec![4..7, 8..13],
                    Some(SearchLocation::Message {
                        id: MessageId::new("saved-n1-0-0"),
                    }),
                    Some(1_792_133_000),
                ),
                SearchExcerpt::new(
                    ExcerptRole::ToolError,
                    "login: not found",
                    vec![0..5],
                    Some(SearchLocation::ToolCall {
                        id: ToolCallId::new("call_1#2"),
                    }),
                    None,
                ),
                SearchExcerpt::new(ExcerptRole::Agent, "login", vec![0..5], None, None),
            ],
        )],
        Some("opaque".into()),
        7,
        false,
    );
    let wire = json!({
        "sessions": [{
            "session": {
                "session": "s1",
                "cwd": "/w/app",
                "added_dirs": [],
                "title": "Fix login",
                "updated_at": 1_792_133_984,
                "created_at": 1_792_133_000,
                "engine": "rho",
            },
            "matching_messages": 3,
            "excerpts": [
                {
                    "role": "user",
                    "text": "fix the login bug",
                    "highlights": [{"start": 4, "end": 7}, {"start": 8, "end": 13}],
                    "at": {"kind": "message", "id": "saved-n1-0-0"},
                    "saved_at": 1_792_133_000,
                },
                {
                    "role": "tool_error",
                    "text": "login: not found",
                    "highlights": [{"start": 0, "end": 5}],
                    "at": {"kind": "tool_call", "id": "call_1#2"},
                },
                {"role": "agent", "text": "login", "highlights": [{"start": 0, "end": 5}]},
            ],
        }],
        "next_cursor": "opaque",
        "total": 7,
    });
    assert_eq!(serde_json::to_value(&page).unwrap(), wire);
    assert_eq!(
        serde_json::from_value::<SessionSearchResponse>(wire).unwrap(),
        page
    );
}
