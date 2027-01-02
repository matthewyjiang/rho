use pretty_assertions::assert_eq;

use super::{SavedResults, SubagentManager};
use rho_other_agents::subagent::{RunState, RunStatus};

/// A manager whose run `abc123` of session `session` ended.
fn with_ended_run(root: &std::path::Path) -> SubagentManager {
    let manager = SubagentManager::new(
        crate::tools::sdk_registry::test_host(),
        crate::config::Config::default(),
        root.join("config.toml"),
        root.to_path_buf(),
        crate::app::subagent_pool::SubagentPool::Own,
    );
    let status = RunStatus {
        state: RunState::Ok,
        ..RunStatus::default()
    };
    manager.insert_completed_status_for_test("abc123", "session", status);
    manager
}

// Covers: a result counts as told once the conversation is saved with it, so
// that a daemon which ends then does not have the next one tell it again, and
// not before, so that none is dropped: not as a delivery takes it or puts it
// back, and not on a cut-off turn's save when only a call answered with it,
// which that save may lack. What a delivery the model took holds, it has.
// Owner: delegated runs' delivery.
#[test]
fn a_result_is_told_once_the_conversation_is_saved_with_it() {
    type Take = fn(&SubagentManager);
    type Save = fn(&SubagentManager);
    let whole: Save = |manager| manager.conversation_saved(SavedResults::All);
    let cut_off: Save = |manager| manager.conversation_saved(SavedResults::Notices);
    let nothing: Take = |_| {};
    let reserve: Take = |manager| {
        assert_eq!(manager.take_notifications("session").len(), 1);
    };
    let give_back: Take = |manager| {
        let taken = manager.take_notifications("session");
        manager.restore_notifications(&taken);
    };
    let deliver: Take = |manager| {
        let taken = manager.take_notifications("session");
        manager.delivered(&taken);
        // As a reservation dropped after its commit does.
        manager.restore_notifications(&taken);
    };
    let read: Take = |manager| {
        manager.observe("abc123").unwrap();
    };
    let deliver_and_read: Take = |manager| {
        let taken = manager.take_notifications("session");
        manager.delivered(&taken);
        manager.observe("abc123").unwrap();
    };
    // (what the agent got, the save after it, whether it is told, whether a
    // later turn of this daemon still delivers it)
    let cases = [
        ("nothing", nothing, whole, false, true),
        ("reserved", reserve, whole, false, false),
        ("put back", give_back, whole, false, true),
        ("delivered", deliver, whole, true, false),
        ("delivered, cut off", deliver, cut_off, true, false),
        (
            "delivered, read again, cut off",
            deliver_and_read,
            cut_off,
            true,
            false,
        ),
        ("read", read, whole, true, false),
        ("read, cut off", read, cut_off, false, false),
    ];
    for (name, take, save, told, waits) in cases {
        let root = tempfile::tempdir().unwrap();
        let manager = with_ended_run(root.path());
        let is_told = || manager.kept_children("session")[0].told;

        take(&manager);
        let before = is_told();
        save(&manager);

        assert_eq!(
            (
                before,
                is_told(),
                manager.has_pending_notification("session")
            ),
            (false, told, waits),
            "{name}"
        );
    }
}
