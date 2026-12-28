use pretty_assertions::assert_eq;

use super::*;

fn contents(settings: &[&str], textconv: bool) -> Result<Contents, String> {
    Ok(Contents {
        settings: settings.iter().map(OsString::from).collect(),
        textconv,
    })
}

// Covers: a filter the folder sets goes back to the person's own, or off when
// they have none, and is required only if it then runs; one only the person
// sets, and their text converters, are left alone. A hook is off, whoever set
// it.
// Owner: git reads.
#[test]
fn a_folders_filters_go_back_to_the_persons_own() {
    let off = ["filter.x.clean=", "filter.x.required=false"];
    let cases: [(&str, &[&str], Result<Contents, String>); 10] = [
        (
            "only the person's",
            &[
                "global",
                "filter.x.clean\nmine",
                "system",
                "diff.x.textconv\nmine",
            ],
            contents(&[], true),
        ),
        (
            "only the folder's",
            &[
                "local",
                "filter.x.clean\ntheirs",
                "local",
                "filter.x.required",
            ],
            contents(&off, true),
        ),
        (
            "of the worktree alone",
            &["worktree", "filter.x.clean\ntheirs"],
            contents(&off, true),
        ),
        (
            "both, the person's last value",
            &[
                "system",
                "filter.x.clean\nold",
                "global",
                "filter.x.clean\nmine",
                "global",
                "filter.x.required",
                "local",
                "filter.x.clean\ntheirs",
            ],
            contents(&["filter.x.clean=mine", "filter.x.required=true"], true),
        ),
        (
            "a process beside the person's clean, which git then ignores",
            &[
                "global",
                "filter.x.clean\nmine",
                "global",
                "filter.x.required\ntrue",
                "local",
                "filter.x.process\ntheirs",
            ],
            contents(&["filter.x.process=", "filter.x.required=false"], true),
        ),
        (
            "an LFS extension",
            &[
                "global",
                "filter.lfs.process\nmine",
                "local",
                "lfs.extension.x.clean\ntheirs",
            ],
            contents(
                &[
                    "filter.lfs.clean=",
                    "filter.lfs.smudge=",
                    "filter.lfs.process=",
                    "filter.lfs.required=false",
                ],
                true,
            ),
        ),
        (
            "a text converter",
            &[
                "global",
                "diff.y.textconv\nmine",
                "local",
                "diff.x.textconv\ntheirs",
            ],
            contents(&[], false),
        ),
        (
            "hooks",
            &[
                "global",
                "hook.y.command\nmine",
                "local",
                "hook.x.event\npost-index-change",
                "local",
                "hook.x.command\ntheirs",
            ],
            contents(&["hook.x.enabled=false", "hook.y.enabled=false"], true),
        ),
        (
            "a filter with no name",
            &["local", "filter.clean\ntheirs"],
            contents(&[], true),
        ),
        (
            "a name `-c` can't hold",
            &["local", "filter.a=b.clean\ntheirs"],
            Err(
                "rho can't read changes here: the name of the git filter a=b holds a `=`"
                    .to_owned(),
            ),
        ),
    ];
    for (name, printed, expected) in cases {
        let mut settings = Settings::default();
        settings.read((printed.join("\0") + "\0").as_bytes());
        assert_eq!(settings.contents(), expected, "{name}");
    }
}

#[cfg(unix)]
mod programs {
    use std::os::unix::fs::PermissionsExt as _;

    use pretty_assertions::assert_eq;

    use super::super::*;
    use crate::git::test_git::git;

    /// A program at `path` that leaves its name in `ran` beside it, then
    /// passes on what it reads.
    fn program(path: &Path) -> String {
        let ran = path.with_file_name("ran");
        let script = format!(
            "#!/bin/sh\necho ran >> '{}'\nexec cat \"$@\"\n",
            ran.display()
        );
        std::fs::write(path, script).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path.display().to_string()
    }

    /// A repository whose files go through the filter and the text converter
    /// `driver`.
    fn repository(at: &Path, driver: &[u8]) {
        std::fs::create_dir_all(at).unwrap();
        git(at, &["init", "--quiet", "--initial-branch=main"]);
        let attributes = [b"*.dat filter=", driver, b" diff=", driver, b"\n"].concat();
        std::fs::write(at.join(".gitattributes"), attributes).unwrap();
        std::fs::write(at.join("a.dat"), "one\n").unwrap();
        git(at, &["add", "."]);
        git(at, &["commit", "--quiet", "-m", "a"]);
    }

