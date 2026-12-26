use std::sync::{Arc, Mutex};

use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;
use crate::tools::ui::SurfaceRequest;

/// A board: two marked questions, the second with a marked one inside it,
/// an unmarked part, and a marked part `root` does not reach until later.
const BOARD: &str = r#"root = Column([store, deploy, log])
store = Collapsible("Which *store*?", store_text, actions=[store_ok], waits=true)
store_text = Text("File or keyring")
store_ok = Button(Text("File"), action=Event("file"))
deploy = Collapsible("Deploy?", region, actions=[deploy_ok], waits=true)
deploy_ok = Button(Text("Yes"), action=Event("yes"))
region = Collapsible("Where?", region_ok, waits=true)
region_ok = Button(Text("EU"), action=Event("eu"))
log = Collapsible("Done today", log_ok)
log_ok = Button(Text("Hide"), action=Event("hide"))"#;

/// A host, and the titles it last told its follower.
fn followed() -> (SurfaceHost, Arc<Mutex<Vec<Option<String>>>>) {
    let host = SurfaceHost::default();
    let told = Arc::<Mutex<Vec<Option<String>>>>::default();
    host.follow({
        let told = Arc::clone(&told);
        move |waiting, _| {
            *told.lock().unwrap() = waiting.iter().map(|item| item.title.clone()).collect();
        }
    });
    (host, told)
}

fn show(host: &SurfaceHost, call: &str, express: &str) -> usize {
    let request = SurfaceRequest {
        express: express.to_owned(),
        surface: Some("board".to_owned()),
    };
    host.show(call, &request).unwrap();
    host.showed("board")
}

fn press(host: &SurfaceHost, component: &str, name: &str) {
    let action = json!({"version": "1.0", "action": {
        "name": name,
        "surfaceId": "board",
        "sourceComponentId": component,
        "timestamp": "2026-01-01T00:00:00Z",
        "context": {},
    }});
    host.act("board", &action, /*data_model*/ None).unwrap();
}

fn titles(told: &Mutex<Vec<Option<String>>>) -> Vec<String> {
    let told = told.lock().unwrap().clone();
    told.into_iter()
        .map(|title| title.unwrap_or_else(|| "a call".to_owned()))
        .collect()
}

// Covers: only what the user still has to answer may count: marked parts
// the surface draws, less the one an action came from, which counts again
// only once a turn that took the action leaves it there
// Owner: surface host
#[test]
fn a_marked_part_counts_until_answered_and_again_if_the_turn_leaves_it() {
    let (host, told) = followed();
    let shown = show(&host, "call-1", BOARD);
    let at_first = titles(&told);

    // Inside a marked part in a marked part: only the inner one.
    press(&host, "region_ok", "eu");
    let inner_answered = titles(&told);
    press(&host, "log_ok", "hide");
    let unmarked_pressed = titles(&told);
    // Pressed after the turn's last look at the actions: the next takes it.
    host.turn_ended();
    let untaken = titles(&told);
    host.take_actions();
    host.turn_ended();
    let left_there = titles(&told);

    let all = ["Which *store*?", "Deploy?", "Where?"];
    assert_eq!(
        (shown, at_first.as_slice()),
        (3, &all.map(str::to_owned)[..])
    );
    assert_eq!(
        [inner_answered, unmarked_pressed, untaken],
        [(); 3].map(|()| vec![all[0].to_owned(), all[1].to_owned()])
    );
    assert_eq!(left_there, all);

    let marks_dropped = show(
        &host,
        "call-2",
        r#"deploy = Collapsible("Deployed", region, actions=[deploy_ok], waits=false)
region = Collapsible("To the EU", region_ok)"#,
    );
    assert_eq!((marks_dropped, titles(&told)), (1, vec![all[0].to_owned()]));
}

// Covers: a shared Send must answer only the parts it brings an answer for,
// not an empty one nor two that show one field, and must hold them until a
// turn took it, though the surface dropped the controls meanwhile
// Owner: surface host
#[test]
fn shared_send_keeps_the_answers_it_took() {
    let (host, told) = followed();
    show(
        &host,
        "call-1",
        r#"$/rows = [{title: "Store"}, {title: "Log"}, {title: "Deploy"}]
root = Column([list, left, right, send])
list = List(_template($/rows, row))
row = Collapsible($title, field, waits=true)
field = TextField("Answer", $reply)
left = Collapsible("Left", shared, waits=true)
right = Collapsible("Right", shared, waits=true)
shared = TextField("Which?", $/which)
send = Button(Text("Send"), action=Event("send", {rows: $/rows, which: $/which}))"#,
    );
    let action = json!({"action": {
        "sourceComponentId": "send", "name": "send",
        "context": {"rows": [{"reply":"file"}, {"reply":""}, {"reply":"yes"}], "which":"x"}
    }});
    host.act("board", &action, /*data_model*/ None).unwrap();
    let sent = titles(&told);
    show(
        &host,
        "call-2",
        r#"row = Collapsible($title, Text("Pending"), waits=true)"#,
    );
    host.turn_ended();
    let pending = titles(&told);
    host.take_actions();
    host.turn_ended();

    assert_eq!(
        [sent, pending],
        [(); 2].map(|()| ["Log", "Left", "Right"].map(str::to_owned).to_vec())
    );
    assert_eq!(titles(&told), ["Store", "Log", "Deploy", "Left", "Right"]);
}

