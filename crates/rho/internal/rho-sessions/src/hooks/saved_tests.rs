use std::collections::BTreeSet;

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::*;
use crate::hooks::HookConfigError;

/// A hooks file of `entries`, each `id`, event and program.
fn file(entries: &[(&str, &str, &str)]) -> String {
    let hook = |(id, on, program): &(&str, &str, &str)| {
        format!(
            "\n[[hook]]\nid = \"{id}\"\non = \"{on}\"\ncommand = [\"{program}\"]\ntimeout = \"1s\"\n"
        )
    };
    format!(
        "version = 1\n{}",
        entries.iter().map(hook).collect::<String>()
    )
}

/// A session open with `text` as the user's hooks file.
fn open(home: &TempDir, text: &str) -> OpenHooks {
    std::fs::write(home.path().join("hooks.toml"), text).unwrap();
    let catalog = HookCatalog::discover(
        Some(home.path()),
        /*project_root*/ None,
        crate::workspace::ProjectTrust::Trusted,
    );
    let environment = SessionEnvironment::default();
    let hooks = HookPipeline::start(
        catalog,
        environment.clone(),
        rho_sdk::CancellationToken::new(),
    );
    OpenHooks::new(hooks.as_ref(), HookTakes::All, home.path(), &environment)
}

fn saved(home: &TempDir, text: &str, part: SavedPart) -> Result<SavedHooks, HookConfigError> {
    SavedHooks::user(&home.path().join("hooks.toml"), Some(text), part)
}

fn only(id: &str) -> SavedPart {
    SavedPart::Hooks(BTreeSet::from([id.to_owned()]))
}

/// The hooks it runs, in order, each with its program.
fn runs(hooks: &OpenHooks) -> Vec<String> {
    let engine = hooks.engine.as_ref().unwrap();
    let catalog = engine.catalog();
    let run = catalog.hooks().iter();
    run.map(|hook| format!("{} {}", hook.id, hook.command()[0]))
        .collect()
}

// Covers: an edit an agent made to the hooks file reaching an open session
// with a hook the person saves later, such as the removal of the one that
// stops it; and a saved hook running before its turn has ended.
// Owner: host hook engine.
#[tokio::test]
async fn a_session_takes_what_was_saved_and_nothing_else_of_the_file() {
    const AFTER: &str = "after_tool_use";
    let opened = file(&[
        ("guard", "before_tool_use", "guard"),
        ("log", AFTER, "old"),
        ("beep", AFTER, "beep"),
    ]);
    // `guard` is gone and `beep` is another program: no person saved that.
    let edited = file(&[("beep", AFTER, "theirs"), ("log", AFTER, "new")]);
    let wrong_guard = format!("{edited}\n[[hook]]\nid = \"guard\"\n");
    let cases = [
        (
            edited.as_str(),
            only("log"),
            vec!["beep beep", "log new", "guard guard"],
        ),
        (edited.as_str(), only("guard"), vec!["beep beep", "log old"]),
        // A whole file the person wrote is all theirs, but a wrong hook of it
        // costs the session none it runs.
        (
            edited.as_str(),
            SavedPart::Whole,
            vec!["beep theirs", "log new"],
        ),
        (
            wrong_guard.as_str(),
            SavedPart::Whole,
            vec!["beep theirs", "log new", "guard guard"],
        ),
    ];
    for (text, part, after) in cases {
        let home = TempDir::new().unwrap();
        let hooks = open(&home, &opened);
        let before = runs(&hooks);
        let saved = saved(&home, text, part.clone()).unwrap();
        assert_eq!(hooks.save(&saved), SavedFor::TurnEnd);
        assert_eq!(runs(&hooks), before, "a turn may be under way: {part:?}");
        hooks.settle();
        assert_eq!(runs(&hooks), after, "{part:?}");
    }
}

// Covers: two saves in one turn, of which the second would undo the first or
// be lost; a reload that read the files before them undoing both; and a kind of hook the session can't run until it is opened again
// taking away those it runs.
// Owner: host hook engine.
#[tokio::test]
async fn saves_in_one_turn_add_up_but_for_one_the_session_cannot_take() {
    let home = TempDir::new().unwrap();
    let hooks = open(&home, &file(&[("log", "after_tool_use", "log")]));
    let both = [
        ("log", "after_tool_use", "log"),
        ("beep", "after_tool_use", "beep"),
    ];
    let guarded = [both[0], both[1], ("guard", "before_tool_use", "guard")];
    let saves = [
        (file(&both), "beep"),
        (file(&guarded), "guard"),
        (file(&both[1..]), "log"),
    ];
    let came_to = saves.map(|(text, id)| hooks.save(&saved(&home, &text, only(id)).unwrap()));
    let engine = hooks.engine.as_ref().unwrap();
    engine.reload(HookCatalog::clone(&engine.catalog()));
    hooks.settle();
    assert_eq!(
        (came_to, runs(&hooks)),
        (
            [SavedFor::TurnEnd, SavedFor::Reopen, SavedFor::TurnEnd],
            vec!["beep beep".to_owned()]
        )
    );
}
