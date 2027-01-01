use std::{sync::Arc, time::Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use pretty_assertions::assert_eq;
use ratatui::layout::Rect;
use rho_protocol::{
    ApprovalAsk, ApprovalSource, Ask, BotAction, BotApproval, BotWork, JobState, Operation,
    PermissionMode,
};

use super::{
    super::{nodes::tests::job, Scope, SessionsView},
    Letters,
};
use crate::tui::request_focus::KEY_HOLD;
use rho_daemon_link::daemon_client::Daemon;

/// The list with one session, where the bot asks for work that is `task`.
fn asking_for(task: &str) -> SessionsView {
    let app = crate::tui::tests::test_app();
    let mut view = SessionsView::new(
        Scope::All,
        Arc::new(Daemon::for_frontend_if_running()),
        /*followed*/ None,
        app.info.session.daemon.launch().clone(),
        app.sessions_leftovers.outlet(),
    );
    let mut asks = job("chat", None, JobState::WaitingForInput, 1);
    let work = BotWork::new("~/shop", task, PermissionMode::Bypass);
    asks.live.as_mut().unwrap().inputs[0].ask = Ask::Approval(ApprovalAsk {
        source: ApprovalSource::Rho,
        operation: Operation::Bot(BotApproval::new(BotAction::StartWork(work), None)),
        reason: format!("john asks for work.\nTask:\n{task}"),
    });
    view.jobs = vec![asks];
    view.rebuild();
    view.select_row(0);
    view.letters = Letters::Act;
    view
}

// Covers: the private chat of this machine's bot ended or renamed from the
// list, which is there only to open and answer it
// Owner: sessions list (unit).
#[tokio::test]
async fn the_bots_chat_is_only_opened_and_answered() {
    let mut view = asking_for("    Fix it");
    let mut opens_dialog = |is_bot_chat: bool| {
        view.nodes[0].talk = is_bot_chat.then_some(super::super::nodes::Talk::Chat);
        [KeyCode::Char('r'), KeyCode::Char('n'), KeyCode::Delete].map(|code| {
            view.act_key(KeyEvent::new(code, KeyModifiers::NONE));
            view.dialog.take().is_some()
        })
    };
    assert_eq!(opens_dialog(true), [false; 3]);
    assert_eq!(opens_dialog(false), [true; 3]);
}

// Covers: work allowed in the sessions list by a person who can't see all of
// its task there, or before the list has drawn it; a refusal that has to wait
// for more than that
// Owner: sessions list (unit).
#[tokio::test]
async fn work_is_allowed_only_where_all_of_its_task_shows() {
    let long: String = (0..60).map(|line| format!("    step {line}\n")).collect();
    // The test ends before a request it makes is under way.
    let answers = |task: &str, is_drawn: bool, key: char| {
        let mut view = asking_for(task);
        if is_drawn {
            let long_ago = Instant::now() - KEY_HOLD * 2;
            view.list_frame(Rect::new(0, 0, 31, 20), long_ago);
        }
        view.act_key(KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE));
        view.answered.len()
    };
    assert_eq!(
        [
            answers("    Fix it", true, 'y'),
            answers("    Fix it", false, 'y'),
            answers(&long, true, 'y'),
            answers(&long, true, 'd'),
        ],
        [1, 0, 0, 1]
    );
}
