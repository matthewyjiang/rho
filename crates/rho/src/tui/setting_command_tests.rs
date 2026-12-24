use pretty_assertions::assert_eq;

use super::*;
use crate::commands::parse_command;

// Covers: every argument the palette offers for a setting command is one the
// command takes, and one it does not offer is refused, so the two lists
// cannot drift apart.
// Owner: pure unit (setting command arguments)
#[test]
fn a_setting_command_takes_what_the_palette_offers_and_nothing_else() {
    let parse = |text: &str| {
        let invocation = parse_command(text).unwrap().unwrap();
        SettingCommand::parse(&invocation).map(|parsed| parsed.is_ok())
    };
    for id in [
        CommandId::Permissions,
        CommandId::Fast,
        CommandId::Persistent,
        CommandId::Advisor,
        CommandId::Codemode,
    ] {
        let spec = COMMANDS.iter().find(|spec| spec.id == id).unwrap();
        for choice in spec.argument_choices {
            assert_eq!(parse(choice.completion), Some(true), "{}", choice.usage);
        }
        let name = spec.name;
        let typed = ["", " nope", " on extra"].map(|args| parse(&format!("/{name}{args}")));
        assert_eq!(typed, [Some(true), Some(false), Some(false)], "/{name}");
    }
}
