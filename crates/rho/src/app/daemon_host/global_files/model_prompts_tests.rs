use std::fs;

use pretty_assertions::assert_eq;
use rho_protocol::ModelPromptFile as Replaces;
use tempfile::TempDir;

use super::{text_file::revision, *};

/// A temporary home, never the process's own.
struct Home {
    dir: TempDir,
    folder: PathBuf,
}

/// What a client sends: the provider, model, mode and text.
type Sent<'a> = (&'a str, &'a str, WireMode, &'a str);

const APPEND: WireMode = WireMode::Append;
const REPLACE: WireMode = WireMode::Replace;
const INVALID: Result<String, ErrorCode> = Err(ErrorCode::InvalidParams);

impl Home {
    fn with(files: &[(&str, &str)]) -> Self {
        let dir = TempDir::new().unwrap();
        let folder = directory(dir.path());
        fs::create_dir_all(&folder).unwrap();
        for (file, text) in files {
            fs::write(folder.join(file), text).unwrap();
        }
        Self { dir, folder }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    /// The `.md` files of the folder with their text, in name order.
    fn files(&self) -> Vec<(String, String)> {
        ModelPromptCatalog::read(self.path())
            .unwrap()
            .files
            .into_iter()
            .map(|file| {
                let text = String::from_utf8(file.bytes.unwrap()).unwrap();
                (text_file::name(&file.path), text)
            })
            .collect()
    }

    fn add(&self, sent: Sent<'_>) -> Result<String, ErrorCode> {
        self.set(None, sent)
    }

    /// Edits `file` as a client that just read it.
    fn edit(&self, file: &str, sent: Sent<'_>) -> Result<String, ErrorCode> {
        let read = fs::read(self.folder.join(file)).ok();
        self.set(
            Some(Replaces::new(file.into(), revision(read.as_deref()))),
            sent,
        )
    }

    fn set(
        &self,
        replaces: Option<Replaces>,
        (provider, model, mode, text): Sent<'_>,
    ) -> Result<String, ErrorCode> {
        set(
            self.path(),
            ModelPromptsFileSetParams::new(
                replaces,
                provider.into(),
                model.into(),
                mode,
                text.into(),
            ),
        )
        .map(|response| {
            let written = fs::read(self.folder.join(&response.file)).unwrap();
            assert_eq!(response.revision, revision(Some(&written)));
            response.file
        })
        .map_err(code)
    }

    fn delete(&self, file: &str, read: Option<&[u8]>) -> Result<(), ErrorCode> {
        delete(
            self.path(),
            ModelPromptsFileDeleteParams::new(file.into(), revision(read)),
        )
        .map(drop)
        .map_err(code)
    }
}

fn code(error: RpcError) -> ErrorCode {
    error.error_code().unwrap()
}

fn owned(files: &[(&str, &str)]) -> Vec<(String, String)> {
    files
        .iter()
        .map(|(file, text)| ((*file).into(), (*text).into()))
        .collect()
}

// Covers: the list names a file's model, mode and text as far as they can be
// read, and says `used` of exactly the files a session on that model gets.
// Owner: model prompt files.
#[test]
fn the_list_shows_what_a_session_on_each_model_uses() {
    let home = Home::with(&[
        (
            "bad-mode.md",
            "---\nprovider: p\nmodel: mode\nmode: x\n---\nbody",
        ),
        (
            "empty.md",
            "---\nprovider: p\nmodel: empty\nmode: replace\n---\n",
        ),
        ("good.md", "---\nprovider: p\nmodel: good\n---\n\nbody\n"),
        ("half.md", "---\nprovider: p\n---\nbody"),
        ("notes.md", "just notes"),
        ("not-listed.txt", "x"),
        ("open.md", "---\nprovider: p\nmodel: open\n"),
        ("twice-1.md", "---\nprovider: p\nmodel: twice\n---\none"),
        (
            "twice-2.md",
            "---\nprovider: p\nmodel: twice\nx: 1\n---\ntwo",
        ),
        ("yaml.md", "---\nprovider: [\n---\nbody"),
    ]);
    fs::write(home.folder.join("latin1.md"), b"caf\xe9").unwrap();

    let listed = list(home.path()).unwrap();
    assert_eq!(listed.directory, home.folder);
    let shown: Vec<_> = listed
        .prompts
        .iter()
        .map(|prompt| {
            (
                prompt.file.as_str(),
                prompt.model.as_deref(),
                prompt.mode,
                prompt.text.as_deref(),
                prompt.status == ModelPromptStatus::Used,
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            ("bad-mode.md", Some("mode"), None, Some("body"), false),
            ("empty.md", Some("empty"), Some(REPLACE), Some(""), false),
            (
                "good.md",
                Some("good"),
                Some(APPEND),
                Some("\nbody\n"),
                true
            ),
            ("half.md", None, Some(APPEND), Some("body"), false),
            ("latin1.md", None, None, None, false),
            ("notes.md", None, None, Some("just notes"), false),
            (
                "open.md",
                None,
                None,
                Some("---\nprovider: p\nmodel: open\n"),
                false
            ),
            (
                "twice-1.md",
                Some("twice"),
                Some(APPEND),
                Some("one"),
                false
            ),
            (
                "twice-2.md",
                Some("twice"),
                Some(APPEND),
                Some("two"),
                false
            ),
            ("yaml.md", None, None, Some("body"), false),
        ]
    );
    let catalog = ModelPromptCatalog::read(home.path()).unwrap();
    for prompt in &listed.prompts {
        assert_eq!(prompt.provider.is_some(), prompt.model.is_some());
        let (Some(provider), Some(model)) = (prompt.provider.clone(), prompt.model.clone()) else {
            continue;
        };
        let used = catalog
            .select(&NamedModel { provider, model })
            .ok()
            .and_then(|selected| selected.prompt)
            .map(|prompt| text_file::name(&prompt.path));
        let listed = (prompt.status == ModelPromptStatus::Used).then(|| prompt.file.clone());
        assert_eq!(used, listed, "{}", prompt.file);
    }
}

// Covers: a write leaves a file a session on the model uses, with the text as
// sent; it keeps frontmatter that already says the same byte for byte, and
// the file's line endings when it must write its own; a broken file is
// repaired in place, for its model or another.
// Owner: model prompt files.
#[test]
fn a_write_leaves_a_file_the_models_sessions_use() {
    let mine = "---\r\n# mine\r\nmodel: \"m\"\r\nprovider: p\r\n---\r\n";
    let crlf = "---\r\nprovider: p\r\nmodel: m\r\nmode: replace\r\n---\r\n";
    let lf = "---\nprovider: p\nmodel: m\nmode: append\n---\n";
    let cases: &[(&str, Sent<'_>, &str)] = &[
        // Frontmatter that says the same.
        (&format!("{mine}old"), ("p", "m", APPEND, "a\nb"), mine),
        (
            "---\nprovider: p\nmodel: m\nmode: append\n---",
            ("p", "m", APPEND, "new"),
            lf,
        ),
        // Frontmatter that does not.
        (&format!("{mine}old"), ("p", "m", REPLACE, "new"), crlf),
        (
            "---\nprovider: p\nmodel: m\nmode: x\n---\nold",
            ("p", "m", APPEND, "new"),
            lf,
        ),
        (
            "---\nprovider: p\nmodel: m\nx: 1\n---\nold",
            ("p", "m", APPEND, "new"),
            lf,
        ),
        (
            "---\nprovider: p\nmodel: other\n---\n",
            ("p", "m", APPEND, "new"),
            lf,
        ),
        (
            "just notes\r\n",
            ("p", "m", REPLACE, "just notes\r\n"),
            crlf,
        ),
        ("", ("p", "m", APPEND, "---\nnot: frontmatter\n---\n"), lf),
    ];
    for (before, sent, head) in cases {
        let home = Home::with(&[("mine.md", before)]);
        assert_eq!(home.edit("mine.md", *sent), Ok("mine.md".into()));
        assert_eq!(
            home.files(),
            owned(&[("mine.md", &format!("{head}{}", sent.3))]),
            "{before:?}"
        );
        assert_eq!(
            list(home.path()).unwrap().prompts[0].status,
            ModelPromptStatus::Used
        );
    }

    // A new file has a free name, and YAML that reads back the same ids.
    let home = Home::with(&[("yes_1-.md", "just notes")]);
    let added = home.add(("yes", "1:#'\"", REPLACE, "new\n"));
    assert_eq!(added, Ok("yes_1--2.md".into()));
    let listed = list(home.path()).unwrap();
    let prompt = &listed.prompts[0];
    assert_eq!(
        (
            prompt.file.as_str(),
            prompt.provider.as_deref(),
            prompt.model.as_deref(),
            prompt.mode,
            prompt.text.as_deref(),
            &prompt.status,
        ),
        (
            "yes_1--2.md",
            Some("yes"),
            Some("1:#'\""),
            Some(REPLACE),
            Some("new\n"),
            &ModelPromptStatus::Used,
        )
    );
}

// Covers: a write that would leave two files for one model, move a used file
// to another model, or leave a file rho refuses is refused, and one over a
// file changed since it was read is a conflict; none changes a file.
// Owner: model prompt files.
#[test]
fn a_refused_write_changes_nothing() {
    let files = [
        (
            "broken.md",
            "---\nprovider: p\nmodel: broken\nmode: x\n---\nbody",
        ),
        ("good.md", "---\nprovider: p\nmodel: good\n---\nbody"),
        ("notes.md", "just notes"),
        ("twice-1.md", "---\nprovider: p\nmodel: twice\n---\none"),
        ("twice-2.md", "---\nprovider: p\nmodel: twice\n---\ntwo"),
    ];
    let home = Home::with(&files);
    for model in ["good", "broken", "twice"] {
        assert_eq!(home.add(("p", model, APPEND, "new")), INVALID, "{model}");
        assert_eq!(
            home.edit("notes.md", ("p", model, APPEND, "new")),
            INVALID,
            "{model}"
        );
    }
    let refused: &[(&str, Sent<'_>)] = &[
        ("good.md", ("p", "free", APPEND, "new")),
        ("good.md", ("q", "good", APPEND, "new")),
        ("good.md", ("p", "good", APPEND, " \n")),
        ("good.md", ("p", "good", WireMode::Unknown, "new")),
        ("notes.md", ("p", "a b", APPEND, "new")),
        ("notes.md", ("", "free", APPEND, "new")),
        ("twice-1.md", ("p", "twice", APPEND, "new")),
    ];
    for (file, sent) in refused {
        assert_eq!(home.edit(file, *sent), INVALID, "{file} {sent:?}");
    }
    let stale = Replaces::new("good.md".into(), revision(Some(b"stale")));
    let gone = Replaces::new("gone.md".into(), revision(None));
    for replaces in [stale, gone] {
        assert_eq!(
            home.set(Some(replaces), ("p", "good", APPEND, "new")),
            Err(ErrorCode::ConfigConflict)
        );
    }
    assert_eq!(
        home.delete("good.md", Some(b"stale")),
        Err(ErrorCode::ConfigConflict)
    );
    assert_eq!(home.files(), owned(&files));

    // One of two files for a model may be given another.
    assert_eq!(
        home.edit("twice-1.md", ("p", "free", APPEND, "one")),
        Ok("twice-1.md".into())
    );
}

// Covers: no `file` a client sends reaches outside the folder or a file that
// is no model prompt, whatever its revision.
// Owner: model prompt files.
#[test]
fn a_file_cannot_name_anything_outside_the_folder() {
    let home = Home::with(&[("notes.txt", "x")]);
    let outside = home.path().join(".rho/outside.md");
    fs::write(&outside, "x").unwrap();
    fs::create_dir(home.folder.join("sub")).unwrap();
    fs::write(home.folder.join("sub/inner.md"), "x").unwrap();
    for file in [
        "../outside.md",
        "sub/inner.md",
        "./notes.md",
        "notes.md/",
        outside.to_str().unwrap(),
        "..",
        "",
        ".md",
        ".edit.lock",
        "notes.txt",
    ] {
        let read = Replaces::new(file.into(), revision(Some(b"x")));
        assert_eq!(
            (
                home.set(Some(read), ("p", "m", APPEND, "new")),
                home.delete(file, Some(b"x")),
            ),
            (INVALID, Err(ErrorCode::InvalidParams)),
            "{file:?}"
        );
    }
    assert_eq!(fs::read_to_string(&outside).unwrap(), "x");
    assert!(home.folder.join("sub/inner.md").exists());
}

// Covers: a client's write and `rho model-prompt edit` never overwrite each
// other: while one saves the other is refused, and an editor open since
// before the client's write does not save over it.
// Owner: model prompt catalog locking.
#[test]
fn a_write_and_the_editor_exclude_each_other() {
    use rho_sessions::prompt::model_prompt_edit::ModelPromptEdit;

    let home = Home::with(&[("a.md", "---\nprovider: p\nmodel: m\n---\nold")]);
    let held = lock_catalog(&home.folder).unwrap();
    assert_eq!(
        home.edit("a.md", ("p", "m", APPEND, "new")),
        Err(ErrorCode::ConfigConflict)
    );
    drop(held);

    let editor = ModelPromptEdit::prepare(home.path(), "p", "m").unwrap();
    let edited = "---\nprovider: p\nmodel: m\n---\nby the editor";
    fs::write(editor.path(), edited).unwrap();
    home.edit("a.md", ("p", "m", APPEND, "new")).unwrap();
    editor.finish().unwrap_err();
    assert_eq!(
        home.files(),
        owned(&[("a.md", "---\nprovider: p\nmodel: m\n---\nnew")])
    );
}

// Covers: a write that would reach another file of the folder through a link,
// or make one, is refused, since two files would then name the model; the
// link can still be deleted.
// Owner: model prompt files on Unix, where people link them.
#[cfg(unix)]
#[test]
fn a_write_through_a_link_never_leaves_two_files_for_a_model() {
    use std::os::unix::fs::symlink;

    let text = "---\nprovider: p\nmodel: m\n---\nbody";
    let home = Home::with(&[("real.md", text)]);
    let elsewhere = home.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    fs::write(elsewhere.join("kept"), "notes").unwrap();
    for (link, target) in [
        ("inside.md", "real.md"),
        ("makes.md", "../model-prompts/new.md"),
        ("one.md", "../../elsewhere/kept"),
        ("two.md", "../../elsewhere/../elsewhere/kept"),
        ("gone-1.md", "../../elsewhere/gone"),
        ("gone-2.md", "../../elsewhere/../elsewhere/gone"),
        ("chain.md", "end.md"),
        ("end.md", "../../elsewhere/missing"),
        ("holds-the-name.md", "p_free.md"),
    ] {
        symlink(target, home.folder.join(link)).unwrap();
        assert!(home.folder.join(link).is_symlink());
    }
    for file in [
        "inside.md",
        "real.md",
        "makes.md",
        "one.md",
        "two.md",
        "gone-1.md",
        "gone-2.md",
        "chain.md",
        "end.md",
    ] {
        assert_eq!(
            home.edit(file, ("p", "free", APPEND, "new")),
            INVALID,
            "{file}"
        );
    }
    // An added file would be the missing target of a link.
    assert_eq!(home.add(("p", "free", APPEND, "new")), INVALID);
    for missing in [
        home.folder.join("new.md"),
        home.folder.join("p_free.md"),
        elsewhere.join("gone"),
        elsewhere.join("missing"),
    ] {
        assert!(!missing.exists(), "{}", missing.display());
    }

    home.delete("inside.md", Some(text.as_bytes())).unwrap();
    assert_eq!(
        home.edit("real.md", ("p", "m", APPEND, "new")),
        Ok("real.md".into())
    );
}

// Covers: a linked file is written through and keeps its link, one whose
// target is missing creates it, and a delete removes the link alone; an
// edited file keeps its mode, and a read-only one its text.
// Owner: model prompt files on Unix, where people link them.
#[cfg(unix)]
#[test]
fn links_and_modes_survive_a_write() {
    use std::os::unix::fs::{symlink, PermissionsExt};

    let text = "---\nprovider: p\nmodel: m\n---\nold";
    let home = Home::with(&[]);
    let kept = home.path().join("kept.md");
    fs::write(&kept, text).unwrap();
    fs::set_permissions(&kept, fs::Permissions::from_mode(0o640)).unwrap();
    let link = home.folder.join("a.md");
    symlink("../../kept.md", &link).unwrap();
    let missing = home.path().join("missing.md");
    // Through a second link, as from a dotfiles repository to a mount.
    symlink(&missing, home.path().join("hop.md")).unwrap();
    symlink("../../hop.md", home.folder.join("gone.md")).unwrap();

    home.edit("a.md", ("p", "m", APPEND, "new")).unwrap();
    let written = "---\nprovider: p\nmodel: m\n---\nnew";
    assert_eq!(fs::read_link(&link).unwrap(), Path::new("../../kept.md"));
    assert_eq!(fs::read_to_string(&kept).unwrap(), written);
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&kept), 0o640);

    home.edit("gone.md", ("p", "back", APPEND, "back")).unwrap();
    assert!(home.folder.join("gone.md").is_symlink());
    assert!(home.path().join("hop.md").is_symlink());
    assert!(fs::read_to_string(&missing).unwrap().ends_with("back"));

    fs::set_permissions(&kept, fs::Permissions::from_mode(0o440)).unwrap();
    assert_eq!(
        home.edit("a.md", ("p", "m", APPEND, "newer")),
        Err(ErrorCode::InternalError)
    );
    // A link that can't be read through can still go.
    symlink("loop.md", home.folder.join("loop.md")).unwrap();
    home.delete("loop.md", None).unwrap();
    assert!(!home.folder.join("loop.md").is_symlink());
    home.delete("a.md", Some(written.as_bytes())).unwrap();
    assert!(!link.is_symlink());
    assert_eq!(fs::read_to_string(&kept).unwrap(), written);
}
