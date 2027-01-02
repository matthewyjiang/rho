use super::*;
use rho_protocol::SetupKind;

// Covers: changing layout order must not route an opaque key into public form
// values, painted text or debug output. Owner: the form's editor bindings.
#[test]
fn reordered_secret_slot_stays_private_across_resize_and_tab() {
    let method = SetupMethod::new(
        "sample",
        "Example",
        SetupKind::Form,
        vec![
            SetupField::new("profile", "Profile", SetupInput::text(None)),
            SetupField::new(
                "credential",
                "API key",
                SetupInput::Key(SetupKeyInput::new(
                    "",
                    SetupKey::None,
                    SetupKeyScope::Server,
                )),
            ),
        ],
    );
    let mut form = Form::new(method, "Example".into());
    form.method.fields.reverse();
    let mut choice = form.choice();
    form.paste(&mut choice, "private-sample");
    form.key(&mut choice, KeyCode::Tab.into());
    form.paste(&mut choice, "work");
    for width in [44, 102] {
        let screen = form
            .frame(&choice, width, /*room*/ 16)
            .lines
            .into_iter()
            .map(|line| line.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(screen.contains("••••") && screen.contains("work"));
        assert!(!screen.contains("private-sample"));
    }
    let params = form.params();
    assert_eq!(params.key.as_deref(), Some("private-sample"));
    assert_eq!(params.values, [("profile".into(), "work".into())].into());
    assert!(!format!("{form:?} {params:?}").contains("private-sample"));
}
