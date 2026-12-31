use pretty_assertions::assert_eq;

use rho_other_agents::permission::PermissionMode;

use super::{save, ChildChoice};
use rho_other_agents::agent_runtime::AgentRuntime;
use rho_sessions::app::session_runtime::{StartedMode, StartedSessionDefaults, StartedSessions};
use rho_sessions::session::child_choice::SavedChoice;

/// What a session folder holds before it is read.
#[derive(Debug)]
enum Folder<'a> {
    Saved(&'a StartedSessionDefaults),
    Empty,
    Holds(&'a str),
    NotAFile,
}

// Covers: what an agent session's folder keeps for the sessions it starts
// reads back as the choice it saved, nothing chosen without the file, and
// refuses every session started under it when the file does not read, as
// a newer rho's record or a path that is no file.
// Owner: acp_turns/started.rs.
#[test]
fn a_folder_reads_back_its_choice_and_fails_closed() {
    let chosen = StartedSessionDefaults {
        permission_mode: Some(StartedMode::Known(PermissionMode::Plan)),
        runtime: AgentRuntime::ClaudeCli,
        model: None,
        reasoning: Some(rho_sdk::ReasoningLevel::High),
    };
    let newer = r#"{"permission_mode":"plan","x":1}"#;
    let cases = [
        (
            Folder::Saved(&chosen),
            Some(StartedSessions::Chosen(chosen.clone())),
        ),
        (Folder::Empty, None),
        (
            Folder::Holds(newer),
            Some(StartedSessions::Unreadable(Some(newer.to_owned()))),
        ),
        (Folder::NotAFile, Some(StartedSessions::Unreadable(None))),
    ];
    let mut read_back = Vec::new();
    let mut expected = Vec::new();
    for (folder, want) in cases {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("started_sessions.json");
        match folder {
            Folder::Saved(chosen) => save(
                dir.path(),
                &ChildChoice::Own(StartedSessions::Chosen(chosen.clone())),
            )
            .unwrap(),
            Folder::Empty => {}
            Folder::Holds(record) => std::fs::write(&file, record).unwrap(),
            Folder::NotAFile => std::fs::create_dir(&file).unwrap(),
        }
        read_back.push((
            format!("{folder:?}"),
            SavedChoice::in_folder(dir.path())
                .map(|choice| choice.map(|c| ChildChoice::from_saved(c).local()))
                .unwrap_or(Some(StartedSessions::Unreadable(None))),
        ));
        expected.push((format!("{folder:?}"), want));
    }

    assert_eq!(read_back, expected);
}
