use std::{collections::BTreeMap, fs};

use pretty_assertions::assert_eq;
use rho_protocol::{ConfigRevision, ErrorCode, SkillAccess, SkillFolder, SkillSource, SkillStatus};
use tempfile::TempDir;

use super::*;
use crate::workspace::{ProjectTrust, ProjectTrusts};

const AGENTS: SkillFolder = SkillFolder::Agents;

/// A temporary home, never the process's own, with a folder beside it for
/// what must outlive every delete.
struct Home {
    dir: TempDir,
    outside: TempDir,
}

fn text(name: &str) -> String {
    format!("---\nname: {name}\ndescription: about {name}\n---\nDo it.\n")
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

impl Home {
    fn new() -> Self {
        let home = Self {
            dir: TempDir::new().unwrap(),
            outside: TempDir::new().unwrap(),
        };
        fs::create_dir_all(home.skills()).unwrap();
        write(&home.outside.path().join("kept/SKILL.md"), &text("kept"));
        write(&home.outside.path().join("kept/run.sh"), "echo kept\n");
        home
    }

    /// One whose `~/.agents/skills` has skill `mine`, a script and a folder
    /// with a file.
    fn with_skill() -> Self {
        let home = Self::new();
        write(&home.mine().join("SKILL.md"), &text("mine"));
        write(&home.mine().join("run.sh"), "echo mine\n");
        write(&home.mine().join("docs/more.md"), "more\n");
        home
    }

    fn skills(&self) -> PathBuf {
        self.dir.path().join(".agents").join("skills")
    }

    fn mine(&self) -> PathBuf {
        self.skills().join("mine")
    }

    fn place(&self, workspace: Option<&Path>, trust: ProjectTrust) -> Place {
        let mut trusts = ProjectTrusts::UNTRUSTED;
        trusts.plugins = trust;
        Place {
            cwd: workspace.unwrap_or(self.dir.path()).to_path_buf(),
            workspace: workspace.is_some(),
            home: Some(self.dir.path().to_path_buf()),
            trusts,
        }
    }

    /// The skills listed but for the built-in ones.
    fn list(&self) -> Vec<SkillInfo> {
        list(&find(&self.place(None, ProjectTrust::Untrusted)).unwrap())
            .into_iter()
            .filter(|skill| skill.source != SkillSource::BuiltIn)
            .collect()
    }

    fn read(&self, name: &str) -> SkillsFileGetResponse {
        let found = find(&self.place(None, ProjectTrust::Untrusted)).unwrap();
        get(&found, &SkillSource::User { folder: AGENTS }, name).unwrap()
    }

    fn set(
        &self,
        name: &str,
        revision: Option<ConfigRevision>,
        text: &str,
    ) -> Result<ConfigRevision, ErrorCode> {
        store::set(
            self.dir.path(),
            SkillsFileSetParams::new(AGENTS, name.into(), revision, text.into()),
        )
        .map(|response| response.revision)
        .map_err(code)
    }

    fn delete(&self, name: &str, revision: ConfigRevision) -> Result<(), ErrorCode> {
        store::delete(
            self.dir.path(),
            SkillsDeleteParams::new(AGENTS, name.into(), revision),
        )
        .map(drop)
        .map_err(code)
    }
}

fn code(error: RpcError) -> ErrorCode {
    error.error_code().unwrap()
}

/// Everything below `root` by its path: a file's bytes, a link's target.
fn tree(root: &Path) -> BTreeMap<PathBuf, String> {
    let mut found = BTreeMap::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            let holds = if path.is_symlink() {
                format!("-> {}", fs::read_link(&path).unwrap().display())
            } else if path.is_dir() {
                folders.push(path.clone());
                "folder".to_owned()
            } else {
                String::from_utf8_lossy(&fs::read(&path).unwrap()).into_owned()
            };
            found.insert(path.strip_prefix(root).unwrap().to_path_buf(), holds);
        }
    }
    found
}

