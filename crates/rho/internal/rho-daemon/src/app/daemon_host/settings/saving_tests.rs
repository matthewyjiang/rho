//! What sessions run on while someone else is saving `config.toml`.

use std::{cell::Cell, fs, num::NonZeroUsize, path::PathBuf, rc::Rc};

use pretty_assertions::assert_eq;

use super::{ConfigStore, WireError};
use rho_other_agents::permission::PermissionMode;
use rho_sessions::{
    app::agent_concurrency::{AgentConcurrency, ConcurrencyLimits},
    settled_file::clock,
};

const SUPERVISED: &str = "[web_search]\nmode = \"off\"\n\n[behavior]\npermission_mode = \"supervised\"\ncredential_store = \"file\"\n";
/// [`SUPERVISED`] with its end not yet written: it loads, in Bypass.
const CUT: &str = "[web_search]\nmode = \"off\"\n";

struct Home {
    directory: tempfile::TempDir,
    config: PathBuf,
}

impl Home {
    fn holding(text: &str) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let config = directory.path().join("config.toml");
        fs::write(&config, text).unwrap();
        Self { directory, config }
    }

    /// The settings of a daemon that starts now.
    fn start_daemon(&self) -> ConfigStore {
        ConfigStore::new(
            self.directory.path(),
            AgentConcurrency::new(ConcurrencyLimits {
                total: None,
                claude: Some(NonZeroUsize::MIN),
            }),
        )
    }

    /// Has an editor caught at `caught` finish its save while the next read
    /// waits.
    fn save_slowly(&self, caught: &str) {
        fs::write(&self.config, caught).unwrap();
        let config = self.config.clone();
        let mut finished = false;
        clock::on_pause(move |_| {
            if !std::mem::replace(&mut finished, true) {
                fs::write(&config, SUPERVISED).unwrap();
            }
        });
    }
}

// Covers: a session opened while `config.toml` is empty or cut off opens in
// the permission mode the finished file sets, never in the default Bypass,
// from a running daemon and from one that just started.
// Owner: daemon settings store
#[tokio::test]
async fn a_session_opened_during_a_save_keeps_its_permission_mode() {
    for caught in [CUT, ""] {
        let home = Home::holding(SUPERVISED);
        let running = home.start_daemon();
        home.save_slowly(caught);
        // A home of its own, so nothing here read its file before.
        let restarted = Home::holding(caught);
        let opened = running.config_to_open().await.unwrap().permission_mode;
        restarted.save_slowly(caught);
        let store = restarted.start_daemon();
        let opened_after_a_restart = store.config_to_open().await.unwrap().permission_mode;
        assert_eq!(
            (opened, opened_after_a_restart),
            (PermissionMode::Supervised, PermissionMode::Supervised),
            "caught {caught:?}"
        );
    }
}

fn keep_changing(path: PathBuf) -> Rc<Cell<usize>> {
    fs::write(&path, CUT).unwrap();
    let pauses = Rc::new(Cell::new(0));
    let count = Rc::clone(&pauses);
    clock::on_pause(move |_| {
        count.set(count.get() + 1);
        fs::write(&path, format!("{CUT}# {}\n", count.get())).unwrap();
    });
    pauses
}

// Covers: turns, opens and settings pages that arrive while the file changes
// share one wait, not one each behind the store's lock.
// Owner: daemon settings store
#[tokio::test]
async fn waiting_together_takes_as_long_as_waiting_alone() {
    let home = Home::holding(SUPERVISED);
    let store = home.start_daemon();
    let pauses = keep_changing(home.config.clone());
    store.config_to_open().await.unwrap_err();
    let alone = pauses.replace(0);
    let table = store.get_table(rho_protocol::ConfigTableGetParams::new(
        rho_protocol::ConfigTable::Providers,
    ));
    let (turn, first, second, table, mcp) = tokio::join!(
        store.agent_config(),
        store.config_to_open(),
        store.config_to_open(),
        table,
        store.mcp_config(),
    );
    table.unwrap_err();
    mcp.unwrap_err();
    assert_eq!(
        (turn.is_ok(), first.is_err(), second.is_err(), pauses.get()),
        (true, true, true, alone)
    );
}

// Covers: while the file keeps changing, a session refuses to open, naming
// it, a loaded one keeps its last good settings, and a daemon that starts
// says so rather than show the defaults as the file's; all follow the file once
// the save is done.
// Owner: daemon settings store
#[tokio::test]
async fn nothing_opens_on_a_file_that_keeps_changing() {
    let home = Home::holding(SUPERVISED);
    let store = home.start_daemon();
    fs::write(&home.config, CUT).unwrap();
    let config = home.config.clone();
    let mut lines = 0;
    clock::on_pause(move |_| {
        lines += 1;
        fs::write(&config, format!("{CUT}# {lines}\n")).unwrap();
    });

    let refused = store.config_to_open().await.unwrap_err();
    assert_eq!(
        refused.to_string(),
        format!("{} is still being saved; try again", home.config.display())
    );
    assert_eq!(
        store.agent_config().await.unwrap().permission_mode,
        PermissionMode::Supervised
    );

    // One that starts meanwhile has nothing to show but the defaults.
    let started = home.start_daemon();
    assert_eq!(
        started.agent_state.borrow().errors,
        vec![WireError {
            key: None,
            message: refused.to_string()
        }]
    );

    clock::on_pause(|_| {});
    fs::write(&home.config, SUPERVISED.replace("supervised", "plan")).unwrap();
    assert_eq!(
        store.config_to_open().await.unwrap().permission_mode,
        PermissionMode::Plan
    );
}

// Covers: clients asking during the same unfinished save share one wait,
// without tying up the executor or delaying a different client's settings.
// Owner: daemon settings store
#[tokio::test]
async fn a_save_waits_only_once_and_only_for_the_client_being_saved() {
    use rho_protocol::{ClientName, ConfigRegisterParams};
    let home = Home::holding(SUPERVISED);
    let store = home.start_daemon();
    let editor = ClientName::new("editor").unwrap();
    let other = ClientName::new("other").unwrap();
    let clients = home.directory.path().join("clients");
    fs::create_dir_all(&clients).unwrap();
    for name in [&editor, &other] {
        store
            .register(ConfigRegisterParams {
                client: name.clone(),
                settings: Vec::new(),
            })
            .await
            .unwrap();
    }
    let pauses = keep_changing(clients.join("editor.toml"));
    store.clients.get(&editor).await.unwrap();
    let alone = pauses.replace(0);
    let mut first = std::pin::pin!(store.clients.get(&editor));
    assert!(futures_util::poll!(&mut first).is_pending());
    assert!(matches!(
        futures_util::poll!(std::pin::pin!(store.clients.get(&other))),
        std::task::Poll::Ready(Ok(_))
    ));
    let (one, two) = tokio::join!(first, store.clients.get(&editor));
    one.unwrap();
    two.unwrap();
    assert_eq!(pauses.get(), alone);
}
