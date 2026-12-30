use pretty_assertions::assert_eq;

use super::*;
use crate::tui::daemon_gate::{command_route, CommandRoute};
use rho_sessions::commands::parse_command;

// Covers: every argument the palette offers for a setting command is one the
// command takes, and one it does not offer is refused, so the two lists
// cannot drift apart. The commands are those routed as setting commands: one
// that is not parsed would panic when it runs.
// Owner: pure unit (setting command arguments)
#[test]
fn a_setting_command_takes_what_the_palette_offers_and_nothing_else() {
    let parse = |text: &str| {
        let invocation = parse_command(text).unwrap().unwrap();
        SettingCommand::parse(&invocation).map(|parsed| parsed.is_ok())
    };
    for spec in COMMANDS {
        let bare = parse(&format!("/{}", spec.name));
        let is_setting = command_route(spec.id) == CommandRoute::Options;
        assert_eq!(bare, is_setting.then_some(true), "/{}", spec.name);
        // `/model` takes any reference, looked up later.
        if !is_setting || spec.id == CommandId::Model {
            continue;
        }
        for choice in spec.argument_choices {
            assert_eq!(parse(choice.completion), Some(true), "{}", choice.usage);
        }
        let name = spec.name;
        let typed = ["", " nope", " on extra"].map(|args| parse(&format!("/{name}{args}")));
        assert_eq!(typed, [Some(true), Some(false), Some(false)], "/{name}");
    }
}
