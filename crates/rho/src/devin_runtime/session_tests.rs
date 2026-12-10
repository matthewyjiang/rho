use pretty_assertions::assert_eq;

use super::*;

// Covers: a run that starts Devin's session carries its instructions ahead
// of whatever preamble it already had (a handoff's summary), while a
// resumed run, or one with no instructions, leaves the preamble alone.
// Owner: Devin's system-prompt stand-in; daemon sessions refreshing changed
// instructions are covered in `acp_instructions`.
#[test]
fn only_a_new_session_carries_the_instructions() {
    let instructions = PromptPolicy::Extend("Work on your own VM.\n".into());
    let cases = [
        (
            "new, no preamble",
            &instructions,
            None,
            None,
            Some("<rho_instructions>\nWork on your own VM.\n</rho_instructions>"),
        ),
        (
            "new, after a summary",
            &instructions,
            None,
            Some("summary"),
            Some("<rho_instructions>\nWork on your own VM.\n</rho_instructions>\n\nsummary"),
        ),
        (
            "resumed",
            &instructions,
            Some("devin-session"),
            Some("updated"),
            Some("updated"),
        ),
        (
            "no instructions",
            &PromptPolicy::Extend("  ".into()),
            None,
            None,
            None,
        ),
    ];
    for (case, instructions, resume, preamble, expected) in cases {
        let mut overrides = CliSessionOverrides {
            resume: resume.map(str::to_owned),
            preamble: preamble.map(str::to_owned),
            ..Default::default()
        };
        instruct_new_session(instructions, &mut overrides);
        assert_eq!(overrides.preamble.as_deref(), expected, "{case}");
    }
}

// Covers: a run asks the `devin` on its `PATH` whether anyone is signed in,
// and is refused when nobody is; a run whose caller froze its `devin` (a
// workflow node) runs no other `devin`, not even to ask.
// Owner: Devin's sign-in check before a run; the frozen relay's own spawn
// check is the workflow executor's.
#[cfg(unix)]
#[tokio::test]
async fn only_an_unfrozen_run_asks_the_devin_on_its_path() {
    use std::os::unix::fs::PermissionsExt;

    let bin = tempfile::tempdir().unwrap();
    let asked = bin.path().join("asked");
    let devin = bin.path().join("devin");
    std::fs::write(
        &devin,
        format!(
            "#!/bin/sh\n: > '{}'\nprintf 'Not logged in.\\n'\n",
            asked.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&devin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let environment = Ambient::Client(std::sync::Arc::new(
        [("PATH".to_owned(), bin.path().display().to_string())]
            .into_iter()
            .collect(),
    ));
    let frozen = CliExecutable::from_path("/frozen/devin");
    for (case, frozen, expected) in [
        (
            "unfrozen",
            None,
            (
                Some("devin is not signed in: run `devin auth login`, then try again".to_owned()),
                true,
            ),
        ),
        ("frozen", Some(&frozen), (None, false)),
    ] {
        let _ = std::fs::remove_file(&asked);
        let refusal = sign_in_refusal(frozen, &environment).await;
        assert_eq!((refusal, asked.exists()), expected, "{case}");
    }
}
