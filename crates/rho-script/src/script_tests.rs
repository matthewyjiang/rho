use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;

fn script(source: &str) -> Arc<Script> {
    let ast = parse("test.star", format!("extension(name = \"x\")\n{source}")).unwrap();
    Arc::new(Script::load(ast).unwrap())
}

fn question(runner: Runner) -> Question {
    Question::new("answer", [Argument::Data(json!({"n": 1}))], runner)
}

fn no_programs() -> Runner {
    Arc::new(|_| Box::pin(async { anyhow::bail!("no programs here") }))
}

// Covers: how a call ends reaches the caller as it happened, however deep in
// the script, and not as an error of the script.
// Owner: script engine
#[tokio::test]
async fn a_call_ends_with_an_answer_or_the_reason_there_is_none() {
    let ask = |source: &str| script(source).ask(question(no_programs()), Duration::from_secs(60));
    let answer =
        ask("def answer(ask): return {\"n\": ask[\"n\"] + 1, \"s\": json.decode(\"[1]\")}");
    assert_eq!(answer.await.unwrap(), r#"{"n":2,"s":[1]}"#);

    let said = ask("def deep(): signed_out(\"sign in\")\ndef answer(ask): deep()").await;
    assert!(matches!(said, Err(Unanswered::Said(End::SignedOut, why)) if why == "sign in"));

    let ran = ask("def answer(ask): return run([\"x\"]).out").await;
    assert!(
        matches!(ran, Err(Unanswered::Broken(error)) if error.to_string() == "no programs here")
    );

    for wrong in [
        "def answer(ask): return quote(\"..\")",
        "def answer(ask): return answer",
        "def answer(ask): return [x for x in range(1000000)]",
        "def other(ask): return 1",
    ] {
        let wrong = ask(wrong).await;
        assert!(matches!(wrong, Err(Unanswered::Broken(_))), "{wrong:?}");
    }
}

// Covers: a program doesn't get its input, or a mistake with it shows what
// someone wrote.
// Owner: script engine
#[tokio::test]
async fn input_reaches_the_program_and_no_error() {
    let echo: Runner = Arc::new(|run| {
        Box::pin(async move {
            Ok(Ran {
                code: 0,
                out: format!("{:?}", run.stdin),
                err: None,
            })
        })
    });
    let ask = |argument: &str| {
        script(&format!(
            "def answer(ask): return run([\"x\"]{argument}).out"
        ))
        .ask(question(echo.clone()), Duration::from_secs(60))
    };
    assert_eq!(ask("").await.unwrap(), r#""None""#);
    let given = ask(", stdin = \"hi\"").await.unwrap();
    assert_eq!(given, r#""Some(\"hi\")""#);
    let wrong = ask(", stdin = [\"priv\" + \"ate\"]").await;
    assert!(
        matches!(&wrong, Err(Unanswered::Broken(error)) if !format!("{error:#}").contains("private")),
        "{wrong:?}"
    );
}

// Covers: a program that never ends outlives the call or the time the script
// gives it, or keeps its thread.
// Owner: script engine
#[tokio::test]
async fn a_program_past_its_time_is_stopped() {
    struct Ended(Option<tokio::sync::oneshot::Sender<()>>);
    impl Drop for Ended {
        fn drop(&mut self) {
            let _ = self.0.take().unwrap().send(());
        }
    }
    let whole = Duration::from_millis(50);
    for (run, deadline) in [
        ("run([\"x\"])", whole),
        ("run([\"x\"], timeout = 1)", Duration::from_secs(60)),
    ] {
        let (tell, ended) = tokio::sync::oneshot::channel();
        let tell = std::sync::Mutex::new(Some(tell));
        let runner: Runner = Arc::new(move |_| {
            let running = Ended(tell.lock().unwrap().take());
            Box::pin(async move {
                let _running = running;
                std::future::pending().await
            })
        });
        let asked = script(&format!("def answer(ask): return {run}.out"));
        let answer = asked.ask(question(runner), deadline).await;
        // Only the whole call's own end is a timeout to the caller.
        assert!(answer.is_err());
        assert_eq!(
            matches!(answer, Err(Unanswered::TimedOut)),
            deadline == whole
        );
        ended.await.unwrap();
    }
}