// Covers: a listed skill says whether a session uses it, whether it may be
// changed, and how many files a delete takes, and get gives its text and
// its other files.
// Owner: skill files.
#[test]
fn a_skill_is_listed_with_what_a_client_may_do() {
    let home = Home::with_skill();
    write(&home.skills().join("broken/SKILL.md"), "no frontmatter");
    let info = |name: &str, description: Option<&str>, files, status| {
        SkillInfo::new(
            name.to_owned(),
            description.map(str::to_owned),
            SkillSource::User { folder: AGENTS },
            Some(home.skills().join(name).join("SKILL.md")),
            /*link*/ None,
            Some(files),
            SkillAccess::Editable,
            description.map(|_| true),
            status,
        )
    };
    let message = "SKILL.md must start with YAML frontmatter".to_owned();
    assert_eq!(
        home.list(),
        [
            info("broken", None, 1, SkillStatus::Skipped { message }),
            info("mine", Some("about mine"), 3, SkillStatus::Used),
        ]
    );
    let read = home.read("mine");
    assert_eq!(
        (read.text, read.files),
        (
            Some(text("mine")),
            vec![
                wire::SkillFile::new("docs/more.md".into(), 5),
                wire::SkillFile::new("run.sh".into(), 10),
            ]
        )
    );
}

// Covers: a delete at the revision read takes the whole folder and nothing
// else, and any change to the folder since the read refuses it and deletes
// nothing.
// Owner: skill files.
#[test]
fn a_delete_takes_exactly_what_was_read() {
    type Change = fn(&Path);
    let changes: &[(&str, Change)] = &[
        ("a file added", |dir| write(&dir.join("new.txt"), "")),
        ("a folder added", |dir| {
            fs::create_dir(dir.join("new")).unwrap();
        }),
        ("a file grown", |dir| write(&dir.join("docs/more.md"), "m")),
        ("a file of the same size saved", |dir| {
            let file = fs::File::options()
                .write(true)
                .open(dir.join("run.sh"))
                .unwrap();
            file.set_modified(std::time::SystemTime::UNIX_EPOCH)
                .unwrap();
        }),
        ("a file removed", |dir| {
            fs::remove_file(dir.join("run.sh")).unwrap();
        }),
        ("SKILL.md edited", |dir| {
            write(&dir.join("SKILL.md"), &text("mine").replace("Do", "Be"));
        }),
    ];
    for (change, make) in changes {
        let home = Home::with_skill();
        let read = home.read("mine").revision;
        make(&home.mine());
        let before = tree(home.dir.path());
        assert_eq!(
            home.delete("mine", read),
            Err(ErrorCode::ConfigConflict),
            "{change}"
        );
        // The lock's file is new.
        let mut after = tree(home.dir.path());
        after.retain(|path, _| !path.starts_with(".rho"));
        assert_eq!(after, before, "{change}");
    }

    let home = Home::with_skill();
    write(&home.skills().join("other/SKILL.md"), &text("other"));
    let read = home.read("mine").revision;
    assert_eq!(home.delete("mine", read.clone()), Ok(()));
    assert_eq!(
        tree(&home.skills()).into_keys().collect::<Vec<_>>(),
        [PathBuf::from("other"), PathBuf::from("other/SKILL.md")]
    );
    assert_eq!(home.delete("mine", read), Err(ErrorCode::ConfigConflict));
}

// Covers: an edit compares only SKILL.md, and the revision it answers does
// not vouch for a file the client never saw.
// Owner: skill files.
#[test]
fn an_edit_leaves_the_other_files_unseen() {
    let home = Home::with_skill();
    let read = home.read("mine").revision;
    write(&home.mine().join("new.txt"), "unseen");
    let edited = text("mine").replace("Do", "Redo");
    let saved = home.set("mine", Some(read.clone()), &edited).unwrap();
    assert_eq!(home.read("mine").text, Some(edited.clone()));
    assert_eq!(home.delete("mine", saved), Err(ErrorCode::ConfigConflict));
    assert_eq!(
        home.set("mine", Some(read), &edited),
        Err(ErrorCode::ConfigConflict)
    );

    let read = home.read("mine").revision;
    let saved = home.set("mine", Some(read), &text("mine")).unwrap();
    assert_eq!(home.delete("mine", saved), Ok(()));
}

