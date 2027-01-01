use super::one_of;

// Covers: another account or channel changed than the one named, when names
// repeat or look like an id
// Owner: pure unit
#[test]
fn a_name_that_is_not_one_id_or_one_name_is_refused() {
    let all: Vec<_> = [("1", "john"), ("2", "sam"), ("3", "sam"), ("4", "1")]
        .map(|(id, name)| (id.to_owned(), name.to_owned()))
        .into();
    for (named, found) in [
        ("john", Some("1")),
        ("@john", Some("1")),
        ("#john", Some("1")),
        ("3", Some("3")),
        ("1", Some("1")),
        ("sam", None),
        ("jo", None),
        ("", None),
    ] {
        let one = one_of(&all, named, |(id, name)| (id, name)).ok();
        assert_eq!(one.map(|(id, _)| id.as_str()), found, "{named}");
    }
}

// Covers: a prefix or repeated name must never silently target the wrong bot,
// especially when an old --id command refers to a deleted bot.
// Owner: CLI selection
#[test]
fn bot_selection_prefers_ids_then_full_names_and_keeps_all_ties() {
    use super::{
        selection::candidates,
        BotTarget::{Any, Id, Name},
    };
    use rho_protocol::{Bot, BotEntry, BotFace, BotId};
    let entries = [
        ("a", Some("Moon")),
        ("b", Some("moon bot")),
        ("c", Some("MOON")),
        ("old", None),
        ("d", Some("old")),
        ("e", Some("a")),
    ]
    .map(|(id, name)| {
        BotEntry::new(
            BotId::new(id),
            name.map(|name| {
                Bot::new(
                    name,
                    BotFace::Chat,
                    /*chat*/ None,
                    /*discord*/ None,
                )
            }),
            /*removal_waits*/ None,
        )
    });
    for (target, expected) in [
        (Any, Some(vec!["a", "b", "c", "d", "e"])),
        (Name("mo"), Some(vec!["a", "b", "c"])),
        (Name("Moon"), Some(vec!["a", "c"])),
        (Name("MOON B"), Some(vec!["b"])),
        (Name("a"), Some(vec!["a"])),
        (Id("b"), Some(vec!["b"])),
        (Id("Moon"), None),
        (Name("old"), None),
        (Name(""), None),
        (Name("unknown"), None),
    ] {
        let found = candidates(&entries, target).ok().map(|bots| {
            bots.into_iter()
                .map(|(id, _)| id.as_str())
                .collect::<Vec<_>>()
        });
        assert_eq!(found, expected, "{target:?}");
    }
}
