use pretty_assertions::assert_eq;
use rho_protocol::{CommandAudience, CommandKind};

use super::*;

fn command(name: &str) -> SessionCommand {
    SessionCommand {
        name: name.to_owned(),
        kind: CommandKind::Slash,
        description: String::new(),
        input_hint: None,
        audience: CommandAudience::Everyone,
    }
}

// Covers: what rho sends alone is what the agent runs, a command it named at
// the very start of the text, one the session does not list included; a miss
// either breaks the command or holds back what the agent is owed.
// Owner: the session's record of its agent's commands.
#[test]
fn only_a_named_command_at_the_start_is_a_command() {
    let folder = tempfile::tempdir().unwrap();
    let mut commands = AgentCommands::in_folder(folder.path());
    commands.replace(vec![command("compact"), command("model")]);

    for (text, kind) in [
        ("/compact", PromptKind::Command),
        ("/compact keep the plan", PromptKind::Command),
        ("/compact\nkeep the plan", PromptKind::Command),
        ("/model opus", PromptKind::Command),
        ("/compacted", PromptKind::Message),
        ("/unknown", PromptKind::Message),
        ("compact", PromptKind::Message),
        ("run /compact", PromptKind::Message),
        ("[from session a]\n/compact", PromptKind::Message),
    ] {
        assert_eq!(commands.kind_of(&CliPrompt::text(text)), kind, "{text:?}");
    }
    let kinds = [["a file", "/compact"], ["/compact", "a file"]].map(|texts| {
        let blocks = texts.map(|text| PromptBlock::Text { text: text.into() });
        commands.kind_of(&CliPrompt::from_blocks(blocks.to_vec()))
    });
    assert_eq!(kinds, [PromptKind::Command, PromptKind::Message]);
}