// Covers: a skill is added only under a name free in both user folders, with
// text a session would use, and at once at the revision answered.
// Owner: skill files.
#[test]
fn an_added_skill_is_one_a_session_uses() {
    let home = Home::with_skill();
    write(&home.dir.path().join(".rho/skills/taken/notes"), "");
    write(&home.skills().join("Upper/SKILL.md"), "");
    let before = tree(&home.skills());
    for (name, given) in [
        ("mine", text("mine")),
        ("taken", text("taken")),
        ("upper", text("upper")),
        ("new", text("other")),
        ("new", "no frontmatter".to_owned()),
        ("New", text("New")),
        ("..", text("..")),
        ("a/b", text("a/b")),
    ] {
        assert_eq!(
            home.set(name, None, &given),
            Err(ErrorCode::InvalidParams),
            "{name}"
        );
    }
    assert_eq!(tree(&home.skills()), before);

    let added = home.set("new", None, &text("new")).unwrap();
    assert_eq!(home.read("new").revision, added);
    assert!(home
        .list()
        .iter()
        .any(|skill| skill.name == "new" && skill.status == SkillStatus::Used));
}

// Covers: a name that is no single path component never reaches a path, so
// no delete leaves the user folder.
// Owner: skill files.
#[test]
fn a_name_cannot_leave_its_folder() {
    let home = Home::with_skill();
    let read = home.read("mine").revision;
    let before = tree(home.dir.path());
    let absolute = home.mine().display().to_string();
    for name in [
        "",
        ".",
        "..",
        "../skills/mine",
        "mine/",
        "mine/docs",
        "./mine",
        &absolute,
    ] {
        assert_eq!(
            home.delete(name, read.clone()),
            Err(ErrorCode::InvalidParams),
            "{name}"
        );
    }
    assert_eq!(tree(home.dir.path()), before);
}

// Covers: a SKILL.md its user made read-only is neither edited nor deleted,
// while a read-only file beside it, as a git clone has, goes with the skill.
// Owner: skill files.
#[test]
fn a_read_only_skill_file_is_kept() {
    let home = Home::with_skill();
    let lock = |path: &Path, read_only: bool| {
        let mut permissions = fs::metadata(path).unwrap().permissions();
        permissions.set_readonly(read_only);
        fs::set_permissions(path, permissions).unwrap();
    };
    let skill_file = home.mine().join("SKILL.md");
    lock(&home.mine().join("run.sh"), true);
    lock(&skill_file, true);
    let before = tree(&home.skills());
    let read = home.read("mine").revision;
    assert_eq!(
        (
            home.set(
                "mine",
                Some(read.clone()),
                &text("mine").replace("Do", "Be")
            ),
            home.delete("mine", read.clone()),
        ),
        (Err(ErrorCode::InternalError), Err(ErrorCode::InternalError))
    );
    assert_eq!(tree(&home.skills()), before);
    lock(&skill_file, false);
    assert_eq!(home.delete("mine", read), Ok(()));
    assert_eq!(tree(&home.skills()), BTreeMap::new());
}

// Covers: a skill whose text a client cannot be shown is read-only, so an
// edit never replaces it unseen, and can still be deleted.
// Owner: skill files.
#[test]
fn a_skill_without_readable_text_is_only_deleted() {
    let cases: &[(Option<&[u8]>, ErrorCode)] = &[
        (None, ErrorCode::InvalidParams),
        (
            Some(b"---\nname: mine\n---\ncaf\xe9"),
            ErrorCode::ConfigInvalid,
        ),
    ];
    for (bytes, refused) in cases {
        let home = Home::with_skill();
        let skill_file = home.mine().join("SKILL.md");
        match bytes {
            Some(bytes) => fs::write(&skill_file, bytes).unwrap(),
            None => fs::remove_file(&skill_file).unwrap(),
        }
        let before = tree(&home.skills());
        let read = home.read("mine");
        assert_eq!(read.text, None);
        assert_eq!(home.list()[0].access, SkillAccess::ReadOnly);
        assert_eq!(
            home.set("mine", Some(read.revision.clone()), &text("mine")),
            Err(*refused)
        );
        assert_eq!(tree(&home.skills()), before);
        assert_eq!(home.delete("mine", read.revision), Ok(()));
        assert_eq!(tree(&home.skills()), BTreeMap::new());
    }
}

