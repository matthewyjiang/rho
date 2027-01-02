use std::{sync::Arc, time::Instant};

use crossterm::event::KeyCode;
use pretty_assertions::assert_eq;
use ratatui::layout::Rect;
use rho_protocol::{
    ApprovalAsk, ApprovalSource, Ask, BotAction, BotApproval, BotWork, JobState, Operation,
    PermissionMode,
};

use super::{
    super::{nodes::tests::job, Scope, SessionsView},
    Confirm, Do, Letters,
};
use crate::tui::{
    panels::{
        tests::{assert_one_meaning_per_key, pressing},
        Panel,
    },
    request_focus::KEY_HOLD,
    session_states::SessionState,
};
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
async fn new_belongs_to_the_list_but_bot_rows_cannot_be_renamed_or_deleted() {
    let opens_dialog = |is_bot_chat: bool, code: KeyCode| {
        let mut view = asking_for("    Fix it");
        view.nodes[0].talk = is_bot_chat.then_some(super::super::nodes::Talk::Chat);
        // Nothing asks any more.
        view.nodes[0].ask = None;
        view.nodes[0].state = SessionState::Done;
        view.nodes[0].project_path.clear();
        pressing(view, code)
    };
    for code in [KeyCode::Char('r'), KeyCode::Char('m'), KeyCode::Delete] {
        assert!(opens_dialog(true, code).dialog.is_none(), "{code:?}");
        assert!(opens_dialog(false, code).dialog.is_some(), "{code:?}");
    }
    let view = opens_dialog(true, KeyCode::Char('n'));
    let Some(super::Dialog::New { new, .. }) = &view.dialog else {
        panic!("New must work on a bot without a project");
    };
    assert_eq!(new.folder.value, view.launch.cwd.to_string_lossy());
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
        pressing(view, KeyCode::Char(key)).answered.len()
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

// Covers: Enter, Tab, Esc and the page keys mean one thing each while
// letters filter or act, on a request that shows whole or cut off, and in
// every dialog; the help key stays out of the filter but not out of a prompt.
// Owner: sessions list (unit).
#[tokio::test]
async fn each_key_has_one_meaning_in_every_state() {
    let long_ago = Instant::now() - KEY_HOLD * 2;
    let long = "    step\n".repeat(60);
    for task in ["    Fix it", &long] {
        for filter in ["", "chat"] {
            let mut view = asking_for(task);
            view.list_frame(Rect::new(0, 0, 31, 20), long_ago);
            view.filter = filter.into();
            let mut view = assert_one_meaning_per_key(view, /*tabs*/ 1);
            view.letters = Letters::Filter;
            assert_one_meaning_per_key(view, /*tabs*/ 1);
        }
    }
    let dialogs: [fn(&mut SessionsView); 5] = [
        SessionsView::begin_message,
        SessionsView::begin_rename,
        SessionsView::begin_new,
        |view| view.confirm(Confirm::Stop),
        |view| view.confirm(Confirm::Delete),
    ];
    for open in dialogs {
        let mut view = asking_for("    Fix it");
        open(&mut view);
        assert!(view.dialog.is_some() && view.offers(Do::LeaveDialog));
        let view = assert_one_meaning_per_key(view, /*tabs*/ 1);
        // The folder is there, and then the prompt.
        assert_one_meaning_per_key(pressing(view, KeyCode::Enter), /*tabs*/ 1);
    }
    let mut view = asking_for("    Fix it");
    view.letters = Letters::Filter;
    let mut view = pressing(view, KeyCode::Char('?'));
    assert_eq!(view.filter, "");
    view.begin_message();
    let view = pressing(view, KeyCode::Char('?'));
    let typed = view.dialog.as_ref().and_then(super::Dialog::field);
    assert_eq!(typed.map(|field| field.value.as_str()), Some("?"));
}
