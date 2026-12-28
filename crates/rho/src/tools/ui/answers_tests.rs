use pretty_assertions::assert_eq;
use serde_json::{json, Value};

use super::SurfaceAnswer;
use crate::tools::ui::{SurfaceHost, SurfaceRequest};

/// What an event brings in place of a context, to say its message.
fn message(text: &str) -> Value {
    json!({"userMessage": text})
}

/// Shows `express`, and reads what pressing `button`, whose event `name`
/// brings `context`, answers: each question with its reply.
fn answered(
    express: &str,
    button: &str,
    name: &str,
    context: Value,
) -> Vec<(Option<String>, String)> {
    let host = SurfaceHost::default();
    let request = SurfaceRequest {
        express: express.to_owned(),
        surface: Some("s".to_owned()),
    };
    host.show("call", &request).unwrap();
    let mut action = json!({"action": {
        "name": name,
        "sourceComponentId": button,
        "context": context,
    }});
    if let Some(message) = context.get("userMessage") {
        action["action"]["userMessage"] = message.clone();
    }
    host.act("s", &action, None).unwrap();
    let action = host.take_actions().remove(0);
    let answers = action.answers.into_iter();
    answers
        .map(|SurfaceAnswer { question, reply }| (question, reply))
        .collect()
}

type Expected = &'static [(Option<&'static str>, &'static str)];

/// A name, the surface, the button and its event's name, what the event
/// brings, and the answers.
type Case = (
    &'static str,
    &'static str,
    (&'static str, &'static str),
    Value,
    Expected,
);

fn assert_answers(cases: Vec<Case>) {
    for (case, express, (button, name), context, expected) in cases {
        let expected: Vec<_> = expected
            .iter()
            .map(|(question, reply)| (question.map(str::to_owned), (*reply).to_owned()))
            .collect();
        assert_eq!(answered(express, button, name, context), expected, "{case}");
    }
}

/// A form whose parts stand in no section.
const FORM: &str = r#"$/f = {plan: ["free"]}
root = Column([name, news, plan, seats, note, go, stop])
name = TextField("Name", $/f/name)
news = CheckBox("Email me", $/f/news)
plan = ChoicePicker(label="Plan", options=[{label: "Free", value: "free"}, {label: "Pro", value: "pro"}], value=$/f/plan)
seats = Slider(label="Seats", min=1, max=10, value=$/f/seats)
note = TextField("Note", $/f/note, variant="longText")
go = Button(Text("Submit"), "primary", Event("submit", {f: $/f}))
stop = Button(Text("Cancel"), action=Event("cancel"))"#;

// Covers: the row must name what was answered as the surface asked it: a
// value by its section's title or its control's label, a press by its button.
// What has no value is no answer, nor is a value no control shows.
// Owner: surface answers
#[test]
fn an_answer_is_told_in_the_surfaces_own_words() {
    const BOARD: &str = r#"root = Column([q1, q2, t1, d1, send])
q1 = Collapsible("Which **token** store?", Text("why"), actions=[pick])
pick = ChoicePicker(options=[{label: "File (my pick)", value: "file"}, {label: "Keyring", value: "keyring"}], value=$/a/q1)
q2 = Collapsible("Merge #1?", Column([Text("why"), merge, hold]))
merge = Button(Text("Merge **now**"), action=Event("answer", {choice: "merge"}))
hold = Button(Icon("pause"), action=Event("hold"))
t1 = Collapsible("Renew the certificate", Text("how"), actions=[done])
done = CheckBox("Done", $/a/t1)
d1 = Collapsible("When?", day)
day = DateTimeInput(value=$/a/d1, enableDate=true, label="Day")
send = Button(Text("Send answers"), "primary", Event("answers", {a: $/a}))"#;
    assert_answers(vec![
        (
            "a button in a section",
            BOARD,
            ("merge", "answer"),
            json!({"choice": "merge"}),
            &[(Some("Merge #1?"), "Merge now")],
        ),
        (
            "a button without words",
            BOARD,
            ("hold", "hold"),
            json!({}),
            &[(Some("Merge #1?"), "hold")],
        ),
        (
            "every value under the binding, but for one whose item is gone",
            BOARD,
            ("send", "answers"),
            json!({"a": {"q1": ["file"], "t1": true, "d1": "2027-01-05", "gone": ["x"]}}),
            &[
                (Some("Which token store?"), "File (my pick)"),
                (Some("Renew the certificate"), "Done"),
                (Some("When?"), "Day: 2027-01-05"),
            ],
        ),
        (
            "nothing chosen, cleared and unticked",
            BOARD,
            ("send", "answers"),
            json!({"a": {"q1": [], "t1": false}}),
            &[(None, "Send answers")],
        ),
        (
            "controls outside a section",
            FORM,
            ("go", "submit"),
            json!({"f": {"name": " Ada\u{1b}[31m ", "news": true, "plan": ["pro"], "seats": 4, "note": "a\n\nb"}}),
            &[
                (Some("Name"), "Ada [31m"),
                (None, "Email me"),
                (Some("Plan"), "Pro"),
                (Some("Seats"), "4"),
                (Some("Note"), "a\n\nb"),
            ],
        ),
        (
            "a value the agent filled in, sent as it was",
            FORM,
            ("go", "submit"),
            json!({"f": {"name": "  ", "plan": ["free"]}}),
            &[(Some("Plan"), "Free")],
        ),
    ]);
}