// Covers: an untrusted project's plugin's skill is neither listed nor read,
// and a trusted one's is read by the source and name listed.
// Owner: skill files.
#[test]
fn a_skill_of_an_untrusted_plugin_is_not_read() {
    let home = Home::new();
    let project = TempDir::new().unwrap();
    let plugin = project.path().join(".agents/plugins/tools");
    write(
        &plugin.join("plugin.json"),
        r#"{"$schema": "https://agent-plugins.org/schemas/1.0.0/plugin.schema.json", "name": "tools"}"#,
    );
    write(&plugin.join("skills/theirs/SKILL.md"), &text("theirs"));
    let source = SkillSource::Plugin {
        plugin: "tools".to_owned(),
        scope: wire::PluginScope::Project,
        directory: "theirs".to_owned(),
    };
    let read = |trust| {
        let found = find(&home.place(Some(project.path()), trust)).unwrap();
        let listed = list(&found).iter().any(|skill| skill.source == source);
        let text = get(&found, &source, "theirs").map(|read| read.text);
        (listed, text.map_err(code))
    };
    assert_eq!(
        read(ProjectTrust::Untrusted),
        (false, Err(ErrorCode::InvalidParams))
    );
    assert_eq!(
        read(ProjectTrust::Trusted),
        (true, Ok(Some(text("theirs"))))
    );
}

#[cfg(unix)]
mod links {
    use std::os::unix::fs::{symlink, PermissionsExt};

    use pretty_assertions::assert_eq;

    use super::*;

    // Covers: a skill that is a link, whose SKILL.md is one, whose folder
    // holds links out, or whose link leads nowhere, is deleted without
    // touching what any link leads to; the first two are read-only and an
    // edit never makes them real.
    // Owner: skill files.
    #[test]
    fn nothing_a_link_leads_to_is_changed() {
        type Make = fn(&Home, &Path);
        let cases: &[(&str, Make, SkillAccess, Option<u64>)] = &[
            (
                "a linked folder",
                |home, dir| symlink(home.outside.path().join("mine"), dir).unwrap(),
                SkillAccess::ReadOnly,
                None,
            ),
            (
                "a linked SKILL.md",
                |home, dir| {
                    fs::create_dir(dir).unwrap();
                    symlink(
                        home.outside.path().join("mine/SKILL.md"),
                        dir.join("SKILL.md"),
                    )
                    .unwrap();
                },
                SkillAccess::ReadOnly,
                Some(1),
            ),
            (
                "links inside",
                |home, dir| {
                    write(&dir.join("SKILL.md"), &text("mine"));
                    let kept = home.outside.path().join("kept");
                    symlink(kept.join("run.sh"), dir.join("file")).unwrap();
                    fs::create_dir(dir.join("below")).unwrap();
                    symlink(&kept, dir.join("below/folder")).unwrap();
                },
                SkillAccess::Editable,
                Some(3),
            ),
        ];
        for (case, make, access, files) in cases {
            let home = Home::new();
            write(&home.outside.path().join("mine/SKILL.md"), &text("mine"));
            write(&home.outside.path().join("mine/run.sh"), "echo\n");
            make(&home, &home.mine());
            let (outside, inside) = (tree(home.outside.path()), tree(&home.skills()));
            let listed = home.list();
            assert_eq!(
                listed
                    .iter()
                    .map(|skill| {
                        let link = skill.link.is_some();
                        (skill.name.as_str(), skill.access, link, skill.files)
                    })
                    .collect::<Vec<_>>(),
                [("mine", *access, *access == SkillAccess::ReadOnly, *files)],
                "{case}"
            );
            let read = home.read("mine").revision;
            if *access == SkillAccess::ReadOnly {
                assert_eq!(
                    home.set(
                        "mine",
                        Some(read.clone()),
                        &text("mine").replace("Do", "Be")
                    ),
                    Err(ErrorCode::InvalidParams),
                    "{case}"
                );
                assert_eq!(tree(&home.skills()), inside, "{case}");
            }
            assert_eq!(home.delete("mine", read), Ok(()), "{case}");
            assert_eq!(tree(&home.skills()), BTreeMap::new(), "{case}");
            assert_eq!(tree(home.outside.path()), outside, "{case}");
        }
    }

