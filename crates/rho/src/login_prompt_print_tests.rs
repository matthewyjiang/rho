use pretty_assertions::assert_eq;
use rho_providers::auth::browser::BrowserOpen;

use super::{login_prompt_lines, LoginPrompt};

#[test]
fn cli_prints_the_callback_forward_only_when_no_browser_opened() {
    let prompt = LoginPrompt::browser_flow(
        "https://example.org/auth?callback_url=http%3A%2F%2Flocalhost%3A41234%2Fcallback",
        "Sign in.",
    );
    for browser in [
        BrowserOpen::Skipped,
        BrowserOpen::Failed,
        BrowserOpen::Launched,
    ] {
        let prompt = prompt.clone().with_browser(browser);
        let lines = login_prompt_lines("Example", &prompt);
        let notes = &lines[2..lines.len() - 1];
        if browser == BrowserOpen::Launched {
            assert_eq!(notes, [browser.note()]);
        } else {
            assert_eq!(notes.len(), 2);
            assert_ne!(notes[0], BrowserOpen::Skipped.note());
            assert_eq!(notes[1], "ssh -L 41234:127.0.0.1:41234");
        }
    }
}