// Covers: an event carries a control also by a part of its place, inside a
// text, or in its message; the row must say those answers too, none for a
// text with nothing entered, and no choice the event doesn't bring
// Owner: surface answers
#[test]
fn an_answer_is_told_however_the_event_carries_it() {
    // The event of the one button, what it brings, and the answer.
    let cases = [
        (
            r#"{first: $/a/q/0}"#,
            json!({"first": "file"}),
            (Some("Which store?"), "File"),
        ),
        (
            r#"{t: formatString("Store: ${/a/q/0}")}"#,
            json!({"t": "Store: keyring"}),
            (Some("Which store?"), "Store: keyring"),
        ),
        (
            r#"{t: formatString("Store: ${/a/q/0}")}"#,
            json!({"t": "Store: "}),
            (None, "Go"),
        ),
        (
            r#"userMessage=formatString("I take ${/a/q/0}")"#,
            message("I take file"),
            (Some("Which store?"), "I take file"),
        ),
        (
            "userMessage=$/a/q",
            message(r#"["keyring"]"#),
            (Some("Which store?"), "Keyring"),
        ),
    ];
    for (event, brought, (question, reply)) in cases {
        let express = format!(
            r#"root = Column([q, go])
q = Collapsible("Which store?", pick)
pick = ChoicePicker(options=[{{label: "File", value: "file"}}, {{label: "Keyring", value: "keyring"}}], value=$/a/q)
go = Button(Text("Go"), action=Event("go", {event}))"#
        );
        assert_eq!(
            answered(&express, "go", "go", brought),
            [(question.map(str::to_owned), reply.to_owned())],
            "{event}"
        );
    }

    const DEPLOY: &str = r#"$/f = {days: ["mon", "tue"]}
root = Column([where, days, ship, day, all])
where = Collapsible("Deploy", Column([env, version]))
env = ChoicePicker(label="To", options=[{label: "Production", value: "prod"}], value=$/f/env)
version = TextField("Version", $/f/version)
days = ChoicePicker(label="Days", options=[{label: "Mon", value: "mon"}, {label: "Tue", value: "tue"}, {label: "Wed", value: "wed"}], value=$/f/days)
ship = Button(Text("Ship"), action=Event("ship", {v: $/f/version}, userMessage=formatString("${/f/version} to ${/f/env/0}")))
day = Button(Text("Day"), action=Event("day", {first: $/f/days/0}))
all = Button(Text("All"), action=Event("all", userMessage=$/f))"#;
    assert_answers(vec![
        (
            "a text that names a value the event brings too",
            DEPLOY,
            ("ship", "ship"),
            json!({"v": "3.4", "userMessage": "3.4 to prod"}),
            &[
                (None, "Ship"),
                (Some("Deploy"), "To: 3.4 to prod"),
                (Some("Deploy"), "Version: 3.4"),
            ],
        ),
        (
            "one choice, of a list the agent filled in",
            DEPLOY,
            ("day", "day"),
            json!({"first": "wed"}),
            &[(None, "Day"), (Some("Days"), "Wed")],
        ),
        (
            "a message that is the whole form",
            DEPLOY,
            ("all", "all"),
            message(r#"{"env":["prod"],"version":"3.4","days":[]}"#),
            &[
                (None, "All"),
                (Some("Deploy"), "To: Production"),
                (Some("Deploy"), "Version: 3.4"),
            ],
        ),
    ]);
}

// Covers: beside values, the button itself is an answer where the user chose
// among several: a rejection with a note must not read as the note alone
// Owner: surface answers
#[test]
fn a_choice_among_buttons_is_told_with_the_values_it_brought() {
    const REVIEW: &str = r#"root = Column([note, yes, no, both])
note = TextField("Note", $/note)
yes = Button(Text("Approve"), action=Event("approve", {note: $/note}))
no = Button(Text("Reject"), action=Event("reject", {note: $/note}))
both = Button(Text("Later"), action=Event("approve", {when: "later", note: $/note}))"#;
    const ALONE: &str = r#"root = Column([note, later, listed, cancel])
note = TextField("Note", $/note)
later = Button(Text("Later"), action=Event("answer", {when: "later", note: $/note}))
listed = Button(Text("Listed"), action=Event("answer", {reply: ["later", $/note]}))
cancel = Button(Text("Cancel"), action=Event("cancel"))"#;
    const SAME_NAME: &str = r#"root = Column([note, yes, no])
note = TextField("Note", $/r/note)
yes = Button(Text("Approve"), action=Event("answer", {review: $/r}, userMessage="Approve"))
no = Button(Text("Reject"), action=Event("answer", {note: $/r/note}, userMessage="Reject"))"#;
    assert_answers(vec![
        (
            "another button sends what holds the note, by the same name",
            SAME_NAME,
            ("no", "answer"),
            json!({"note": "too slow"}),
            &[(None, "Reject"), (Some("Note"), "too slow")],
        ),
        (
            "another button sends the same note",
            REVIEW,
            ("no", "reject"),
            json!({"note": "too slow"}),
            &[(None, "Reject"), (Some("Note"), "too slow")],
        ),
        (
            "the event says more than the note",
            ALONE,
            ("later", "answer"),
            json!({"when": "later", "note": "busy"}),
            &[(None, "Later"), (Some("Note"), "busy")],
        ),
        (
            "the event says more in a list",
            ALONE,
            ("listed", "answer"),
            json!({"reply": ["later", "busy"]}),
            &[(None, "Listed"), (Some("Note"), "busy")],
        ),
    ]);
}

// Covers: a button repeated over a list doesn't say which item it was
// pressed in; the row must name the right item or none, never another's
// Owner: surface answers
#[test]
fn a_button_in_a_list_answers_for_its_own_item_or_for_none() {
    const LIST: &str = r#"$/items = [{id: 1, name: "One"}, {id: 2, name: "Two"}]
root = List(_template($/items, item))
item = Collapsible($name, Column([field, keep, drop]))
field = TextField("Why", $why)
keep = Button(Text("Keep"), action=Event("keep", {id: $id, why: $why}))
drop = Button(Text("Drop"), action=Event("drop"))"#;
    assert_answers(vec![
        (
            "told by what the event carries",
            LIST,
            ("keep", "keep"),
            json!({"id": 2, "why": "used"}),
            &[(Some("Two"), "Why: used")],
        ),
        (
            "not told",
            LIST,
            ("drop", "drop"),
            json!({}),
            &[(None, "drop")],
        ),
    ]);
}

// Covers: a password must not reach the transcript, whatever else on the
// surface is bound to its place, above it, or no longer drawn
// Owner: surface answers
#[test]
fn a_password_is_only_told_as_filled_in() {
    let cases = [
        (
            "bound twice, and into every label",
            r#"$/a = {pw: "hunter2"}
root = Collapsible(formatString("Sign in ${/a/pw}"), Column([plain, pw, pick, tick, go, other]))
plain = TextField("Seen", $/a/pw)
pw = TextField("Password", $/a/pw, variant="obscured")
pick = ChoicePicker(label=$/a/pw, options=[{label: "Y", value: "y"}], value=$/a/pick)
tick = CheckBox($/a/pw, $/a/tick)
go = Button(Text($/a/pw), action=Event("go", {a: $/a, more: "x"}))
other = TextField("All", $/a)"#,
            json!({"a": {"pw": "hunter2", "pick": ["y"], "tick": true}, "more": "x"}),
            vec![
                (Some("Sign in"), "go"),
                (Some("Sign in"), "Password filled in"),
                (Some("Sign in"), "Y"),
                (Some("Sign in"), "ticked"),
            ],
        ),
        (
            "prefilled, and not carried",
            r#"$/pw = "hunter2"
root = Column([pw, go])
pw = TextField("Password", $/pw, variant="obscured")
go = Button(Text(formatString("Use ${/pw}")), action=Event("go"))"#,
            json!({}),
            vec![(None, "Use")],
        ),
        (
            "inside a text",
            r#"root = Column([name, pw, go])
name = TextField("Name", $/name)
pw = TextField("Password", $/pw, variant="obscured")
go = Button(Text("Go"), action=Event("go", {t: formatString("key=${/pw}")}, userMessage=formatString("${/name}:${/pw}")))"#,
            json!({"t": "key=hunter2", "userMessage": "ada:hunter2"}),
            vec![(None, "Password filled in")],
        ),
        (
            "in a message that is the whole form",
            r#"root = Column([all, name, pw, go])
all = TextField("All", $/a)
name = TextField("Name", $/a/name)
pw = TextField("Password", $/a/pw, variant="obscured")
go = Button(Text("Go"), action=Event("go", userMessage=$/a))"#,
            json!({"userMessage": r#"{"name":"ada","pw":"hunter2"}"#}),
            vec![(Some("Name"), "ada"), (None, "Password filled in")],
        ),
        (
            "in a text whose template is data",
            r#"$/note = "Key ${/pw}"
root = Column([note, pw, go])
note = TextField("Note", $/note)
pw = TextField("Password", $/pw, variant="obscured")
go = Button(Text("Go"), action=Event("go", {t: formatString($/note)}))"#,
            json!({"t": "Key hunter2"}),
            vec![(None, "Go")],
        ),
        (
            "in a list",
            r#"$/l = [{pw: ""}]
root = Column([rows, go])
rows = List(_template($/l, row))
row = Column([TextField("Password", $pw, variant="obscured"), TextField("Again", $pw)])
go = Button(Text("Go"), action=Event("go", {l: $/l}))"#,
            json!({"l": [{"pw": "hunter2"}]}),
            vec![(None, "Password filled in")],
        ),
    ];
    for (case, express, context, expected) in cases {
        let answers = answered(express, "go", "go", context);
        let read: Vec<_> = answers
            .iter()
            .map(|(question, reply)| (question.as_deref(), reply.as_str()))
            .collect();
        assert_eq!(read, expected, "{case}");
    }

    // The user typed it before an update showed the same place in clear.
    let host = SurfaceHost::default();
    let show = |call: &str, express: &str| {
        let request = SurfaceRequest {
            express: express.to_owned(),
            surface: Some("s".to_owned()),
        };
        host.show(call, &request).unwrap();
    };
    show(
        "1",
        r#"root = Column([pw])
pw = TextField("Password", $/pw, variant="obscured")"#,
    );
    show(
        "2",
        r#"surface("s", update=true)
root = Column([seen, go])
seen = TextField("Seen", $/pw)
go = Button(Text("Go"), action=Event("go", {pw: $/pw}))"#,
    );
    let action = json!({"action": {
        "name": "go", "sourceComponentId": "go", "context": {"pw": "hunter2"},
    }});
    host.act("s", &action, None).unwrap();
    assert_eq!(
        host.take_actions()[0].answers,
        [SurfaceAnswer {
            question: None,
            reply: "Go".to_owned(),
        }]
    );
}

// Covers: the words are read as the action arrives, so an item the agent
// removes before a turn takes the action still says what was answered
// Owner: surface answers
#[test]
fn an_item_removed_before_the_turn_keeps_its_answer() {
    let host = SurfaceHost::default();
    let show = |call: &str, express: &str| {
        let request = SurfaceRequest {
            express: express.to_owned(),
            surface: Some("s".to_owned()),
        };
        host.show(call, &request).unwrap();
    };
    show(
        "1",
        r#"root = Column([q, rest])
q = Collapsible("Merge?", Text("why"), actions=[yes])
yes = Button(Text("Yes"), action=Event("answer"))
rest = Text("rest")"#,
    );
    let action = json!({"action": {
        "name": "answer", "sourceComponentId": "yes", "context": {},
    }});
    host.act("s", &action, None).unwrap();
    show("2", "surface(\"s\", update=true)\nroot = Column([rest])");

    assert_eq!(
        host.take_actions()[0].answers,
        [SurfaceAnswer {
            question: Some("Merge?".to_owned()),
            reply: "Yes".to_owned(),
        }]
    );
}
