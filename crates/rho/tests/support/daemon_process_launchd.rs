//! Process recovery under a real launch agent, not a test-owned daemon.

use std::{fs, panic::AssertUnwindSafe};

use futures_util::FutureExt;
use rho_protocol::{methods::SessionBackgroundList, BackgroundStatus, SessionBackgroundListParams};
use tokio::{process::Command, time::timeout};

use super::{
    ended_background::MODE,
    process_recovery::start,
    sessions::{Sandbox, DEADLINE},
    tools::running,
};

async fn run(child: &mut Command) {
    let output = timeout(DEADLINE, child.kill_on_drop(true).output())
        .await
        .expect("command timed out")
        .unwrap();
    assert!(output.status.success(), "{child:?}: {output:?}");
}

fn plist(sandbox: &Sandbox, label: &str) -> String {
    let escape = |s: &std::ffi::OsStr| {
        s.to_str()
            .unwrap()
            .replace('&', "&amp;")
            .replace('<', "&lt;")
    };
    let command = sandbox.rho(MODE);
    let program = escape(command.get_program());
    let home = escape(sandbox.isolated.rho_home().as_os_str());
    let mut environment = String::new();
    for (key, value) in command.get_envs() {
        if let Some(value) = value {
            environment.push_str(&format!(
                "<key>{}</key><string>{}</string>",
                escape(key),
                escape(value)
            ));
        }
    }
    // Match the launch agent's process lifetime and scheduling settings.
    format!(
        r#"<plist version="1.0"><dict>
        <key>Label</key><string>{label}</string>
        <key>ProgramArguments</key><array>
            <string>{program}</string><string>daemon</string><string>run</string>
            <string>--unload-idle-after</string><string>3s</string>
        </array>
        <key>WorkingDirectory</key><string>{home}</string>
        <key>EnvironmentVariables</key><dict>{environment}</dict>
        <key>RunAtLoad</key><true/>
        <key>ProcessType</key><string>Interactive</string>
        <key>AbandonProcessGroup</key><true/>
        </dict></plist>"#
    )
}

// Covers: launchd replacing its daemon must leave the original service alive
// and under the replacement's control, until an explicit daemon stop.
// Owner: macOS daemon process recovery.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn launchd_restart_preserves_service_until_daemon_stop() {
    if std::env::var("GITHUB_ACTIONS").as_deref() != Ok("true") {
        return;
    }
    let sandbox = Sandbox::new();
    let label = format!("dev.rho.test.{}", uuid::Uuid::new_v4());
    // SAFETY: geteuid takes no arguments.
    let domain = format!("gui/{}", unsafe { libc::geteuid() });
    let target = format!("{domain}/{label}");
    let path = sandbox.isolated.path().join(format!("{label}.plist"));
    fs::write(&path, plist(&sandbox, &label)).unwrap();
    let connect = async || {
        sandbox
            .poll_until("launchd's daemon to listen", async || {
                sandbox.stream().await
            })
            .await;
        sandbox.connect().await
    };
    let result = AssertUnwindSafe(async {
        run(Command::new("launchctl")
            .args(["bootstrap", &domain])
            .arg(&path))
        .await;
        let client = connect().await;
        let (session, pids) = start(
            &sandbox,
            &client,
            "service",
            "service",
            "echo $$ > service; exec sleep 600",
        )
        .await;
        let pid = pids.0[0];
        assert!(running(pid));
        drop(client);

        run(Command::new("launchctl").args(["kickstart", "-k", &target])).await;
        let client = connect().await;
        sandbox
            .poll_until("the replacement to recover the service", async || {
                assert!(running(pid), "launchd restart killed service {pid}");
                let list = client
                    .request::<SessionBackgroundList>(&SessionBackgroundListParams {})
                    .await
                    .unwrap();
                list.sessions
                    .iter()
                    .find(|s| s.session == session)?
                    .work
                    .iter()
                    .any(|item| item.status == BackgroundStatus::Running)
                    .then_some(())
            })
            .await;
        drop(client);
        run(Command::from(sandbox.rho(MODE)).args(["daemon", "stop"])).await;
        sandbox
            .poll_until("daemon stop to end the service", async || {
                (!running(pid)).then_some(())
            })
            .await;
    })
    .catch_unwind()
    .await;
    run(Command::new("launchctl").args(["bootout", &target])).await;
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}
