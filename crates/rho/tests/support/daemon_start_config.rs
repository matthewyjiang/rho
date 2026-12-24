//! A daemon that starts while someone is saving `config.toml`.

use std::{fs, io::Write as _, path::Path};

use pretty_assertions::assert_eq;
use rho_protocol::{methods::SessionAttach, PermissionMode, SessionAttachParams, SessionSetup};

use super::{
    sessions::Sandbox,
    upgrade::{fifo, held_reader},
};

/// Puts a FIFO at `path`, which holds up whoever reads it next.
fn hold_next_read(path: &Path, name: &str) {
    let held = fifo(path.with_file_name(name));
    fs::rename(held, path).unwrap();
}

// Covers: a daemon that finds `config.toml` half saved listens before it has
// read it, so the client that started it does not give up; a client that
// connects meanwhile gets its session in the mode the finished file asks
// for, not in Bypass.
// Owner: daemon start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_that_connects_while_the_config_is_saved_gets_its_mode() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("supervised");
    let config = &sandbox.isolated.config_path;
    let whole = fs::read_to_string(config).unwrap();
    let (cut, _) = whole.split_once("[behavior]").unwrap();
    // The check for a 2.x file reads it first, without waiting.
    hold_next_read(config, "config.2x-check");
    let save = async {
        let mut check = held_reader(&sandbox, config).await;
        hold_next_read(config, "config.read");
        check.write_all(cut.as_bytes()).unwrap();
        drop(check);
        let mut read = held_reader(&sandbox, config).await;
        let listens = sandbox.stream().await.is_some();
        // The read gets the cut text, and the next look the finished file.
        let finished = config.with_file_name("config.finished");
        fs::write(&finished, &whole).unwrap();
        fs::rename(&finished, config).unwrap();
        read.write_all(cut.as_bytes()).unwrap();
        listens
    };

    let ((_daemon, client), listens) =
        tokio::join!(sandbox.spawn_daemon(sandbox.rho("fixed"), &[]), save);

    assert!(listens, "the daemon listens while it waits for its config");
    let session = sandbox.new_session(&client).await;
    let attached = client
        .request::<SessionAttach>(&SessionAttachParams {
            session,
            after: None,
            environment: sandbox.client_environment(),
            setup: SessionSetup::default(),
        })
        .await
        .unwrap();
    assert_eq!(
        attached.options.permission_mode.current,
        PermissionMode::Supervised
    );
}