    // Covers: a folder another skill of the user's links to, or into, is kept
    // until that link is gone, since it may be the only copy.
    // Owner: skill files.
    #[test]
    fn a_folder_a_skill_links_to_is_kept() {
        type Make = fn(&Home, &Path);
        let cases: &[(&str, Make)] = &[
            ("the other user folder's", |home, rho| {
                symlink(home.mine(), rho.join("mine")).unwrap();
            }),
            ("a relative one", |_, rho| {
                symlink("../../.agents/skills/mine", rho.join("mine")).unwrap();
            }),
            ("a chain", |home, rho| {
                let between = home.outside.path().join("between");
                symlink(home.mine(), &between).unwrap();
                symlink(&between, rho.join("mine")).unwrap();
            }),
            ("into the folder", |home, rho| {
                symlink(home.mine().join("docs"), rho.join("docs")).unwrap();
            }),
            ("a SKILL.md", |home, rho| {
                fs::create_dir(rho.join("mine")).unwrap();
                symlink(home.mine().join("SKILL.md"), rho.join("mine/SKILL.md")).unwrap();
            }),
            ("a user folder inside it", |home, rho| {
                write(&home.mine().join("pack/other/SKILL.md"), &text("other"));
                fs::remove_dir(rho).unwrap();
                symlink(home.mine().join("pack"), rho).unwrap();
            }),
            ("one beside it", |home, _| {
                symlink("mine", home.skills().join("other")).unwrap();
            }),
        ];
        for (case, make) in cases {
            let home = Home::with_skill();
            let rho = home.dir.path().join(".rho/skills");
            fs::create_dir_all(&rho).unwrap();
            make(&home, &rho);
            let before = tree(&home.mine());
            let read = home.read("mine").revision;
            assert_eq!(
                home.delete("mine", read.clone()),
                Err(ErrorCode::InvalidParams),
                "{case}"
            );
            assert_eq!(tree(&home.mine()), before, "{case}");

            if rho.is_symlink() {
                fs::remove_file(&rho).unwrap();
            } else {
                fs::remove_dir_all(&rho).unwrap();
            }
            let _ = fs::remove_file(home.skills().join("other"));
            assert_eq!(home.delete("mine", read), Ok(()), "{case}");
        }
    }

    // Covers: links that are no other skill's way to the folder do not keep
    // it: those inside it, those that lead nowhere, and a whole user folder's.
    // Owner: skill files.
    #[test]
    fn other_links_do_not_keep_a_folder() {
        type Make = fn(&Home, &Path);
        let cases: &[(&str, Make)] = &[
            ("inside it", |home, _| {
                symlink(home.mine(), home.mine().join("self")).unwrap();
                fs::rename(home.mine().join("SKILL.md"), home.mine().join("real.md")).unwrap();
                symlink("real.md", home.mine().join("SKILL.md")).unwrap();
            }),
            ("leads nowhere", |home, rho| {
                fs::create_dir(rho).unwrap();
                symlink(home.mine().join("gone"), rho.join("mine")).unwrap();
            }),
            ("the whole user folder", |home, rho| {
                symlink(home.skills(), rho).unwrap();
            }),
        ];
        for (case, make) in cases {
            let home = Home::with_skill();
            let rho = home.dir.path().join(".rho/skills");
            fs::create_dir_all(rho.parent().unwrap()).unwrap();
            make(&home, &rho);
            // By its own path, whichever user folder lists it.
            let read = folder::Snapshot::of_own(&home.mine()).unwrap().revision();
            assert_eq!(home.delete("mine", read), Ok(()), "{case}");
            assert!(!home.mine().exists(), "{case}");
        }
    }

    // Covers: a linked skill is deleted by its link: a change to its target
    // is no conflict, and a link that leads elsewhere now, or a real folder
    // in its place, is.
    // Owner: skill files.
    #[test]
    fn a_linked_skill_is_compared_by_its_link() {
        let home = Home::new();
        let kept = home.outside.path().join("kept");
        symlink(&kept, home.skills().join("kept")).unwrap();
        let read = home.read("kept").revision;
        let link = home.skills().join("kept");

        fs::remove_file(&link).unwrap();
        symlink(home.outside.path(), &link).unwrap();
        assert_eq!(
            home.delete("kept", read.clone()),
            Err(ErrorCode::ConfigConflict)
        );
        fs::remove_file(&link).unwrap();
        write(&link.join("SKILL.md"), &text("kept"));
        assert_eq!(
            home.delete("kept", read.clone()),
            Err(ErrorCode::ConfigConflict)
        );
        fs::remove_dir_all(&link).unwrap();
        symlink(&kept, &link).unwrap();
        write(&kept.join("new.txt"), "");
        assert_eq!(home.delete("kept", read), Ok(()));
        assert!(kept.join("new.txt").exists() && !link.is_symlink());
    }

