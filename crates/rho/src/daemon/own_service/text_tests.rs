use std::path::{Path, PathBuf};

use pretty_assertions::assert_eq;

use super::{render, turned_off, Record, Saved};
use crate::daemon::{ServiceFiles, ServiceManager};

fn service(manager: ServiceManager, home: &Path) -> ServiceFiles {
    ServiceFiles::locate(
        manager,
        "rho-test-text",
        home,
        /*xdg_config_home*/ None,
    )
}

// Covers: the definition must keep what an auto-started daemon keeps and
// hold no key of the shell it was written from; it must leave a session's
// work running when the daemon ends, start the daemon again after a crash
// and not after `rho daemon stop`; and what rho reads back must say which
// rho it runs, also once turned off.
// Owner: rho's own service, its definitions.
#[test]
fn the_definition_keeps_the_daemon_running_and_no_secret() {
    let home = tempfile::TempDir::new().unwrap();
    let program = PathBuf::from("/home/me/a--b%c/rho");
    let inherited = [
        ("PATH", "/usr/bin"),
        ("https_proxy", "http://proxy:3128"),
        ("OPENAI_API_KEY", "sk-test"),
    ]
    .map(|(name, value)| (name.into(), value.into()));
    let unit = render(
        &service(ServiceManager::Systemd, home.path()),
        &program,
        Path::new("/home/me/.rho"),
        inherited.clone(),
    )
    .unwrap();
    assert_eq!(
        unit,
        r#"# Written by `rho daemon service on`, which rewrites it; `rho daemon service off` removes it.
# rho-service {"program":"/home/me/a\u002d\u002db%c/rho"}
[Unit]
Description=rho daemon
ConditionFileIsExecutable=/home/me/a--b%%c/rho
StartLimitIntervalSec=0

[Service]
ExecStart="/home/me/a--b%%c/rho" "daemon" "run"
Environment="PATH=/usr/bin"
Environment="https_proxy=http://proxy:3128"
Environment="RHO_HOME=/home/me/.rho"
Environment="RHO_DAEMON_RUNTIME_DIR="
Environment="RHO_SERVICE=1"
UnsetEnvironment=XDG_CONFIG_HOME
Type=exec
StandardOutput=null
StandardError=null
# What a session started goes on when the daemon ends or something runs out of memory.
KillMode=process
OOMPolicy=continue
Restart=on-failure
RestartSec=1

[Install]
WantedBy=default.target
"#
    );

    for manager in [ServiceManager::Systemd, ServiceManager::Launchd] {
        let files = service(manager, home.path());
        let text = render(
            &files,
            &program,
            Path::new("/home/me/.rho"),
            inherited.clone(),
        )
        .unwrap();
        let on = Record {
            program: program.clone(),
            off: false,
        };
        let read = |text: &str| {
            files.save_private(text).unwrap();
            Saved::of(&files).unwrap()
        };
        let off = turned_off(&text, &on).unwrap();
        // A later rho's record says more, and must still turn off.
        let later = text.replacen(r#"c/rho"}"#, r#"c/rho","later":1}"#, 1);
        assert_eq!(turned_off(&later, &on).unwrap(), off, "{manager:?}");
        assert_eq!(
            [read(&text), read(&off), read("[Service]\n")],
            [
                Saved::Ours {
                    record: on.clone(),
                    text: text.clone(),
                },
                Saved::Ours {
                    record: Record { off: true, ..on },
                    text: off.clone(),
                },
                Saved::ByHand,
            ],
            "{manager:?}"
        );
    }
}
