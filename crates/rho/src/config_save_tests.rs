use pretty_assertions::assert_eq;
use toml_edit::Value;

use super::*;

const READ: &str = "# mine\n[model]\nprovider = \"openai\"\nmodel = \"gpt-5.5\"\n\n[behavior]\npermission_mode = \"ask\"\n";

// Covers: rho's change to a file someone saved since rho read it lands
// beside theirs, or is refused and leaves theirs, never replaces it.
// Owner: config document
#[test]
fn a_change_lands_on_what_someone_else_saved_meanwhile() {
    struct Case {
        name: &'static str,
        change: fn(&mut ConfigDocument),
        saved_meanwhile: String,
        /// The file afterwards, or whether the refusal names a key.
        after: Result<String, Option<&'static str>>,
    }
    let auto: fn(&mut ConfigDocument) =
        |doc| doc.set_value("behavior.permission_mode", Value::from("auto"));
    let cases = [
        Case {
            name: "another key, with a comment",
            change: auto,
            saved_meanwhile: READ.replace("\"gpt-5.5\"", "\"gpt-5.6\" # try it"),
            after: Ok(READ
                .replace("\"gpt-5.5\"", "\"gpt-5.6\" # try it")
                .replace("\"ask\"", "\"auto\"")),
        },
        Case {
            name: "another key of a table rho also adds to",
            change: |doc| doc.set_value("providers.a.base_url", Value::from("http://a")),
            saved_meanwhile: format!("{READ}\n[providers.a]\napi = \"responses\"\n"),
            after: Ok(format!(
                "{READ}\n[providers.a]\napi = \"responses\"\nbase_url = \"http://a\"\n"
            )),
        },
        Case {
            name: "a removal",
            change: |doc| doc.remove("model.model"),
            saved_meanwhile: READ.replace("\"ask\"", "\"plan\""),
            after: Ok(READ
                .replace("\"ask\"", "\"plan\"")
                .replace("model = \"gpt-5.5\"\n", "")),
        },
        Case {
            name: "the same change",
            change: auto,
            saved_meanwhile: READ.replace("\"ask\"", "'auto'"),
            after: Ok(READ.replace("\"ask\"", "'auto'")),
        },
        Case {
            name: "the same key",
            change: auto,
            saved_meanwhile: READ.replace("\"ask\"", "\"plan\""),
            after: Err(Some("behavior.permission_mode")),
        },
        Case {
            name: "text that is not TOML",
            change: auto,
            saved_meanwhile: format!("{READ}[half"),
            after: Err(None),
        },
        Case {
            name: "text the check refuses with the change",
            change: auto,
            saved_meanwhile: format!("refused = true\n{READ}"),
            after: Err(None),
        },
    ];
    for case in cases {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        std::fs::write(&path, READ).unwrap();
        let mut doc = ConfigDocument::read(&path).unwrap();
        (case.change)(&mut doc);
        std::fs::write(&path, &case.saved_meanwhile).unwrap();

        let saved = doc.save(&path, |doc| match doc.get("refused") {
            Some(_) => Err("refused".into()),
            None => Ok(()),
        });

        let saved = saved.map(|doc| doc.text()).map_err(|error| match error {
            SaveError::Overlap(key) => Some(key),
            SaveError::Unusable(_) => None,
            SaveError::Io(error) => panic!("{}: {error}", case.name),
        });
        let expected = case.after.map_err(|key| key.map(str::to_owned));
        let left = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            (&saved, &left),
            (
                &expected,
                expected.as_ref().unwrap_or(&case.saved_meanwhile)
            ),
            "{}",
            case.name
        );
    }
}
