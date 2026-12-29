use super::*;
use pretty_assertions::assert_eq;
use tempfile::TempDir;

fn model(provider: &str, model: &str) -> PromptModel {
    PromptModel::Rho {
        provider: provider.to_owned(),
        model: model.to_owned(),
    }
}

fn catalog(files: &[(&str, &str)]) -> TempDir {
    let home = tempfile::tempdir().unwrap();
    let directory = home.path().join(".rho/model-prompts");
    fs::create_dir_all(&directory).unwrap();
    for (name, content) in files {
        fs::write(directory.join(name), content).unwrap();
    }
    home
}

fn named(provider: &str, model: &str) -> Option<NamedModel> {
    Some(NamedModel {
        provider: provider.to_owned(),
        model: model.to_owned(),
    })
}

// Covers: a broken file must still name its model when provider and model can
// both be read, since only that refuses the model's sessions, and must name
// none otherwise, since then it can only warn.
// Owner: model prompt parser.
#[test]
fn broken_files_name_a_model_only_when_provider_and_model_can_be_read() {
    let own = || named("p", "m");
    let cases: [(&[u8], Option<NamedModel>); 21] = [
        (
            b"---\nprovider: p\nmodel: m\nmode: invalid\n---\nbody",
            own(),
        ),
        (b"---\nprovider: p\nmodel: m\nmode: null\n---\nbody", own()),
        (
            b"---\nprovider: p\nmodel: m\nmode: append\nmode: append\n---\nbody",
            own(),
        ),
        (
            b"---\nprovider: p\nmodel: m\nunknown: true\n---\nbody",
            own(),
        ),
        (b"---\nprovider: p\nmodel: m\n---", own()),
        (b"---\nprovider: p\nmodel: m\n---\n \t\n", own()),
        (b"", None),
        (b"body without frontmatter", None),
        (b"\n---\nprovider: p\nmodel: m\n---\nbody", None),
        (b"---\nprovider: p\nmodel: m\nbody", None),
        (b"---\n---\nbody", None),
        (b"---\nprovider: p\n---\nbody", None),
        (b"---\nmodel: m\n---\nbody", None),
        (b"---\nprovider: ''\nmodel: m\n---\nbody", None),
        (b"---\nprovider: p\nmodel: ' '\n---\nbody", None),
        (b"---\nprovider: ' p'\nmodel: m\n---\nbody", None),
        (b"---\nprovider: p\nmodel: 123\n---\nbody", None),
        (b"---\nprovider: null\nmodel: m\n---\nbody", None),
        (b"---\nprovider: p\nprovider: q\nmodel: m\n---\nbody", None),
        (b"---\nprovider: p\nmodel: m\nmode: [\n---\nbody", None),
        (b"---\nprovider: p\nmodel: m\n---\nnot UTF-8: \xff", None),
    ];
    for (bytes, names) in cases {
        let file = ModelPromptFile::parse("test.md".into(), bytes.to_vec());
        let source = String::from_utf8_lossy(bytes);
        assert!(file.prompt.is_err(), "{source:?}");
        assert_eq!(file.names, names, "{source:?}");
    }
}

#[test]
fn preserves_body_and_hashes_complete_source() {
    for (mode_field, mode) in [
        ("", ModelPromptMode::Append),
        ("mode: append\n", ModelPromptMode::Append),
        ("mode: replace\n", ModelPromptMode::Replace),
    ] {
        for newline in ["\n", "\r\n"] {
            let body = "\n  Keep formatting.\n---\n".replace('\n', newline);
            let source = format!("---\nprovider: p\nmodel: org/model:tag\n{mode_field}---\n")
                .replace('\n', newline)
                + &body;
            let path = Path::new("arbitrary.md");
            let (_, actual) = parse(path, &source).unwrap();
            assert_eq!(
                actual,
                ModelPrompt {
                    path: path.to_owned(),
                    mode,
                    body,
                    sha256: hex::encode(Sha256::digest(source.as_bytes())),
                }
            );
        }
    }
}

// Covers exact identity selection independent of filenames and nonrecursive discovery.
#[test]
fn discovery_matches_exact_identity_only() {
    let source = "---\nprovider: Provider\nmodel: org/model\n---\nbody\n";
    let home = catalog(&[
        ("arbitrary name.md", source),
        (
            "another-provider.md",
            "---\nprovider: Other\nmodel: org/model\n---\nother provider",
        ),
        (
            "another-model.md",
            "---\nprovider: Provider\nmodel: another/model\n---\nother model",
        ),
        ("ignored.txt", "malformed"),
    ]);
    let nested = home.path().join(".rho/model-prompts/nested.md");
    fs::create_dir(&nested).unwrap();
    fs::write(nested.join("invalid.md"), "malformed").unwrap();
    let path = home.path().join(".rho/model-prompts/arbitrary name.md");
    let expected = parse(&path, source).unwrap().1;
    for (provider, id, selected) in [
        ("Provider", "org/model", Some(expected)),
        ("provider", "org/model", None),
        ("Provider", "model", None),
        ("Provider", "org/model-extra", None),
    ] {
        assert_eq!(
            load(Some(home.path()), &model(provider, id)).unwrap(),
            SelectedModelPrompt {
                prompt: selected,
                ignored: Vec::new(),
            }
        );
    }
}

