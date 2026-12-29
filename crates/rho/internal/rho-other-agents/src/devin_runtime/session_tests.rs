use pretty_assertions::assert_eq;

use super::*;

// Covers: a run asks the `devin` on its `PATH` whether anyone is signed in,
// and is refused when nobody is; a run whose caller froze its `devin` (a
// workflow node) runs no other `devin`, not even to ask.
// Owner: Devin's sign-in check before a run; the frozen relay's own spawn
// check is the workflow executor's.
#[tokio::test]
async fn only_an_unfrozen_run_asks_the_devin_on_its_path() {
    let bin = tempfile::tempdir().unwrap();
    let asked = bin.path().join("asked");
    let devin = bin.path().join("devin");
    crate::executable::write_program(
        &devin,
        &format!(
            "#!/bin/sh\n: > '{}'\nprintf 'Not logged in.\\n'\n",
            asked.display()
        ),
    );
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
                Some("devin is not signed in: run /login devin, or `rho login devin` in a shell, then try again".to_owned()),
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
