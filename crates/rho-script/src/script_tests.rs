use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;
use crate::language::Format;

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

// Covers: a mistake in a declaration passes, runs code, or doesn't say where
// it is and what fits
// Owner: reader of declarations
#[test]
fn a_mistake_in_a_declaration_says_its_line_and_what_fits() {
    let read = |provider: &str| {
        let source = format!(
            "extension(name = \"x\", version = \"1\", api = \"1\", description = \"x\", providers = [\n\
             provider(id = \"x\", url = \"x\", catalog = \"x\",\n{provider})])\n\
             def above_or_below(answer):\n    return []\n"
        );
        read("test.star", source).map(|extension| extension.providers.len())
    };
    let rest = "logins = []";
    let numbers = "{\"top_p\": 0.9, \"least\": -1, \"bias\": -0.5}";
    for fields in [
        "format = Format.ANTHROPIC, limits = limits(url = \"x\", read = above_or_below)",
        &format!("format = Format.ANTHROPIC, thinking = [level(ReasoningLevel.OFF, request = {numbers})]"),
    ] {
        assert_eq!(read(&format!("{fields}, {rest}")).unwrap(), 1);
    }
    // What a mistake must tell: where it is, what it is and what fits.
    for (fields, facts) in [
        (
            "format = Format.ANTHROPI",
            &["line 3", "ANTHROPI.", "CHAT_COMPLETIONS", "SYSTEM_ONE"][..],
        ),
        (
            "format = Format.ANTHROPIC, thinking = [level(\nReasoningLevel.OFF, color = 1)]",
            &["line 3", "level()", "`color`", "`request`"],
        ),
        (
            "model_prefix = \"x\"",
            &["line 2", "provider()", "`format`"],
        ),
        (
            "format = Format.ANTHROPIC, prices = effort(field = EffortField.REASONING_EFFORT)",
            &["line 2", "provider()", "prices()"],
        ),
        (
            "format = Format.ANTHROPIC, limits = limits(url = \"x\", read = gone)",
            &["line 3", "gone"],
        ),
        (
            "format = above_or_below(1)",
            &["line 3", "above_or_below()"],
        ),
        ("format = Format.ANTHROPIC, id = \"y\"", &[]),
        (
            "format = Format.ANTHROPIC, gzip = [x for x in [1]]",
            &["line 3"],
        ),
    ] {
        let error = read(&format!("{fields}, {rest}")).unwrap_err().to_string();
        for fact in facts {
            assert!(error.contains(fact), "{fields}: {error}");
        }
    }
}

// Covers: a running script can't compare a fixed choice, or a wrong one is
// only noticed once its line runs
// Owner: fixed choices of files
#[tokio::test]
async fn a_running_script_knows_the_fixed_choices() {
    let asked = script("def answer(ask):\n    return ask[\"format\"] == Format.ANTHROPIC\n");
    for (format, same) in [(Format::Anthropic, "true"), (Format::SystemOne, "false")] {
        let question = Question::new(
            "answer",
            [Argument::Data(json!({ "format": format }))],
            no_programs(),
        );
        let answer = asked.clone().ask(question, Duration::from_secs(2)).await;
        assert_eq!(answer.unwrap(), same);
    }

    let source = "extension()\ndef answer(ask):\n    return Format.ANTHROPI\n";
    let wrong = Script::load(parse("test.star", source.to_owned()).unwrap());
    let error = wrong.err().unwrap().to_string();
    for fact in ["line 3", "ANTHROPI.", "CHAT_COMPLETIONS"] {
        assert!(error.contains(fact), "{error}");
    }
}
