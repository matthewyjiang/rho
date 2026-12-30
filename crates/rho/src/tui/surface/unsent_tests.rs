use std::collections::BTreeMap;

use pretty_assertions::assert_eq;
use rho_a2ui::{Catalog, Express, Pointer};
use rho_sdk::ToolCallId;
use serde_json::{json, Value};

use super::super::{
    store::SurfaceStore,
    tree::{Button, Control, MAX_NODES},
    unsent::TooLarge,
};
use rho_sessions::drafts::{InputPlace, SurfaceInput};

/// A session's `ui` calls on one surface, and what is saved of its input.
#[derive(Default)]
struct Session {
    store: SurfaceStore,
    calls: Vec<Vec<Value>>,
    saved: BTreeMap<InputPlace, SurfaceInput>,
}

impl Session {
    fn showing(code: &str) -> Self {
        let mut session = Self::default();
        session.call(code);
        session
    }

    fn apply(&mut self, index: usize) {
        let id = ToolCallId::from_string(format!("call-{index}")).unwrap();
        self.store.apply(&id, "s", &self.calls[index]);
    }

    /// A call made while nobody follows the session. One that shows the
    /// surface again deletes the old one first.
    fn call_unseen(&mut self, code: &str) {
        let express =
            Express::with_default(Catalog::basic().clone(), vec![Catalog::rho().clone()]).unwrap();
        let mut messages = express.compile(code, "s").unwrap();
        if !self.calls.is_empty() && messages[0].get("createSurface").is_some() {
            messages.insert(0, rho_sessions::tools::ui::deletion("s"));
        }
        self.calls.push(messages);
    }

    fn call(&mut self, code: &str) {
        self.call_unseen(code);
        self.apply(self.calls.len() - 1);
    }

    fn enter(&mut self, path: &str, value: Value) {
        let path = Pointer::parse(path).unwrap();
        self.store.write("s", &path, value);
    }

    fn save(&mut self) {
        for (place, input) in self.store.take_input_changes() {
            match input {
                Some(input) => self.saved.insert(place, input),
                None => self.saved.remove(&place),
            };
        }
    }

    /// The paths of what is saved.
    fn kept(&mut self) -> Vec<String> {
        self.save();
        self.saved.keys().map(|at| at.path.to_string()).collect()
    }

    fn replay(&mut self) {
        for index in 0..self.calls.len() {
            self.apply(index);
        }
        self.store.finish_replay();
    }

    /// Follows the session again, as another terminal or a later one.
    fn reopen(&mut self) {
        self.save();
        self.store = SurfaceStore::with_unsent(self.saved.clone());
        self.replay();
    }

    fn data(&self) -> Value {
        let root = Pointer::root();
        self.store.read("s", &root).cloned().unwrap_or_default()
    }
}

const BOARD: &str = r#"root = Column([store, reason])
store = ChoicePicker(variant="mutuallyExclusive", options=[{label: "File", value: "file"}, {label: "Keyring", value: "keyring"}], value=$/a/store)
reason = TextField("Reason", $/a/reason)"#;

// Covers: a choice comes back into a surface that is built anew, and not when
// it is out of date: the agent wrote its place, or nothing shows it any more.
// An invisible answer would be sent with the next one.
// Owner: surface input rules
#[test]
fn an_input_goes_back_unless_it_is_out_of_date() {
    let update = |code: &str| format!("surface(\"s\", update=true)\n{code}");
    let chosen = json!(["file"]);
    let cases = [
        ("nothing new", None, Some(&chosen)),
        (
            "another item changed",
            Some(update("$/a/reason = \"agent's\"")),
            Some(&chosen),
        ),
        // It may ask something else at the same place.
        ("the surface was made again", Some(BOARD.to_owned()), None),
        (
            "in a section that is closed",
            Some(update(
                "root = Column([item])\nitem = Collapsible(\"Store\", store)",
            )),
            Some(&chosen),
        ),
        (
            "the agent wrote its place",
            Some(update("$/a/store = [\"keyring\"]")),
            Some(&json!(["keyring"])),
        ),
        ("its item is gone", Some(update("root = Column([reason])")), None),
        (
            "its option is gone",
            Some(update(
                "store = ChoicePicker(options=[{label: \"Keyring\", value: \"keyring\"}], value=$/a/store)",
            )),
            None,
        ),
    ];
    for (name, later, expected) in cases {
        for same_terminal in [false, true] {
            let mut session = Session::showing(BOARD);
            session.enter("/a/store", chosen.clone());
            if let Some(later) = &later {
                session.call_unseen(later);
            }
            if same_terminal {
                session.store.begin_replay();
                session.replay();
            } else {
                session.reopen();
            }
            let kept: &[&str] = if expected == Some(&chosen) {
                &["/a/store"]
            } else {
                &[]
            };
            assert_eq!(
                (session.data().pointer("/a/store"), session.kept()),
                (expected, kept.iter().map(|&path| path.to_owned()).collect()),
                "{name}, same terminal: {same_terminal}"
            );
        }
    }
}