// Covers: a button that is a choice itself, or sends no marked part's
// control, must answer the part it stands in, and in a list that of its own
// row; one that sends an empty field or a text of two must answer none
// Owner: surface host
#[test]
fn a_button_answers_its_own_part_only_when_the_press_is_the_answer() {
    let express = r#"$/rows = [{id: "a", title: "A"}, {id: "b", title: "B"}]
root = Column([list, plan, note, x, y, both])
list = List(_template($/rows, row))
row = Collapsible($title, say, actions=[yes, no], waits=true)
say = TextField("Note", $note)
yes = Button(Text("Yes"), action=Event("yes", {id: $id, note: $note}))
no = Button(Text("No"), action=Event("no", {id: $id, note: $note}))
plan = Collapsible("Plan", Text("Go on?"), actions=[ok], waits=true)
ok = Button(Text("OK"), action=Event("ok", {note: $/note}))
note = TextField("Note", $/note)
x = Collapsible("X", x_field, actions=[mix], waits=true)
mix = Button(Text("Mix"), action=Event("mix", {said: formatString("${/x} ${/note}")}))
x_field = TextField("X", $/x)
y = Collapsible("Y", y_field, actions=[save], waits=true)
save = Button(Text("Save"), action=Event("save", {y: $/y}))
y_field = TextField("Y", $/y)
both = Button(Text("Both"), action=Event("both", {said: formatString("${/x} ${/y}")}))"#;
    let cases = [
        ("yes", json!({"id": "b", "note": "fine"}), "A Plan X Y"),
        ("no", json!({"id": "b", "note": ""}), "A Plan X Y"),
        ("ok", json!({"note": "soon"}), "A B X Y"),
        ("mix", json!({"said": "one two"}), "A B Plan X Y"),
        ("save", json!({"y": ""}), "A B Plan X Y"),
        ("save", json!({"y": "two"}), "A B Plan X"),
        ("both", json!({"said": "one "}), "A B Plan X Y"),
    ];
    for (button, context, left) in cases {
        let (host, told) = followed();
        show(&host, "call-1", express);
        let action = json!({"action": {
            "sourceComponentId": button, "name": button, "context": context,
        }});
        host.act("board", &action, /*data_model*/ None).unwrap();
        assert_eq!(titles(&told).join(" "), left, "{action}");
    }
}

// Covers: an item must keep its identity when its part is written again,
// and each row a template draws is one of its own, or a list of questions
// counts as one
// Owner: surface host
#[test]
fn items_are_told_apart_by_component_and_place_in_a_list() {
    let ids = |rows: &str, title: &str| {
        let host = SurfaceHost::default();
        let express = format!(
            r#"$/rows = {rows}
root = Column([fixed, list])
fixed = Collapsible("{title}", Text("x"), waits=true)
list = List(_template($/rows, row))
row = Collapsible($text, Text("y"), waits=true)"#
        );
        show(&host, "call-1", &express);
        let waiting = host.state().waiting_on("board");
        waiting.into_iter().map(|item| item.id).collect::<Vec<_>>()
    };
    let two = ids(r#"[{text: "a"}, {text: "b"}]"#, "Before");
    let three = ids(r#"[{text: "c"}, {text: "d"}, {text: "e"}]"#, "After");

    let distinct: HashSet<_> = three.iter().collect();
    assert_eq!((two.len(), three.len(), distinct.len()), (3, 4, 4));
    assert_eq!(two, three[..3]);
}

// Covers: a call that holds its turn for the user must count, though the
// agent marked nothing, but not beside a marked part, and only while it
// waits
// Owner: surface host
#[test]
fn a_waiting_call_counts_while_nothing_marked_does() {
    let (host, told) = followed();
    let _viewer = host.viewer();
    let request = |express: &str| SurfaceRequest {
        express: express.to_owned(),
        surface: Some("board".to_owned()),
    };
    let plain = r#"root = Button(Text("Go"), action=Event("go"))"#;
    let (_, waiting) = host.show_waiting("call-1", &request(plain)).unwrap();
    host.showed("board");
    let unmarked = titles(&told);
    drop(waiting);
    let cancelled = titles(&told);
    let board = r#"root = Column([ask, go])
ask = Collapsible("Go?", Text("now"), waits=true)
go = Button(Text("Go"), action=Event("go"))"#;
    host.reset();
    let (_, _waiting) = host.show_waiting("call-2", &request(board)).unwrap();
    host.showed("board");

    assert_eq!(
        [unmarked, cancelled, titles(&told)],
        [vec!["a call".to_owned()], vec![], vec!["Go?".to_owned()]]
    );
}
