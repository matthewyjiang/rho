use super::*;
use crate::config_writer::meanwhile::before_next;
use pretty_assertions::assert_eq;

fn document(provider: &str, model: &str, body: &str) -> Vec<u8> {
    let fields = serde_yaml_ng::to_string(&serde_json::json!({
        "provider": provider,
        "model": model,
        "mode": "append",
    }))
    .unwrap();
    format!("---\n{fields}---\n{body}").into_bytes()
}

// Covers filesystem-safe names, serialization of exact identities, and non-file collisions.
#[test]
fn new_names_preserve_identity_and_skip_occupied_paths() {
    for (provider, model, expected) in [
        ("provider", "a.b-c_d", "provider_a.b-c_d.md"),
        ("host/v1", "org/model:tag", "host-v1_org-model-tag.md"),
        ("a///::b", "c💥💥d", "a-b_c-d.md"),
        ("a-/-b", "m", "a---b_m.md"),
        ("..", "../m", "_.._..-m.md"),
        ("yes", "1:#'\"", "yes_1-.md"),
    ] {
        let home = tempfile::tempdir().unwrap();
        let edit = ModelPromptEdit::prepare(home.path(), provider, model).unwrap();
        let directory = home.path().join(".rho/model-prompts");
        // The private blank draft must never enter catalog validation.
        assert_eq!(
            ModelPromptCatalog::read(home.path()).unwrap(),
            ModelPromptCatalog::default()
        );
        let occupied = directory.join(expected);
        fs::create_dir(&occupied).unwrap();
        let second = directory.join(format!("{}-2.md", expected.trim_end_matches(".md")));
        fs::create_dir(&second).unwrap();
        let expected = directory.join(format!("{}-3.md", expected.trim_end_matches(".md")));
        let bytes = document(provider, model, "prompt\n");
        fs::write(edit.path(), &bytes).unwrap();
        assert_eq!(edit.finish().unwrap(), EditOutcome::Saved(expected.clone()));
        assert_eq!(fs::read(expected).unwrap(), bytes);
        assert!(occupied.is_dir() && second.is_dir());
        let target = NamedModel {
            provider: provider.into(),
            model: model.into(),
        };
        let saved = ModelPromptCatalog::read(home.path()).unwrap();
        assert!(saved.select(&target).unwrap().prompt.is_some());
    }
}

#[test]
fn unchanged_drafts_do_not_publish_or_rewrite_files() {
    for existing in [false, true] {
        let home = tempfile::tempdir().unwrap();
        let directory = home.path().join(".rho/model-prompts");
        fs::create_dir_all(&directory).unwrap();
        let destination = directory.join("arbitrary name.md");
        let bytes = b"---\r\nprovider: p\r\nmodel: m\r\n---\r\nexact body\r\n";
        if existing {
            fs::write(&destination, bytes).unwrap();
        }
        let edit = ModelPromptEdit::prepare(home.path(), "p", "m").unwrap();
        let draft = edit.path().to_owned();
        if existing {
            assert_eq!(fs::read(&draft).unwrap(), bytes);
        }
        assert_eq!(edit.finish().unwrap(), EditOutcome::Unchanged);
        assert!(!draft.exists());
        assert_eq!(destination.exists(), existing);
        assert!(!directory.join("p_m.md").exists());
    }
}

// Owner: filesystem transaction. CLI E2E owns spawning the editor, not these commit races.
#[test]
fn concurrent_catalog_changes_reject_commit_and_preserve_draft() {
    enum Change {
        Rewrite,
        RewriteDuringTheSave,
        Delete,
        Directory,
        Duplicate,
        NewIdentity,
        Locked,
    }
    for change in [
        Change::Rewrite,
        Change::RewriteDuringTheSave,
        Change::Delete,
        Change::Directory,
        Change::Duplicate,
        Change::NewIdentity,
        Change::Locked,
    ] {
        let home = tempfile::tempdir().unwrap();
        let directory = home.path().join(".rho/model-prompts");
        fs::create_dir_all(&directory).unwrap();
        let original_path = directory.join("custom.md");
        let original = document("p", "m", "original\n");
        if !matches!(change, Change::NewIdentity) {
            fs::write(&original_path, &original).unwrap();
        }
        let edit = ModelPromptEdit::prepare(home.path(), "p", "m").unwrap();
        let draft = edit.path().to_owned();
        let edited = document("p", "m", "edited\n");
        fs::write(&draft, &edited).unwrap();
        let mut lock = None;
        let concurrent = document("p", "m", "concurrent\n");
        match change {
            Change::RewriteDuringTheSave => {
                let (path, theirs) = (original_path.clone(), concurrent.clone());
                before_next(move || fs::write(path, theirs).unwrap());
            }
            Change::Rewrite => fs::write(&original_path, &concurrent).unwrap(),
            Change::Delete => fs::remove_file(&original_path).unwrap(),
            Change::Directory => {
                fs::remove_file(&original_path).unwrap();
                fs::create_dir(&original_path).unwrap();
            }
            Change::Duplicate => fs::write(directory.join("duplicate.md"), &original).unwrap(),
            Change::NewIdentity => fs::write(&original_path, &original).unwrap(),
            Change::Locked => lock = Some(lock_catalog(&directory).unwrap()),
        }
        let before = match change {
            Change::RewriteDuringTheSave => Some(concurrent),
            _ => fs::read(&original_path).ok(),
        };
        let error = edit.finish().unwrap_err();
        // Recovery location is part of the data-loss prevention contract, not UI copy.
        assert!(format!("{error:#}").contains(&draft.display().to_string()));
        assert_eq!(fs::read(&draft).unwrap(), edited);
        assert_eq!(fs::read(&original_path).ok(), before);
        drop(lock);
    }
}