// Covers: while the user follows the session, what the agent writes or takes
// away is no longer kept, also when it takes a value back to nothing, which
// is what it had there before.
// Owner: surface input rules
#[test]
fn an_agents_write_ends_what_is_kept_of_its_place() {
    for (later, kept) in [
        ("$/other = 1", &["/a/reason", "/a/store"][..]),
        ("$/a/store = null", &["/a/reason"]),
        ("root = Column([store])", &["/a/store"]),
        ("$/a = {}", &[]),
    ] {
        let mut session = Session::showing(BOARD);
        session.enter("/a/store", json!(["file"]));
        session.enter("/a/reason", json!("typed"));
        session.call(&format!("surface(\"s\", update=true)\n{later}"));
        assert_eq!(session.kept(), kept, "{later}");
    }
    let mut session = Session::showing(BOARD);
    session.enter("/a/store", json!(["file"]));
    session.call(BOARD);
    assert_eq!(session.kept(), Vec::<String>::new(), "made again");
    assert_eq!(session.data(), json!({}), "made again");
}

// Covers: a replay under way shows older surfaces than what was entered was
// entered on, so nothing is dropped, or saved, before its end; and a replay
// without the surface, as after a client that shows none loaded the session,
// leaves its input for the next.
// Owner: surface input rules
#[test]
fn an_input_is_judged_once_the_replay_is_over() {
    let mut session = Session::showing(
        "root = Column([title, part])\ntitle = TextField(\"Title\", $/title)\npart = TextField(\"Part\", $/title/part)",
    );
    session.call("surface(\"s\", update=true)\nroot = Column([title, part, note])\nnote = TextField(\"Note\", $/note)");
    session.enter("/note", json!("typed"));
    session.save();

    session.store = SurfaceStore::with_unsent(session.saved.clone());
    session.apply(0);
    session.enter("/title/part", json!("written over by the next"));
    session.enter("/title", json!("typed amid the replay"));
    assert_eq!(session.store.take_input_changes().len(), 0);
    session.apply(1);
    session.store.finish_replay();
    assert_eq!(session.kept(), ["/note", "/title"]);
    assert_eq!(
        session.data(),
        json!({"title": "typed amid the replay", "note": "typed"})
    );

    let calls = std::mem::take(&mut session.calls);
    session.reopen();
    assert_eq!(session.kept(), ["/note", "/title"]);
    session.calls = calls;
    session.reopen();
    assert_eq!(
        session.data(),
        json!({"title": "typed amid the replay", "note": "typed"})
    );
}

// Covers: of several choices, those that a picker still offers go back, also
// when two pickers share them, and with them what was entered in controls that
// only show for another input.
// Owner: surface input rules
#[test]
fn an_input_that_another_brings_up_goes_back_too() {
    let mut session = Session::showing(
        r#"root = Column([kinds, picked, extras])
kinds = ChoicePicker(options=[{label: "Extra", value: "x"}], value=$/kinds)
picked = ChoicePicker(options=[{label: "A", value: "a"}, {label: "B", value: "b"}], value=$/a/picked)
extras = List(_template($/kinds, extra))
extra = Column([more, why])
more = ChoicePicker(options=[{label: "C", value: "c"}], value=$/a/picked)
why = TextField("Why", $/a/why)"#,
    );
    session.enter("/kinds", json!(["x"]));
    session.enter("/a/picked", json!(["a", "b", "c"]));
    session.enter("/a/why", json!("typed"));
    session.call_unseen(
        "surface(\"s\", update=true)\npicked = ChoicePicker(options=[{label: \"A\", value: \"a\"}], value=$/a/picked)",
    );
    session.reopen();
    assert_eq!(session.kept(), ["/a/picked", "/a/why", "/kinds"]);
    assert_eq!(
        session.data(),
        json!({"kinds": ["x"], "a": {"picked": ["a", "c"], "why": "typed"}})
    );
}

