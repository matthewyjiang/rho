//! Reports that pile up while the session they go to is busy, from a session
//! that goes on after each: what is told is each report, not what the
//! session said since.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{JobList, SessionBackgroundList, SessionSteer},
    Client, JobListParams, SessionBackgroundListParams, SessionId, SessionSteerParams,
};
use serde_json::json;

use super::{
    attach_taking_turns, job_of, native, report, restart, script, session_notifications,
    taking_turns, told, tool_call, workspace_named, write_agent,
};
use crate::{mcp::Sandbox, sessions::settled_job};

/// What arrives while the reporting session writes its first report, which
/// it goes on to act on.
#[derive(Clone, Copy, Debug)]
enum Arrives {
    /// The exit of a process it started, which its next turn takes.
    News,
    /// A steer, which the same turn goes on with.
    Steer,
}

/// What the session writes as its second report.
#[derive(Clone, Copy, Debug)]
enum Second {
    Text,
    /// Nothing, so the report is missing.
    Blank,
}

/// How the busy session gets to take the reports.
#[derive(Clone, Copy, Debug)]
enum Takes {
    OnceFree,
    AfterARestart,
}

/// The call that runs `command` in the shell, under id `id`.
fn shell(id: &str, command: &str) -> serde_json::Value {
    tool_call(id, "bash", json!({ "command": command }))
}

/// Whether the background work `session` started ended.
async fn work_ended(client: &Client, session: &SessionId) -> bool {
    let list = client
        .request::<SessionBackgroundList>(&SessionBackgroundListParams {})
        .await
        .unwrap();
    !list
        .sessions
        .into_iter()
        .filter(|listed| listed.session == *session)
        .flat_map(|listed| listed.work)
        .any(|work| work.status.is_running())
}

// Covers: a session reports to a busy starter that it needs a decision,
// and goes on, on news or a steer that arrives while it writes the report,
// to report that it is done. The starter hears each report once, in order,
// each with its own text, once it is free or after a daemon restart; a
// second report left blank is told as missing. A miss
// tells it a later message under the first report's kind, or drops the
// first, so a question is lost and nobody notices the work stopped.
// Owner: daemon wake for started sessions (what a report says).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_report_reaches_a_busy_starter_with_its_own_text() {
    let cases = [
        (Arrives::News, Second::Text, Takes::OnceFree),
        (Arrives::Steer, Second::Text, Takes::AfterARestart),
        (Arrives::Steer, Second::Blank, Takes::OnceFree),
    ];
    for (arrives, second, takes) in cases {
        let sandbox = Sandbox::new();
        sandbox.set_permission_mode("bypass");
        write_agent(&sandbox, "reporter", "starter_hears: reports\n");
        let workspace = workspace_named(&sandbox, "reporter-work");
        let file = |name: &str| workspace.join(name).display().to_string();
        let wait_for = |name: &str| format!("while [ ! -e {} ]; do sleep 0.02; done", file(name));
        let client = sandbox.start_daemon("tool-call").await;
        let lead = sandbox
            .new_session_with_setup(&client, taking_turns())
            .await;

        // Computed, so that only a reply holds them, not the script.
        let (question, result) = ("which-2-way", "merged-4-changes");
        let mut asks = vec![
            report("needs_decision"),
            shell("asks", "echo which-$((1 + 1))-way"),
            json!({"hold_reply": file("write")}),
        ];
        if let Arrives::News = arrives {
            let started = json!({"action": "start", "command": wait_for("news")});
            asks.insert(0, tool_call("process", "process", started));
        }
        let mut finishes = vec![
            report("done"),
            shell("finishes", "echo merged-$((2 + 2))-changes"),
        ];
        // What the lead hears last, how that names the work, and how often
        // it says the result.
        let (last, state, results) = match second {
            Second::Text => (result, "completed, reporting done", 1),
            Second::Blank => {
                finishes.push(json!({"reply": " "}));
                let missing =
                    "completed, reporting done, but the report is missing: it wrote nothing";
                ("the report is missing", missing, 0)
            }
        };
        let start = native(json!({
            "action": "new",
            "workspace": workspace,
            "agent": "reporter",
            "prompt": script(&[asks, finishes]),
        }));
        let busy = json!([start, shell("busy", &wait_for("free"))]);
        sandbox.prompt_tool_call(&client, &lead, &busy).await;
        let lead_job = job_of(&client, &lead).await.id;
        let reporter = sandbox
            .poll_until("the reporter to write its report", async || {
                let jobs = client
                    .request::<JobList>(&JobListParams::default())
                    .await
                    .unwrap();
                let mut jobs = jobs.jobs.into_iter();
                let job = jobs.find(|job| job.parent.as_ref() == Some(&lead_job))?;
                workspace
                    .join("write.held")
                    .exists()
                    .then_some(job.session?)
            })
            .await;

        match arrives {
            Arrives::News => {
                std::fs::write(workspace.join("news"), "").unwrap();
                sandbox
                    .poll_until("the process to exit", async || {
                        work_ended(&client, &reporter).await.then_some(())
                    })
                    .await;
            }
            Arrives::Steer => {
                let steer = SessionSteerParams {
                    session: reporter.clone(),
                    text: "Carry on meanwhile.".to_owned(),
                };
                client.request::<SessionSteer>(&steer).await.unwrap();
            }
        }
        std::fs::write(workspace.join("write"), "").unwrap();
        sandbox
            .poll_until("the reporter to finish", async || {
                let records = json!(sandbox.session_records(&reporter)).to_string();
                records.contains(result).then_some(())
            })
            .await;
        settled_job(&sandbox, &client, &reporter).await;
        let client = match takes {
            Takes::OnceFree => {
                std::fs::write(workspace.join("free"), "").unwrap();
                client
            }
            Takes::AfterARestart => {
                let client = restart(&sandbox).await;
                attach_taking_turns(&sandbox, &client, &lead).await;
                client
            }
        };
        sandbox
            .poll_until("the lead to hear the last report", async || {
                let heard = session_notifications(&sandbox, &lead).join("\n");
                heard.contains(last).then_some(())
            })
            .await;
        settled_job(&sandbox, &client, &lead).await;

        let notices = session_notifications(&sandbox, &lead);
        let text = notices.join("\n");
        let said = [question, result].map(|said| text.matches(said).count());
        // A missing report has no text to come after the first's.
        let in_order = match second {
            Second::Text => text.find(question) < text.find(result),
            Second::Blank => true,
        };
        let heard = |state: &str| (reporter.to_string(), state.to_owned());
        assert_eq!(
            (told(&notices), said, in_order),
            (
                vec![heard("completed, reporting needs_decision"), heard(state)],
                [1, results],
                true
            ),
            "{arrives:?}, {second:?}, {takes:?}\nlog:\n{}",
            sandbox.isolated.daemon_log()
        );
    }
}