/// The names of the files a session uses, is refused over, and ignores.
#[derive(Debug, PartialEq)]
enum Outcome {
    Opens {
        with: Option<&'static str>,
        ignoring: Vec<Vec<&'static str>>,
    },
    Refused(Vec<&'static str>),
}

// Covers: a broken file, or two for one model, must stop the sessions of the
// model named and no others, which are told of it.
// Owner: the model prompt rule, which every session and `rho doctor` apply.
#[test]
fn a_problem_refuses_only_sessions_on_the_model_it_names() {
    const VALID: &str = "---\nprovider: p\nmodel: m\n---\nbody";
    const BROKEN: &str = "---\nprovider: p\nmodel: m\nmode: bad\n---\nbody";
    const NAMELESS: &str = "no frontmatter";
    const OTHER: &str = "---\nprovider: other\nmodel: m\n---\nbody";
    const FILES: [&str; 3] = ["a.md", "b.md", "c.md"];
    let opens = |with, ignoring| Outcome::Opens { with, ignoring };
    let a = || vec!["a.md"];
    let ab = || vec!["a.md", "b.md"];
    // The files, then what a session on p/m does, and one on other/m.
    let cases = [
        (vec![], opens(None, vec![]), opens(None, vec![])),
        (
            vec![VALID],
            opens(Some("a.md"), vec![]),
            opens(None, vec![]),
        ),
        (vec![BROKEN], Outcome::Refused(a()), opens(None, vec![a()])),
        (
            vec![VALID, VALID],
            Outcome::Refused(ab()),
            opens(None, vec![ab()]),
        ),
        (
            vec![VALID, BROKEN],
            Outcome::Refused(ab()),
            opens(None, vec![ab()]),
        ),
        (
            vec![BROKEN, BROKEN],
            Outcome::Refused(ab()),
            opens(None, vec![ab()]),
        ),
        (
            vec![NAMELESS, VALID, OTHER],
            opens(Some("b.md"), vec![a()]),
            opens(Some("c.md"), vec![a()]),
        ),
        (
            vec![BROKEN, OTHER, NAMELESS],
            Outcome::Refused(a()),
            opens(Some("b.md"), vec![a(), vec!["c.md"]]),
        ),
    ];
    for (sources, own, other) in cases {
        let files: Vec<_> = FILES.into_iter().zip(sources.iter().copied()).collect();
        let home = catalog(&files);
        let name = |path: &PathBuf| FILES.into_iter().find(|name| path.ends_with(name)).unwrap();
        let names = |problem: &ModelPromptProblem| match problem {
            ModelPromptProblem::Broken { path, .. } => vec![name(path)],
            ModelPromptProblem::Duplicate { paths, .. } => paths.iter().map(name).collect(),
        };
        for (provider, expected) in [("p", own), ("other", other)] {
            let outcome = match load(Some(home.path()), &model(provider, "m")) {
                Ok(selected) => Outcome::Opens {
                    with: selected.prompt.as_ref().map(|prompt| name(&prompt.path)),
                    ignoring: selected.ignored.iter().map(names).collect(),
                },
                Err(error) => {
                    let problem = error.downcast::<ModelPromptProblem>().unwrap();
                    Outcome::Refused(names(&problem))
                }
            };
            assert_eq!(outcome, expected, "{provider}/m with {sources:?}");
        }
    }
}

#[test]
fn missing_catalog_is_optional_but_invalid_directory_is_an_io_error() {
    let home = tempfile::tempdir().unwrap();
    let target = model("p", "m");
    for path in [None, Some(home.path())] {
        assert_eq!(load(path, &target).unwrap(), SelectedModelPrompt::default());
    }
    fs::create_dir(home.path().join(".rho")).unwrap();
    fs::write(home.path().join(".rho/model-prompts"), "not a directory").unwrap();
    let error = load(Some(home.path()), &target).unwrap_err();
    assert!(error.downcast_ref::<std::io::Error>().is_some());
    let external = PromptModel::ExternalCli {
        runtime: rho_other_agents::agent_runtime::AgentRuntime::ClaudeCli,
        requested: None,
        resolved: None,
    };
    assert_eq!(
        load(Some(home.path()), &external).unwrap(),
        SelectedModelPrompt::default()
    );
}

// Covers: a link to nothing can't be read, which must neither stop a session
// nor go unreported.
#[cfg(unix)]
#[test]
fn a_dangling_link_is_a_problem_that_names_no_model() {
    let home = catalog(&[]);
    let link = directory(home.path()).join("dangling.md");
    std::os::unix::fs::symlink("missing", &link).unwrap();
    let selected = load(Some(home.path()), &model("p", "m")).unwrap();
    let [ModelPromptProblem::Broken {
        path, names: None, ..
    }] = &selected.ignored[..]
    else {
        panic!("{selected:?}");
    };
    assert_eq!((selected.prompt, path), (None, &link));
}