    // Covers: a user folder that is itself a link, as into a dotfiles
    // repository, holds real skills: they are edited and deleted there, and
    // the link and the repository stay.
    // Owner: skill files.
    #[test]
    fn a_linked_user_folder_holds_real_skills() {
        let home = Home::new();
        let dotfiles = home.outside.path().join("dotfiles");
        write(&dotfiles.join("mine/SKILL.md"), &text("mine"));
        write(&dotfiles.join(".git/HEAD"), "ref\n");
        fs::remove_dir(home.skills()).unwrap();
        symlink(&dotfiles, home.skills()).unwrap();

        let listed = home.list();
        assert_eq!(
            listed
                .iter()
                .map(|skill| (skill.name.as_str(), skill.access, skill.link.clone()))
                .collect::<Vec<_>>(),
            [("mine", SkillAccess::Editable, None)]
        );
        let edited = text("mine").replace("Do", "Redo");
        let read = home.read("mine").revision;
        let saved = home.set("mine", Some(read), &edited).unwrap();
        assert_eq!(
            fs::read_to_string(dotfiles.join("mine/SKILL.md")).unwrap(),
            edited
        );
        assert_eq!(home.delete("mine", saved), Ok(()));
        assert_eq!(
            tree(&dotfiles).into_keys().collect::<Vec<_>>(),
            [PathBuf::from(".git"), PathBuf::from(".git/HEAD")]
        );
        assert!(home.skills().is_symlink());
    }

    // Covers: a delete that could remove nothing leaves the skill as it was.
    // Owner: skill files.
    #[test]
    fn a_delete_that_removes_nothing_keeps_the_skill() {
        let home = Home::with_skill();
        let mode =
            |mode| fs::set_permissions(home.mine(), fs::Permissions::from_mode(mode)).unwrap();
        mode(0o555);
        // Root may delete from a read-only folder.
        if fs::File::create(home.mine().join("probe")).is_ok() {
            return;
        }
        let read = home.read("mine").revision;
        assert_eq!(home.delete("mine", read), Err(ErrorCode::InternalError));
        assert_eq!(home.list()[0].status, SkillStatus::Used);
        assert!(home.mine().join("docs/more.md").exists());
        mode(0o755);
    }

    // Covers: a SKILL.md that appeared since the read is a conflict, though
    // its bytes cannot be compared.
    // Owner: skill files.
    #[test]
    fn a_skill_file_that_cannot_be_read_is_seen() {
        let home = Home::with_skill();
        let skill_file = home.mine().join("SKILL.md");
        fs::remove_file(&skill_file).unwrap();
        let read = home.read("mine").revision;
        write(&skill_file, "new");
        fs::set_permissions(&skill_file, fs::Permissions::from_mode(0o200)).unwrap();
        assert_eq!(home.delete("mine", read), Err(ErrorCode::ConfigConflict));
        assert!(skill_file.exists());
    }

    // Covers: a folder rho cannot look into keeps no skill from being read
    // and edited, and is not half deleted.
    // Owner: skill files.
    #[test]
    fn a_folder_that_cannot_be_listed_keeps_the_skill() {
        let home = Home::with_skill();
        let docs = home.mine().join("docs");
        let mode = |mode| fs::set_permissions(&docs, fs::Permissions::from_mode(mode)).unwrap();
        mode(0o000);
        // Root may look into any folder.
        if fs::read_dir(&docs).is_ok() {
            return;
        }
        let listed = home.list().pop().unwrap();
        assert_eq!((listed.access, listed.files), (SkillAccess::Editable, None));
        let read = home.read("mine").revision;
        let saved = home.set("mine", Some(read), &text("mine")).unwrap();
        assert_eq!(home.delete("mine", saved), Err(ErrorCode::InternalError));
        mode(0o755);
        assert_eq!(home.read("mine").files.len(), 2);
    }

