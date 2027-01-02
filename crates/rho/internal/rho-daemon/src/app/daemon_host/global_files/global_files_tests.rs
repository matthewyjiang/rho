use std::fs;

use pretty_assertions::assert_eq;
use rho_protocol::{
    ErrorCode, InstructionsFileSetParams, PromptTemplate, PromptTemplateFile,
    PromptTemplateOverride, PromptTemplateSource, PromptTemplateStatus,
    PromptTemplatesFileDeleteParams, PromptTemplatesFileSetParams,
};
use tempfile::TempDir;

use super::{super::text_file::revision, *};
use rho_atomic_file::meanwhile::before_next;
use rho_sessions::{
    prompt::agents_md::{append_instruction, lock_instructions},
    prompt_templates::{self, PromptTemplates},
};

/// A temporary home, never the process's own.
struct Home {
    dir: TempDir,
    folder: PathBuf,
}

impl Home {
    /// One whose prompts folder holds `files`.
    fn with(files: &[(&str, &str)]) -> Self {
        let dir = TempDir::new().unwrap();
        let folder = dir.path().join(".rho/prompts");
        fs::create_dir_all(&folder).unwrap();
        for (file, text) in files {
            fs::write(folder.join(file), text).unwrap();
        }
        Self { dir, folder }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    /// The files of the prompts folder with their text, in name order.
    fn files(&self) -> Vec<(String, String)> {
        let mut files: Vec<_> = fs::read_dir(&self.folder)
            .unwrap()
            .map(|entry| entry.unwrap())
            .map(|entry| {
                (
                    entry.file_name().into_string().unwrap(),
                    fs::read_to_string(entry.path()).unwrap_or_else(|_| "unreadable".into()),
                )
            })
            .collect();
        files.sort();
        files
    }

    /// Edits `file` as a client that just read it, making it template `name`.
    fn edit(&self, file: &str, name: &str, text: &str) -> Result<String, ErrorCode> {
        let read = fs::read(self.folder.join(file)).unwrap();
        let replaces = PromptTemplateFile::new(file.into(), revision(Some(&read)));
        self.set(Some(replaces), name, text)
    }

    fn set(
        &self,
        replaces: Option<PromptTemplateFile>,
        name: &str,
        text: &str,
    ) -> Result<String, ErrorCode> {
        templates::set(
            self.path(),
            PromptTemplatesFileSetParams::new(replaces, name.into(), text.into()),
        )
        .map(|response| response.file)
        .map_err(code)
    }

    fn set_instructions(&self, read: Option<&str>, text: Option<&str>) -> Result<(), ErrorCode> {
        instructions::set(
            self.path(),
            &self.locks(),
            InstructionsFileSetParams::new(
                revision(read.map(str::as_bytes)),
                text.map(str::to_owned),
            ),
        )
        .map(drop)
        .map_err(code)
    }

    fn locks(&self) -> PathBuf {
        self.path().join("state/locks")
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

// Covers: a rename leaves one file under the new name, with its extension;
// it may change only the case, on any file system, and fix a name rho
// skips; it never replaces or joins another file of the name, and a refused
// one changes nothing.
// Owner: prompt template files.
#[test]
fn a_rename_never_costs_a_file() {
    let taken = Err(ErrorCode::InvalidParams);
    let other = ("other.md", "other");
    let cases: &[(&str, &str, Result<&str, ErrorCode>)] = &[
        ("a.md", "b", Ok("b.md")),
        ("a.txt", "b", Ok("b.txt")),
        ("a.md", "A", Ok("A.md")),
        ("my notes.md", "my-notes", Ok("my-notes.md")),
        ("a.md", "other", taken),
        ("a.txt", "OTHER", taken),
        ("a.md", "compact", taken),
    ];
    for (file, name, expected) in cases {
        for text in ["old", "new"] {
            let home = Home::with(&[(file, "old"), other]);
            let edited = home.edit(file, name, text);
            assert_eq!(edited.as_deref().map_err(|code| *code), *expected);
            let mut after = owned(&match expected {
                Ok(renamed) => [(*renamed, text), other],
                Err(_) => [(*file, "old"), other],
            });
            after.sort();
            assert_eq!(home.files(), after, "{file} as {name}");
        }
    }
}

// Covers: adding a template never writes over an entry of its name, one rho
// skips or that is no file included, whatever its case or extension.
// Owner: prompt template files.
#[test]
fn an_added_template_never_replaces_an_entry() {
    let home = Home::with(&[("Review.txt", " ")]);
    fs::create_dir(home.folder.join("folder.md")).unwrap();
    assert_eq!(
        [
            home.set(None, "review", "new"),
            home.set(None, "folder", "new"),
            home.set(None, "free", "a\r\nb\n\n"),
        ],
        [
            Err(ErrorCode::InvalidParams),
            Err(ErrorCode::InvalidParams),
            Ok("free.md".into()),
        ]
    );
    assert_eq!(
        home.files(),
        owned(&[
            ("Review.txt", " "),
            ("folder.md", "unreadable"),
            ("free.md", "a\r\nb\n\n"),
        ])
    );
}

// Covers: no `file` a client sends reaches outside the prompts folder or a
// file that is no template, whatever its revision.
// Owner: prompt template files.
#[test]
fn a_template_file_cannot_name_anything_outside_the_folder() {
    let home = Home::with(&[("notes.json", "x")]);
    let outside = home.path().join(".rho/outside.md");
    fs::write(&outside, "x").unwrap();
    fs::create_dir(home.folder.join("sub")).unwrap();
    fs::write(home.folder.join("sub/inner.md"), "x").unwrap();
    let absolute = outside.to_str().unwrap();
    for file in [
        "../outside.md",
        "sub/../../outside.md",
        "sub/inner.md",
        "./notes.md",
        "notes.md/",
        absolute,
        "..",
        "",
        ".md",
        "notes.json",
    ] {
        let read = PromptTemplateFile::new(file.into(), revision(Some(b"x")));
        let deleted = templates::delete(
            home.path(),
            PromptTemplatesFileDeleteParams::new(file.into(), read.revision.clone()),
        );
        assert_eq!(
            (
                home.set(Some(read), "taken", "new"),
                deleted.map(drop).map_err(code)
            ),
            (Err(ErrorCode::InvalidParams), Err(ErrorCode::InvalidParams)),
            "{file:?}"
        );
    }
    assert_eq!(fs::read_to_string(&outside).unwrap(), "x");
    assert!(home.folder.join("sub/inner.md").exists());
}

// Covers: a write waits for no other rho: while one holds the instructions'
// lock, as `/remember global` does through its append, or the lock of the
// project's instructions the global ones link to, it is a conflict; and
// `/remember` is refused meanwhile. The templates' lock leaves no file
// among them.
// Owner: global files' locks.
#[test]
fn a_write_conflicts_with_another_rho_holding_the_lock() {
    let home = Home::with(&[("a.md", "old")]);
    let path = rho_sessions::paths::user_agents_md(home.path());
    fs::write(&path, "old").unwrap();

    let held = lock_instructions(&path, &home.locks()).unwrap();
    assert_eq!(
        home.set_instructions(Some("old"), Some("new")),
        Err(ErrorCode::ConfigConflict)
    );
    append_instruction(&path, &home.locks(), "remembered").unwrap_err();
    drop(held);
    append_instruction(&path, &home.locks(), "remembered").unwrap();
    assert_eq!(
        home.set_instructions(Some("old"), Some("new")),
        Err(ErrorCode::ConfigConflict),
        "what /remember added is not lost"
    );

    #[cfg(unix)]
    {
        let project = home.path().join("dotfiles/AGENTS.md");
        fs::create_dir(project.parent().unwrap()).unwrap();
        fs::rename(&path, &project).unwrap();
        std::os::unix::fs::symlink(&project, &path).unwrap();
        let text = fs::read_to_string(&project).unwrap();
        let held = lock_instructions(&project, &home.locks()).unwrap();
        assert_eq!(
            home.set_instructions(Some(&text), Some("new")),
            Err(ErrorCode::ConfigConflict)
        );
        drop(held);
        assert_eq!(home.set_instructions(Some(&text), Some("new")), Ok(()));
        // The same while the project has none yet.
        fs::remove_file(&project).unwrap();
        let held = lock_instructions(&project, &home.locks()).unwrap();
        assert_eq!(
            home.set_instructions(None, Some("new")),
            Err(ErrorCode::ConfigConflict)
        );
        drop(held);
    }

    let held = rho_sessions::edit_lock::acquire_edit_lock(&home.folder).unwrap();
    assert_eq!(
        home.edit("a.md", "a", "new"),
        Err(ErrorCode::ConfigConflict)
    );
    drop(held);
    assert_eq!(home.edit("a.md", "a", "new"), Ok("a.md".into()));
    assert_eq!(home.files(), owned(&[("a.md", "new")]));
}

// Covers: files kept in a dotfiles repository stay there: writing a linked
// file, one in a linked folder, or a link whose target is missing writes the
// target and keeps the link; a rename or delete acts on the link alone.
// Owner: global files on Unix, where people link them.
#[cfg(unix)]
#[test]
fn links_are_written_through_and_deleted_alone() {
    use std::os::unix::fs::symlink;

    let home = Home::with(&[]);
    let dotfiles = home.path().join("dotfiles");
    fs::rename(&home.folder, &dotfiles).unwrap();
    symlink(&dotfiles, &home.folder).unwrap();
    let kept = home.path().join("kept.md");
    fs::write(&kept, "old").unwrap();
    symlink("../kept.md", dotfiles.join("a.md")).unwrap();

    assert_eq!(home.edit("a.md", "a", "edited"), Ok("a.md".into()));
    assert_eq!(home.edit("a.md", "b", "renamed"), Ok("b.md".into()));
    assert_eq!(home.set(None, "added", "added"), Ok("added.md".into()));
    assert_eq!(
        fs::read_link(dotfiles.join("b.md")).unwrap(),
        Path::new("../kept.md")
    );
    assert_eq!(
        home.files(),
        owned(&[("added.md", "added"), ("b.md", "renamed")])
    );
    templates::delete(
        home.path(),
        PromptTemplatesFileDeleteParams::new("b.md".into(), revision(Some(b"renamed"))),
    )
    .unwrap();
    assert_eq!(home.files(), owned(&[("added.md", "added")]));
    assert_eq!(fs::read_to_string(&kept).unwrap(), "renamed");

    // One that leads nowhere is listed, since it holds its name. A write
    // creates its target, and without one it can still go.
    let missing = home.path().join("missing.md");
    symlink("../missing.md", dotfiles.join("gone.md")).unwrap();
    let listed = templates::list(home.path(), None, PromptTemplates::new()).unwrap();
    let gone = listed.templates.last().unwrap();
    assert!(matches!(gone.status, PromptTemplateStatus::Skipped { .. }));
    let PromptTemplateSource::File { file, revision, .. } = gone.source.clone() else {
        panic!("a file: {gone:?}");
    };
    let replaces = PromptTemplateFile::new(file, revision.clone());
    assert_eq!(
        home.set(Some(replaces), "back", "back"),
        Ok("back.md".into())
    );
    assert!(dotfiles.join("back.md").is_symlink());
    assert_eq!(fs::read_to_string(&missing).unwrap(), "back");
    fs::remove_file(&missing).unwrap();
    templates::delete(
        home.path(),
        PromptTemplatesFileDeleteParams::new("back.md".into(), revision),
    )
    .unwrap();
    assert_eq!(home.files(), owned(&[("added.md", "added")]));

    let instructions = rho_sessions::paths::user_agents_md(home.path());
    let target = home.path().join("AGENTS.md");
    symlink(&target, &instructions).unwrap();
    assert_eq!(home.set_instructions(None, Some("created")), Ok(()));
    assert_eq!(
        home.set_instructions(Some("created"), Some("edited")),
        Ok(())
    );
    assert!(instructions.is_symlink());
    assert_eq!(home.set_instructions(Some("edited"), None), Ok(()));
    assert_eq!(
        (
            instructions.is_symlink(),
            fs::read_to_string(&target).unwrap()
        ),
        (false, "edited".into())
    );
}

// Covers: a new file has the umask's mode and an edited one keeps its own;
// a read-only file is neither written, renamed nor deleted, also when a
// rename would first move a link to it.
// Owner: global files' permissions on Unix.
#[cfg(unix)]
#[test]
fn files_keep_their_mode_and_read_only_ones_their_text() {
    use std::os::unix::fs::{symlink, PermissionsExt};

    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let set_mode =
        |path: &Path, mode| fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    let home = Home::with(&[("shared.md", "old"), ("locked.md", "old")]);
    let reference = home.path().join("reference");
    fs::write(&reference, "").unwrap();
    let shared = home.folder.join("shared.md");
    set_mode(&shared, 0o664);
    let locked = home.folder.join("locked.md");
    set_mode(&locked, 0o444);
    symlink("locked.md", home.folder.join("link.md")).unwrap();

    home.set(None, "added", "new").unwrap();
    home.edit("shared.md", "shared", "new").unwrap();
    home.edit("shared.md", "moved", "newer").unwrap();
    home.set_instructions(None, Some("new")).unwrap();
    assert_eq!(
        (
            mode(&home.folder.join("added.md")),
            mode(&rho_sessions::paths::user_agents_md(home.path())),
            mode(&home.folder.join("moved.md")),
        ),
        (mode(&reference), mode(&reference), 0o664)
    );

    // One that can be written and not read, whose text the client can't know.
    let unread = home.path().join("unread");
    fs::write(&unread, "unseen").unwrap();
    symlink(&unread, home.folder.join("unread.md")).unwrap();
    set_mode(&unread, 0o200);
    let replaces = PromptTemplateFile::new("unread.md".into(), revision(None));
    home.set(Some(replaces), "unread", "new").unwrap_err();
    set_mode(&unread, 0o600);
    assert_eq!(fs::read_to_string(&unread).unwrap(), "unseen");
    fs::remove_file(home.folder.join("unread.md")).unwrap();

    let deleted = templates::delete(
        home.path(),
        PromptTemplatesFileDeleteParams::new("locked.md".into(), revision(Some(b"old"))),
    );
    let refused = Err(ErrorCode::InternalError);
    assert_eq!(
        [
            home.edit("locked.md", "locked", "new"),
            home.edit("locked.md", "other", "old"),
            home.edit("link.md", "other", "new"),
            deleted.map(|_| String::new()).map_err(code),
        ],
        [refused.clone(), refused.clone(), refused.clone(), refused]
    );
    assert_eq!(
        home.files(),
        owned(&[
            ("added.md", "new"),
            ("link.md", "old"),
            ("locked.md", "old"),
            ("moved.md", "newer"),
        ])
    );
}

// Covers: a project folder that links to the global one, below a home that
// is a repository, lists each file once, as the global one.
// Owner: prompt template discovery.
#[cfg(unix)]
#[test]
fn a_global_file_found_twice_is_listed_once() {
    let home = Home::with(&[("a.md", "text")]);
    fs::create_dir(home.path().join(".git")).unwrap();
    let project = home.path().join("project");
    fs::create_dir_all(project.join(".rho")).unwrap();
    std::os::unix::fs::symlink(&home.folder, project.join(".rho/prompts")).unwrap();
    let list = |workspace| templates::list(home.path(), workspace, PromptTemplates::new()).unwrap();
    assert_eq!(list(Some(&project)), list(None));
}

// Covers: the list says of each global file and config template whether a
// session in the workspace uses it, and which one wins otherwise, and its
// `used` ones are what such a session expands, also where the home itself
// is the workspace, whose project folder is the global one.
// Owner: prompt template discovery.
#[test]
fn the_list_shows_what_a_session_in_the_workspace_uses() {
    let home = Home::with(&[
        ("both.md", "md"),
        ("both.txt", "txt"),
        ("compact.md", "built in"),
        ("configured.md", "global"),
        ("empty.md", " \n"),
        ("free.md", " kept whole\n"),
        ("my notes.md", "bad name"),
        ("other.json", "not listed"),
        ("Project.md", "global"),
    ]);
    fs::write(home.folder.join("latin1.md"), b"caf\xe9").unwrap();
    let project = TempDir::new().unwrap();
    let project_file = project.path().join(".rho/prompts/project.md");
    fs::create_dir_all(project_file.parent().unwrap()).unwrap();
    fs::write(&project_file, "project").unwrap();
    let configured = PromptTemplates::from([("configured".to_owned(), "config".to_owned())]);

    let config = || PromptTemplateOverride::Config;
    let text = || PromptTemplateOverride::File {
        file: "both.txt".into(),
    };
    for (workspace, by_project) in [
        (None, None),
        (Some(home.path()), None),
        (
            Some(project.path()),
            Some(PromptTemplateOverride::Project { path: project_file }),
        ),
    ] {
        let used = |by: Option<PromptTemplateOverride>| {
            Some(by.map_or(PromptTemplateStatus::Used, |by| {
                PromptTemplateStatus::Overridden { by }
            }))
        };
        // The name, text and status of each; no status where rho skips it.
        let expected = [
            ("Project", Some("global"), used(by_project)),
            ("both", Some("md"), used(Some(text()))),
            ("both", Some("txt"), used(None)),
            ("compact", Some("built in"), None),
            ("configured", Some("global"), used(Some(config()))),
            ("empty", Some(" \n"), None),
            ("free", Some(" kept whole\n"), used(None)),
            ("latin1", None, None),
            ("my notes", Some("bad name"), None),
            ("configured", Some("config"), used(None)),
        ];
        let listed = templates::list(home.path(), workspace, configured.clone())
            .unwrap()
            .templates;
        let shown: Vec<_> = listed
            .iter()
            .map(
                |PromptTemplate {
                     name, text, status, ..
                 }| {
                    let status = match status {
                        PromptTemplateStatus::Skipped { .. } => None,
                        status => Some(status.clone()),
                    };
                    (name.as_str(), text.as_deref(), status)
                },
            )
            .collect();
        assert_eq!(shown, expected, "{workspace:?}");

        if let Some(workspace) = workspace {
            let mut session =
                prompt_templates::load(workspace, Some(home.path()), configured.clone());
            session.remove("project");
            let used: PromptTemplates = listed
                .into_iter()
                .filter(|template| template.status == PromptTemplateStatus::Used)
                .map(|template| {
                    let text = template.text.unwrap();
                    match template.source {
                        PromptTemplateSource::Config => (template.name, text),
                        _ => (template.name, text.trim().to_owned()),
                    }
                })
                .collect();
            assert_eq!(session, used, "{workspace:?}");
        }
    }
}

// Covers: what an editor, which takes no lock, saves between rho's read of the
// instructions and its write stays, and the client is told of a conflict.
// Owner: text files of the daemon.
#[test]
fn an_edit_saved_meanwhile_is_a_conflict_and_stays() {
    for text in [Some("new"), None] {
        let home = Home::with(&[]);
        let path = rho_sessions::paths::user_agents_md(home.path());
        fs::write(&path, "old").unwrap();
        let theirs = path.clone();
        before_next(move || fs::write(theirs, "theirs").unwrap());
        assert_eq!(
            home.set_instructions(Some("old"), text),
            Err(ErrorCode::ConfigConflict)
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "theirs");
    }
}

// Covers: a template edited, or whose new name was taken, while rho renames it
// keeps its old name, and both files their text.
// Owner: prompt template files.
#[test]
fn an_edit_saved_during_a_rename_stays() {
    for (saved_to, error, after) in [
        ("a.md", ErrorCode::ConfigConflict, vec![("a.md", "theirs")]),
        (
            "b.md",
            ErrorCode::InvalidParams,
            vec![("a.md", "old"), ("b.md", "theirs")],
        ),
    ] {
        let home = Home::with(&[("a.md", "old")]);
        let theirs = home.folder.join(saved_to);
        before_next(move || fs::write(theirs, "theirs").unwrap());
        assert_eq!(home.edit("a.md", "b", "new"), Err(error));
        assert_eq!(home.files(), owned(&after), "{saved_to}");
    }
}