// Covers: an event the session took ends what is kept of the values it
// carried, by any kind of binding, and of no others.
// Owner: surface input rules
#[test]
fn a_sent_input_is_kept_no_longer() {
    for (header, context, kept) in [
        ("", "{a: $/a}", &["/note"][..]),
        ("", "{store: $/a/store}", &["/a/reason", "/note"]),
        ("", "{store: $/a/store/0}", &["/a/reason", "/note"]),
        (
            "",
            "{text: formatString(\"because ${/a/reason}\")}",
            &["/a/store", "/note"],
        ),
        ("", "{}", &["/a/reason", "/a/store", "/note"]),
        ("", "{}, userMessage=$/note", &["/a/reason", "/a/store"]),
        ("surface(\"s\", sendDataModel=true)\n", "{}", &[]),
    ] {
        let code = format!(
            "{header}{}\nnote = TextField(\"Note\", $/note)\nsend = Button(Text(\"Send\"), action=Event(\"answers\", {context}))",
            BOARD.replace("reason])", "reason, note, send])"),
        );
        let mut session = Session::showing(&code);
        session.enter("/a/store", json!(["file"]));
        session.enter("/a/reason", json!("typed"));
        session.enter("/note", json!("typed"));
        let send = session.store.tree("s").unwrap().focusables.pop().unwrap();
        let Control::Button(Button::Ready { action, .. }) = send.control else {
            panic!("{send:?}");
        };
        let sent = session.store.dispatch("s", &send.target, &action).unwrap();
        // Until the session took it.
        assert_eq!(session.kept().len(), 3);
        session.store.sent("s", &send.target, &action, &sent);
        assert_eq!(session.kept(), kept, "{header}{context}");
    }
}

// Covers: a password is never handed to the drafts file: not from its own
// field, nor from another control bound to the same place or a part of it.
// Owner: surface input rules
#[test]
fn a_password_is_never_kept() {
    let mut session = Session::showing(
        r#"root = Column([token, again, whole])
token = TextField("Token", $/login/token, variant="obscured")
again = TextField("Again", $/login/token)
whole = TextField("All", $/login)"#,
    );
    session.enter("/login/token", json!("hunter2"));
    assert_eq!(
        session
            .store
            .take_input_changes()
            .into_values()
            .flatten()
            .count(),
        0
    );
    session.enter("/login", json!("hunter2"));
    assert_eq!(session.kept(), Vec::<String>::new());
    assert_eq!(session.data(), json!({"login": "hunter2"}));

    // Typed amid a replay whose next call makes the field plain.
    session.call_unseen("surface(\"s\", update=true)\nroot = Column([again])");
    session.store = SurfaceStore::with_unsent(BTreeMap::new());
    session.apply(0);
    session.enter("/login/token", json!("hunter2"));
    session.apply(1);
    session.store.finish_replay();
    assert_eq!(session.kept(), Vec::<String>::new());
}

// Covers: a surface too large to read whole, which may hide a password field,
// keeps nothing, and says so once.
// Owner: surface input rules
#[test]
fn a_surface_too_large_to_read_keeps_nothing_and_says_so() {
    let rows = vec![json!({"id": "row"}); MAX_NODES];
    let code = format!(
        "$/rows = {}\nroot = Column([reason, rows])\nreason = TextField(\"Reason\", $/reason)\nrows = List(_template($/rows, row))\nrow = Text($id)",
        json!(rows)
    );
    for amid_a_replay in [false, true] {
        let mut session = Session::showing(&code);
        if amid_a_replay {
            session.store = SurfaceStore::with_unsent(BTreeMap::new());
            session.apply(0);
        }
        for (typed, told) in [("a", Some(TooLarge)), ("ab", None)] {
            session.enter("/reason", json!(typed));
            assert_eq!(session.store.take_too_large(), told, "{amid_a_replay}");
        }
        session.store.finish_replay();
        assert_eq!(session.kept(), Vec::<String>::new(), "{amid_a_replay}");
    }
}

// Covers: what was entered in a row of a list comes back while the list is
// the same, and never in a row that may stand for another item.
// Owner: surface input rules
#[test]
fn an_input_in_a_row_is_dropped_once_the_agent_changed_the_list() {
    let list = r#"$/people = [{id: "ann"}, {id: "bob"}]
root = List(_template($/people, name))
name = TextField("Name", $name)"#;
    for (later, name) in [
        (None, json!("typed")),
        (
            Some(r#"$/people = [{id: "bob"}, {id: "ann"}]"#),
            Value::Null,
        ),
    ] {
        let mut session = Session::showing(list);
        session.enter("/people/1/name", json!("typed"));
        if let Some(later) = later {
            session.call_unseen(&format!("surface(\"s\", update=true)\n{later}"));
        }
        session.reopen();
        assert_eq!(session.data()["people"][1]["name"], name, "{later:?}");
    }
}