// Covers: a file rho refuses the model's sessions over must open for repair,
// whatever other broken files the folder holds, while two files for the model
// leave no one file to open.
// Owner: model prompt editing.
#[test]
fn a_broken_file_is_repaired_beside_other_broken_files() {
    let home = tempfile::tempdir().unwrap();
    let directory = home.path().join(".rho/model-prompts");
    fs::create_dir_all(&directory).unwrap();
    let broken = directory.join("mine.md");
    let original = b"---\nprovider: p\nmodel: m\nmode: bad\n---\nbody";
    fs::write(&broken, original).unwrap();
    fs::write(directory.join("nameless.md"), "no frontmatter").unwrap();
    let other = b"---\nprovider: other\nmodel: m\n---\n";
    fs::write(directory.join("other.md"), other).unwrap();

    let edit = ModelPromptEdit::prepare(home.path(), "p", "m").unwrap();
    assert_eq!(fs::read(edit.path()).unwrap(), original);
    let repaired = document("p", "m", "body");
    fs::write(edit.path(), &repaired).unwrap();
    assert_eq!(edit.finish().unwrap(), EditOutcome::Saved(broken.clone()));
    assert_eq!(fs::read(&broken).unwrap(), repaired);

    fs::write(directory.join("second.md"), original).unwrap();
    let refused = ModelPromptEdit::prepare(home.path(), "p", "m")
        .err()
        .unwrap();
    assert_eq!(
        refused
            .downcast::<model_prompts::ModelPromptProblem>()
            .unwrap(),
        model_prompts::ModelPromptProblem::Duplicate {
            names: NamedModel {
                provider: "p".into(),
                model: "m".into(),
            },
            paths: vec![broken, directory.join("second.md")],
        }
    );
}

#[test]
fn invalid_drafts_never_replace_live_prompt() {
    for bytes in [
        document("other", "m", "body"),
        document("p", "other", "body"),
        document("p", "m", " \n\t"),
        b"---\nprovider: p\nmodel: m\nmode: invalid\n---\nbody".to_vec(),
        b"---\nprovider: p\nmodel: m\nextra: true\n---\nbody".to_vec(),
        b"not frontmatter".to_vec(),
        vec![0xff],
    ] {
        let home = tempfile::tempdir().unwrap();
        let directory = home.path().join(".rho/model-prompts");
        fs::create_dir_all(&directory).unwrap();
        let live = directory.join("custom.md");
        let original = document("p", "m", "original");
        fs::write(&live, &original).unwrap();
        let edit = ModelPromptEdit::prepare(home.path(), "p", "m").unwrap();
        let draft = edit.path().to_owned();
        fs::write(&draft, &bytes).unwrap();
        assert!(edit.finish().is_err());
        assert_eq!(fs::read(live).unwrap(), original);
        assert_eq!(fs::read(draft).unwrap(), bytes);
    }
}

#[cfg(unix)]
#[test]
fn saves_keep_permissions_and_links_and_refuse_readonly_files() {
    use std::os::unix::fs::{symlink, PermissionsExt};

    for (mode, link) in [(0o640, false), (0o440, false), (0o640, true), (0o440, true)] {
        let home = tempfile::tempdir().unwrap();
        let directory = home.path().join(".rho/model-prompts");
        fs::create_dir_all(&directory).unwrap();
        let target = home.path().join("target");
        let live = directory.join("arbitrary.md");
        let original = document("p", "m", "original");
        fs::write(if link { &target } else { &live }, &original).unwrap();
        if link {
            symlink(&target, &live).unwrap();
        }
        fs::set_permissions(&live, fs::Permissions::from_mode(mode)).unwrap();
        let prepared = ModelPromptEdit::prepare(home.path(), "p", "m");
        if mode == 0o440 {
            assert!(prepared.is_err());
            assert_eq!(fs::read(&live).unwrap(), original);
        } else {
            let edit = prepared.unwrap();
            let bytes = document("p", "m", "edited");
            fs::write(edit.path(), &bytes).unwrap();
            assert_eq!(edit.finish().unwrap(), EditOutcome::Saved(live.clone()));
            assert_eq!(fs::read(&live).unwrap(), bytes);
            assert_eq!(
                fs::metadata(&live).unwrap().permissions().mode() & 0o777,
                mode
            );
        }
        assert_eq!(live.is_symlink(), link);
    }
}

// Covers: a child spawned while the catalog lock is held keeps a copy of the
// lock handle until exec, so dropping the guard must release the lock itself.
// Owner: model prompt catalog locking.
#[cfg(unix)]
#[test]
fn dropped_catalog_lock_is_free_while_an_inherited_handle_is_open() {
    let home = tempfile::tempdir().unwrap();
    let directory = home.path().join(".rho/model-prompts");
    fs::create_dir_all(&directory).unwrap();
    let lock = lock_catalog(&directory).unwrap();
    let inherited = lock.inherited_handle_for_tests();
    drop(lock);
    assert!(lock_catalog(&directory).is_ok());
    drop(inherited);
}