    /// Has the settings in `git_dir` name `program` wherever git takes one.
    fn name_programs(git_dir: &Path, driver: &[u8], program: &str) {
        let path = git_dir.join("config");
        let mut settings = std::fs::read(&path).unwrap();
        settings.extend(
            format!(
                "[core]\nfsmonitor = {program}\n\
                 [diff]\nexternal = {program}\nsubmodule = diff\n\
                 [hook \"x\"]\nevent = post-index-change\ncommand = {program}\n"
            )
            .bytes(),
        );
        for (section, key) in [("filter", "clean"), ("diff", "textconv")] {
            settings.extend(format!("[{section} \"").bytes());
            settings.extend(driver);
            settings.extend(format!("\"]\n{key} = {program}\n").bytes());
        }
        std::fs::write(path, settings).unwrap();
    }

    fn printed(command: Command) -> String {
        let output = command.into_std().output().unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    // Covers: reading a folder's files, status and diff runs no program from
    // its own settings, a submodule's, or those of a folder in it that is
    // laid out as a repository, from its top or a folder below, whatever the
    // names, and still says what changed; the person's own filter runs as in
    // a terminal. A submodule that a link leads to is refused.
    // Owner: git reads.
    #[tokio::test]
    async fn a_read_runs_only_the_persons_own_programs() {
        let home = tempfile::tempdir().unwrap();
        let [work, module, theirs, mine] =
            ["work", "module", "theirs", "mine"].map(|name| home.path().join(name));
        std::fs::create_dir_all(&theirs).unwrap();
        std::fs::create_dir_all(&mine).unwrap();
        let folders_own = program(&theirs.join("program"));
        // A name that is not text.
        repository(&module, b"\xff");
        repository(&work, b"x");
        let from = module.display().to_string();
        git(
            &work,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "--quiet",
                "add",
                &from,
                "sub",
            ],
        );
        git(&work, &["commit", "--quiet", "-m", "sub"]);
        // Settings that name a git dir's work tree, tracked like any file.
        let inner = work.join("inner");
        for dir in ["objects", "refs"] {
            std::fs::create_dir_all(inner.join(dir)).unwrap();
        }
        std::fs::write(inner.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        let settings = format!("[core]\nrepositoryformatversion = 0\nbare = false\nworktree = .\nfsmonitor = {folders_own}\n");
        std::fs::write(inner.join("config"), settings).unwrap();
        name_programs(&work.join(".git"), b"x", &folders_own);
        name_programs(&work.join(".git/modules/sub"), b"\xff", &folders_own);
        for at in [&work, &work.join("sub")] {
            std::fs::write(at.join("a.dat"), "two\n").unwrap();
        }
        let below = work.join("below");
        std::fs::create_dir(&below).unwrap();
        let persons = home.path().join("gitconfig");
        std::fs::write(&persons, "").unwrap();
        let environment: ClientEnvironment = ClientEnvironment::of_this_process()
            .into_iter()
            .chain([
                (
                    "GIT_CONFIG_GLOBAL".to_owned(),
                    persons.display().to_string(),
                ),
                ("GIT_CONFIG_SYSTEM".to_owned(), "/dev/null".to_owned()),
            ])
            .collect();
        let read = async |at: &Path| {
            let reader = Reader::of_client(at, &environment);
            let contents = reader.contents().await.unwrap();
            // Said the same way where the caller may block.
            assert_eq!(reader.contents_blocking().unwrap(), contents);
            let mut status = contents.status(reader);
            status.args(["--porcelain", "--untracked-files=no"]);
            let mut diff = contents.diff(reader);
            diff.args(["--numstat", "HEAD", "--", ":/a.dat"]);
            let mut submodule = contents.diff(reader);
            submodule.args(["HEAD", "--", ":/sub"]);
            assert!(printed(submodule).contains("-dirty"));
            (printed(status), printed(diff))
        };

        let in_inner = Reader::of_client(&inner, &environment);
        printed(in_inner.names(&["ls-files", "--deleted"]));
        let sub = Reader::of_client(&work, &environment);
        printed(sub.names(&["ls-files", "--deleted"]));
        let changed = (" M a.dat\n M sub\n".to_owned(), "1\t1\ta.dat\n".to_owned());
        for at in [&work, &below] {
            assert_eq!(read(at).await, changed, "{}", at.display());
        }
        assert!(
            !theirs.join("ran").exists(),
            "a program of the folder's ran"
        );

        let persons_own = program(&mine.join("program"));
        std::fs::write(&persons, format!("[filter \"x\"]\nclean = {persons_own}\n")).unwrap();
        assert_eq!(read(&work).await, changed);
        assert!(
            mine.join("ran").exists(),
            "the person's own filter did not run"
        );
        assert!(
            !theirs.join("ran").exists(),
            "a program of the folder's ran"
        );

        std::fs::rename(work.join("sub"), work.join("moved")).unwrap();
        std::os::unix::fs::symlink("moved", work.join("sub")).unwrap();
        assert_eq!(
            Reader::of_client(&work, &environment)
                .contents()
                .await
                .unwrap_err(),
            "rho can't read changes here: a link leads to the submodule sub"
        );
    }

    // Covers: a changed file that Git LFS holds is shown though the person's
    // text converter fails on an LFS pointer; elsewhere the converter runs.
    // Owner: git reads.
    #[tokio::test]
    async fn no_text_converter_gets_an_lfs_pointer() {
        let home = tempfile::tempdir().unwrap();
        let persons = home.path().join("gitconfig");
        std::fs::write(&persons, "[diff \"lfs\"]\ntextconv = false\n").unwrap();
        let environment: ClientEnvironment = ClientEnvironment::of_this_process()
            .into_iter()
            .chain([
                (
                    "GIT_CONFIG_GLOBAL".to_owned(),
                    persons.display().to_string(),
                ),
                ("GIT_CONFIG_SYSTEM".to_owned(), "/dev/null".to_owned()),
            ])
            .collect();
        for (attributes, shown) in [("filter=lfs diff=lfs", true), ("diff=lfs", false)] {
            let work = home.path().join(attributes);
            repository(&work, b"x");
            std::fs::write(work.join(".gitattributes"), format!("*.dat {attributes}\n")).unwrap();
            std::fs::write(work.join("a.dat"), "two\n").unwrap();
            let reader = Reader::of_client(&work, &environment);
            let mut diff = reader.contents().await.unwrap().diff(reader);
            let output = diff.args(["--", "a.dat"]).output().await.unwrap();
            assert_eq!(output.status.success(), shown, "{attributes}: {output:?}");
        }
    }

    // Covers: git lists a large index to its end while the runtime is busy
    // with other work, so the read isn't given up on as too slow.
    // Owner: git reads.
    #[tokio::test]
    async fn git_lists_the_index_while_the_runtime_is_busy() {
        use std::io::{BufRead as _, BufReader};

        /// Bounds each wait on an explicit signal; never the way a test syncs.
        const TRIPWIRE: std::time::Duration = std::time::Duration::from_secs(30);

        let home = tempfile::tempdir().unwrap();
        let pipe = home.path().join("said");
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(made.unwrap().success());
        // Open to write too, so opening it waits for no writer.
        let mut both = std::fs::OpenOptions::new();
        let said = both.read(true).write(true).open(&pipe).unwrap();
        // A git with no settings to tell of, and an index past any pipe.
        let script = format!(
            "#!/bin/sh\ncase \"$*\" in *ls-files*) ;; *) exit 1 ;; esac\n\
             echo started > '{pipe}'\nhead -c 4000000 /dev/zero\necho ended > '{pipe}'\n",
            pipe = pipe.display()
        );
        crate::executable::write_program(&home.path().join("git"), &script);
        let path = format!(
            "{}:{}",
            home.path().display(),
            std::env::var("PATH").unwrap()
        );
        let environment: ClientEnvironment = ClientEnvironment::of_this_process()
            .into_iter()
            .chain([("PATH".to_owned(), path)])
            .collect();

        let (started, starts) = tokio::sync::oneshot::channel();
        let (ended, ends) = std::sync::mpsc::channel();
        // A thread of its own, which a failed test doesn't wait for.
        std::thread::spawn(move || {
            let mut lines = BufReader::new(said).lines().map(Result::unwrap);
            started.send(lines.next().unwrap()).unwrap();
            ended.send(lines.next().unwrap()).unwrap();
        });
        let busy = async {
            tokio::time::timeout(TRIPWIRE, starts)
                .await
                .unwrap()
                .unwrap();
            // Holds up the only thread the test's runtime has.
            ends.recv_timeout(TRIPWIRE)
                .expect("git waits for the runtime to read what it prints")
        };
        let reader = Reader::of_client(home.path(), &environment);
        let (contents, _) = tokio::join!(reader.contents(), busy);
        assert_eq!(contents, super::contents(&[], true));
    }
}