    // Covers: a real folder rho cannot list whole is refused though its
    // SKILL.md is a link, which a client can take for a linked folder.
    // Owner: skill files.
    #[test]
    fn a_folder_that_cannot_be_listed_is_kept_when_its_skill_file_is_a_link() {
        let home = Home::with_skill();
        let skill_file = home.mine().join("SKILL.md");
        fs::remove_file(&skill_file).unwrap();
        let notes = home.outside.path().join("notes.md");
        write(&notes, &text("mine"));
        symlink(&notes, &skill_file).unwrap();
        let docs = home.mine().join("docs");
        let mode = |mode| fs::set_permissions(&docs, fs::Permissions::from_mode(mode)).unwrap();
        mode(0o000);
        // Root may look into any folder.
        if fs::read_dir(&docs).is_ok() {
            return;
        }
        let listed = home.list().pop().unwrap();
        assert_eq!((listed.link.is_some(), listed.files), (true, None));
        let read = home.read("mine").revision;
        assert_eq!(home.delete("mine", read), Err(ErrorCode::InternalError));
        mode(0o755);
        assert!(skill_file.is_symlink() && docs.join("more.md").exists());
    }

    // Covers: a SKILL.md that links to a file beside it is deleted with its
    // folder, though the link dangles once the folder is renamed.
    // Owner: skill files.
    #[test]
    fn a_skill_file_linked_within_its_folder_is_deleted() {
        let home = Home::with_skill();
        let skill_file = home.mine().join("SKILL.md");
        fs::rename(&skill_file, home.mine().join("README.md")).unwrap();
        symlink(home.mine().join("README.md"), &skill_file).unwrap();
        let read = home.read("mine").revision;
        assert_eq!(home.delete("mine", read), Ok(()));
        assert_eq!(tree(&home.skills()), BTreeMap::new());
    }

    // Covers: a link to a path JSON cannot hold is still listed as one.
    // Owner: skill files.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_link_to_a_name_that_is_not_unicode_is_listed() {
        use std::os::unix::ffi::OsStrExt;
        let home = Home::new();
        let target = std::ffi::OsStr::from_bytes(b"/nowhere/caf\xe9");
        symlink(target, home.mine()).unwrap();
        let listed = home.list();
        assert_eq!(listed[0].link, Some(PathBuf::from("/nowhere/caf\u{fffd}")));
        serde_json::to_vec(&listed).unwrap();
    }

    // Covers: a delete never opens what is no file: a pipe named SKILL.md
    // would hold it, and every later write, for good.
    // Owner: skill files.
    #[test]
    fn a_skill_file_that_is_no_file_is_deleted() {
        type Make = fn(&Path);
        let makes: [Make; 2] = [
            |path| fs::create_dir(path).unwrap(),
            |path| {
                let made = std::process::Command::new("mkfifo").arg(path).status();
                assert!(made.unwrap().success());
            },
        ];
        for make in makes {
            let home = Home::with_skill();
            let skill_file = home.mine().join("SKILL.md");
            fs::remove_file(&skill_file).unwrap();
            make(&skill_file);
            let read = home.read("mine").revision;
            assert_eq!(home.delete("mine", read), Ok(()));
            assert_eq!(tree(&home.skills()), BTreeMap::new());
        }
    }

    // Covers: a delete that fails halfway leaves no skill a session loads,
    // and what is left is listed, for another delete to finish.
    // Owner: skill files.
    #[test]
    fn a_delete_that_fails_halfway_leaves_no_skill() {
        let home = Home::with_skill();
        let docs = home.mine().join("docs");
        let read = home.read("mine").revision;
        let mode = |mode| fs::set_permissions(&docs, fs::Permissions::from_mode(mode)).unwrap();
        mode(0o555);
        // Root may delete from a read-only folder.
        if fs::File::create(docs.join("probe")).is_ok() {
            return;
        }
        assert_eq!(home.delete("mine", read), Err(ErrorCode::InternalError));
        let left = home.list().pop().unwrap();
        assert!(matches!(left.status, SkillStatus::Skipped { .. }));
        let docs = home.skills().join(&left.name).join("docs");
        fs::set_permissions(&docs, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            home.delete(&left.name, home.read(&left.name).revision),
            Ok(())
        );
        assert_eq!(tree(&home.skills()), BTreeMap::new());
    }
}

// Covers: a file whose name Windows reads as another's is not deleted unseen.
// Owner: skill files.
#[cfg(windows)]
#[test]
fn a_file_windows_cannot_name_keeps_the_skill() {
    let home = Home::with_skill();
    // Only a verbatim path keeps the dot.
    let file = home.mine().canonicalize().unwrap().join("notes.");
    fs::write(&file, "kept").unwrap();
    let read = home.read("mine").revision;
    assert_eq!(home.delete("mine", read), Err(ErrorCode::InternalError));
    assert_eq!(fs::read_to_string(&file).unwrap(), "kept");
}
