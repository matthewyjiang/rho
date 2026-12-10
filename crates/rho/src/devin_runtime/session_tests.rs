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
