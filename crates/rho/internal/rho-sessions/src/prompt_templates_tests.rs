use super::{expand, load, usage, validate, PromptTemplates};
use pretty_assertions::assert_eq;

#[test]
fn validates_names_and_builtin_conflicts() {
    for (case, names) in [
        ("invalid name", &["code review"][..]),
        ("builtin command conflict", &["model"][..]),
        ("case-insensitive duplicate", &["Review", "review"][..]),
    ] {
        let templates: PromptTemplates = names
            .iter()
            .map(|name| ((*name).into(), "body".into()))
            .collect();
        assert!(validate(&templates).is_err(), "{case}");
    }
    let valid = PromptTemplates::from([("review".into(), "body".into())]);
    assert!(validate(&valid).is_ok());
}

// Covers: for one name, ignoring case, `config.toml` wins over the project's
// file and that over the global one; a file rho cannot use overrides nothing.
// Owner: prompt template discovery.
#[test]
fn config_wins_over_the_project_and_the_project_over_the_home() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let nested = project.path().join("nested");
    std::fs::create_dir_all(project.path().join(".git")).unwrap();
    std::fs::create_dir_all(&nested).unwrap();
    for (root, files) in [
        (
            home.path(),
            &[
                ("Review.md", "global review"),
                ("explain.md", "global explain"),
                ("kept.md", " global kept\n"),
            ][..],
        ),
        (
            project.path(),
            &[
                ("review.md", "project review\n"),
                ("explain.txt", "project explain"),
                ("kept.md", " "),
                ("ignored.json", "ignored"),
            ][..],
        ),
    ] {
        let folder = root.join(".rho/prompts");
        std::fs::create_dir_all(&folder).unwrap();
        for (file, text) in files {
            std::fs::write(folder.join(file), text).unwrap();
        }
    }
    let configured = PromptTemplates::from([("Explain".into(), "configured".into())]);

    assert_eq!(
        load(&nested, Some(home.path()), configured),
        PromptTemplates::from([
            ("Explain".into(), "configured".into()),
            ("kept".into(), "global kept".into()),
            ("review".into(), "project review".into()),
        ])
    );
}

// Covers: only namespaced commands resolve templates, regardless of prefix case;
// short or non-ASCII command names must not panic on byte boundaries.
// Owner: prompt template command parsing
#[test]
fn template_command_prefix_is_case_insensitive_and_utf8_safe() {
    for (command, expected) in [
        ("prompt:review", Some("review")),
        ("PrOmPt:Review", Some("Review")),
        ("prompt:", Some("")),
        ("review", None),
        ("prompt", None),
        ("prompted:review", None),
        ("skill:review", None),
        ("💡💡", None),
    ] {
        assert_eq!(super::command_template_name(command), expected, "{command}");
    }
}

#[test]
fn expands_arguments_into_placeholders_or_appends_them() {
    let cases = [
        // (template, trailing text, expanded)
        ("Review this.", "  src/a.rs ", "Review this. src/a.rs"),
        ("Review this.", "", "Review this."),
        (
            "Literal $0, $x, and $.",
            "text",
            "Literal $0, $x, and $. text",
        ),
        ("Review $ARGUMENTS now.", "a b", "Review a b now."),
        ("Compare $2 with $1.", "old new", "Compare new with old."),
        (
            "Fix $1 in $2.",
            "\"the login bug\" src/auth.rs",
            "Fix the login bug in src/auth.rs.",
        ),
        ("Explain $1 and $3.", "only-one", "Explain only-one and ."),
        ("Fix $1.", "it's broken", "Fix it's."),
        ("$1: costs $0 and $x", "a", "a: costs $0 and $x"),
        ("Use $10.", "1 2 3 4 5 6 7 8 9 ten", "Use ten."),
    ];

    for (template, trailing, expected) in cases {
        assert_eq!(
            expand(template, trailing),
            expected,
            "{template:?} {trailing:?}"
        );
    }
}

#[test]
fn usage_names_the_arguments_a_template_places() {
    let cases = [
        // (template, usage)
        ("Review this.", "/prompt:t [text]"),
        ("Costs $0 and $x.", "/prompt:t [text]"),
        ("Fix $1.", "/prompt:t [$1]"),
        ("Compare $2 with $1, again $2.", "/prompt:t [$1] [$2]"),
        ("Only $3.", "/prompt:t [$1] [$2] [$3]"),
        ("Focus: $ARGUMENTS", "/prompt:t [arguments]"),
        ("Fix $1. Notes: $ARGUMENTS", "/prompt:t [$1] [arguments]"),
        ("Typo $100.", "/prompt:t [$1] … [$100]"),
    ];

    for (template, expected) in cases {
        assert_eq!(usage("prompt:t", template), expected, "{template:?}");
    }
}
