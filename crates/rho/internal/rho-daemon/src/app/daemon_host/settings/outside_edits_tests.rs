//! What an editor, which takes none of rho's locks, saves to `config.toml`
//! while the daemon runs.

use futures_util::FutureExt as _;
use pretty_assertions::assert_eq;
use rho_protocol::SettingChange;

use super::*;

const READ: &str = "output.max_output_bytes = 10000\ncompaction.compact_threshold_percent = 80\n";

struct Home {
    store: ConfigStore,
    path: PathBuf,
    _dir: tempfile::TempDir,
}

fn home() -> Home {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, READ).unwrap();
    Home {
        store: ConfigStore::new(dir.path(), AgentConcurrency::from_config(None)),
        path,
        _dir: dir,
    }
}

fn limits(config: &Config) -> (usize, u8) {
    (
        config.max_output_bytes,
        config.compact_threshold_percent.unwrap(),
    )
}

// Covers: an edit that leaves the size, inode and modification time as they
// were still reaches the next turn.
// Owner: settings store
#[tokio::test]
async fn an_edit_that_stat_does_not_show_is_read() {
    let home = home();
    let modified = std::fs::metadata(&home.path).unwrap().modified().unwrap();

    std::fs::write(&home.path, READ.replace("10000", "20000")).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&home.path)
        .unwrap()
        .set_modified(modified)
        .unwrap();

    let config = home.store.agent_config().await.unwrap();
    assert_eq!(limits(&config), (20000, 80));
}

// Covers: an edit saved while the daemon saves its own change stays in the
// file and reaches the next turn, also when the daemon changed nothing.
// Owner: settings store
#[tokio::test]
async fn an_edit_saved_during_the_daemons_own_is_kept_and_read() {
    for (percent, name) in [(90, "a change"), (80, "no change")] {
        let home = home();
        let edited = READ.replace("10000", "20000");

        home.store
            .edit_agent(|config| {
                std::fs::write(&home.path, &edited).unwrap();
                config.compact_threshold_percent = Some(percent);
            })
            .await
            .unwrap();

        let config = home.store.agent_config().await.unwrap();
        assert_eq!(
            (
                limits(&config),
                std::fs::read_to_string(&home.path).unwrap()
            ),
            (
                (20000, percent),
                edited.replace("= 80\n", &format!("= {percent}\n"))
            ),
            "{name}"
        );
    }
}

// Covers: what someone else saves between rho's change and its undo stays,
// and the change is gone.
// Owner: settings store
#[tokio::test]
async fn undoing_a_change_keeps_an_edit_saved_since() {
    let home = home();
    let mut applied = home
        .store
        .edit_mcp()
        .await
        .unwrap()
        .apply(|doc| {
            doc.set_value("behavior.permission_mode", "plan".into());
            rho_sessions::config::resolve_document(doc)
                .map_err(rho_sessions::config::ChangeError::FileInvalid)
        })
        .unwrap();
    applied.save().unwrap();
    let saved = std::fs::read_to_string(&home.path).unwrap();
    std::fs::write(&home.path, saved.replace("10000", "20000")).unwrap();

    applied.undo().unwrap();

    drop(applied);
    let config = home.store.agent_config().await.unwrap();
    assert_eq!(
        (limits(&config), config.permission_mode),
        ((20000, 80), Config::default().permission_mode)
    );
}

// Covers: a client whose change landed on top of someone else's edit has
// its next change refused when that edit touched settings it has not seen,
// even one sent with the revision the first was answered with; an edit that
// changed no setting refuses nothing.
// Owner: settings store
#[tokio::test]
async fn a_change_after_one_that_met_an_edit_is_refused_until_read() {
    for (edited, refused) in [
        (READ.replace("10000", "20000"), true),
        (format!("{READ}# a comment\n"), false),
    ] {
        let home = home();
        let mut file = home.store.agent_to_edit().await.unwrap();
        let mut edit = Edit::open(&home.path).unwrap();
        edit.doc
            .set_value("compaction.compact_threshold_percent", 90.into());
        std::fs::write(&home.path, &edited).unwrap();
        let revision = home.store.save_agent(&mut file, &mut edit).unwrap();
        drop((edit, file));

        let next = home
            .store
            .set(ConfigSetParams {
                namespace: ConfigNamespace::Agent,
                layer: ConfigLayer::Global,
                revision,
                writer: None,
                changes: vec![SettingChange::Reset {
                    key: SettingKey::new("output.max_output_bytes"),
                }],
            })
            .await;

        assert_eq!(
            next.map(drop).map_err(|error| error.error_code()),
            if refused {
                Err(Some(ErrorCode::ConfigConflict))
            } else {
                Ok(())
            },
            "{edited}"
        );
    }
}

// Covers: a file that can't be read as text is told to those who show the
// settings by a read of what syncs too, which is how `/config` asks.
// Owner: settings store
#[tokio::test]
async fn a_read_of_what_syncs_tells_that_the_file_is_unreadable() {
    let home = home();
    let mut told = home.store.agent_state.subscribe();
    let good = told.borrow_and_update().clone();
    std::fs::write(&home.path, b"# caf\xe9\n").unwrap();

    assert!(home.store.shared_document(/*recovery*/ None).await.is_err());

    assert!(told.has_changed().unwrap());
    let now = told.borrow_and_update().clone();
    assert_eq!((now.errors.len(), &now.values), (1, &good.values));
}

// Covers: while someone else holds the lock of `config.toml`, a session
// opens, a turn starts and a client reads at once if nobody edited the file,
// and never on the settings from before an edit.
// Owner: settings store
#[tokio::test]
async fn only_an_edited_file_waits_for_the_lock() {
    let home = home();
    let store = &home.store;
    let agent = || ConfigGetParams {
        namespace: ConfigNamespace::Agent,
    };
    let held = store.agent_to_edit().await.unwrap();

    let opened = store.config_to_open().now_or_never().unwrap().unwrap();
    let turn = store.agent_config().now_or_never().unwrap().unwrap();
    assert_eq!((limits(&opened), limits(&turn)), ((10000, 80), (10000, 80)));
    assert!(store.get(agent()).now_or_never().unwrap().is_ok());

    std::fs::write(&home.path, READ.replace("10000", "20000")).unwrap();
    assert!(store.config_to_open().now_or_never().is_none());
    assert!(store.agent_config().now_or_never().is_none());
    assert!(store.get(agent()).now_or_never().is_none());

    drop(held);
    let opened = store.config_to_open().await.unwrap();
    assert_eq!(limits(&opened), (20000, 80));
}

// Covers: a session the daemon opens on a file rho 2.x saved, as `rho run
// --detach` asks for, fails naming the rho that converts it rather than keys
// it does not know.
// Owner: settings store
#[tokio::test]
async fn a_session_on_a_2x_file_says_which_rho_converts_it() {
    let home = home();
    std::fs::write(&home.path, "[display]\nzen_mode = true\n").unwrap();

    let refused = home.store.config_to_open().await.unwrap_err();

    assert_eq!(
        refused.to_string(),
        format!(
            "{} is from Rho 2.x; install and run Rho 3.46 once to convert it, then update to 4.0",
            home.store.shown_path()
        )
    );
}
