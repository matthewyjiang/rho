//! Running git to read a folder: git ignores helper programs from the
//! folder's own settings, its submodules' included, while the person's own
//! settings (system, global, command line) stay in force. Every `git` rho
//! runs to show or decide something goes through [`Reader`], which
//! `scripts/architecture.json` checks; the exceptions there are the commands
//! that change something, and the worktrees' checks of their own.
//!
//! A read never fetches either: in a partial clone, git says which object it
//! lacks, and files that Git LFS holds go through no text converter, which
//! would get the pointer.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    ffi::OsString,
    future::{ready, Future},
    path::{Component, Path, PathBuf},
    process::{Output, Stdio},
};

use futures_util::FutureExt as _;
use rho_protocol::ClientEnvironment;
use tokio::process::Command;

use super::{did_not_start, git_failure, host_command, long_output_within, LOCATION_ENV};

/// The settings [`Contents`] looks up: content filters, text converters,
/// what Git LFS runs beside its own filter, and hooks set up by name.
const LOOKED_UP: &str = r"^(filter\..*|diff\..*\.textconv|lfs\.extension\..*|hook\..*)$";

/// [`LOOKED_UP`] for a git that can't say whose a setting is, and knows no
/// hooks set up by name.
const LOOKED_UP_UNSCOPED: &str = r"^(filter\..*|diff\..*\.textconv|lfs\.extension\..*)$";

/// How `git config` exits when it doesn't know an option.
const USAGE_ERROR: i32 = 129;

/// git, to read the folder `dir`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Reader<'a> {
    dir: &'a Path,
    environment: Environment<'a>,
    starts: Starts,
    /// The folder's Git directory, for one git is not to find it from.
    git_dir: Option<&'a Path>,
}

#[derive(Clone, Copy, Debug)]
enum Environment<'a> {
    Client(&'a ClientEnvironment),
    ThisProcess,
}

#[derive(Clone, Copy, Debug)]
enum Starts {
    InFolder,
    Elsewhere,
}

impl<'a> Reader<'a> {
    /// git as a host call runs it ([`host_command`]).
    pub(crate) fn of_client(dir: &'a Path, environment: &'a ClientEnvironment) -> Self {
        Self {
            dir,
            environment: Environment::Client(environment),
            starts: Starts::InFolder,
            git_dir: None,
        }
    }

    /// git with this process's environment, less what names another
    /// repository ([`LOCATION_ENV`]).
    pub(crate) fn of_this_process(dir: &'a Path) -> Self {
        Self {
            dir,
            environment: Environment::ThisProcess,
            starts: Starts::InFolder,
            git_dir: None,
        }
    }

    /// Has git go to the folder itself (`-C`) rather than start there: it
    /// then runs, and fails, also where the folder is gone.
    pub(crate) fn started_elsewhere(self) -> Self {
        Self {
            starts: Starts::Elsewhere,
            ..self
        }
    }

    /// Tells git that `git_dir` is the folder's Git directory.
    pub(crate) fn told_git_dir(self, git_dir: &'a Path) -> Self {
        Self {
            git_dir: Some(git_dir),
            ..self
        }
    }

    /// `git args`, for a read of names, refs or settings. `status` and `diff`
    /// read files' contents too, so [`Contents`] makes those.
    pub(crate) fn names(&self, args: &[&str]) -> Command {
        debug_assert!(
            !matches!(args.first(), Some(&("status" | "diff"))),
            "git {args:?} reads contents"
        );
        let mut command = self.git();
        command.args(args);
        command
    }

    /// Looks up what `git status` and `git diff` need to read this folder,
    /// each git it takes within [`super::GIT_DEADLINE`]; why not, for people.
    pub(crate) async fn contents(&self) -> Result<Contents, String> {
        self.look_up(|mut command, folder| async move {
            // The index of a large repository is megabytes.
            long_output_within(&mut command, &folder)
                .await
                .map_err(|missing| missing.message(&folder))
        })
        .await
    }

    /// [`Self::contents`] for a caller that may block, with no deadline.
    pub(crate) fn contents_blocking(&self) -> Result<Contents, String> {
        self.look_up(|command, folder| {
            let output = command.into_std().output();
            ready(output.map_err(|error| did_not_start(&folder, &error)))
        })
        .now_or_never()
        .expect("each git ran to its end before its future was made")
    }

    fn git(&self) -> Command {
        let mut command = match self.environment {
            Environment::Client(environment) => host_command(self.dir, environment),
            Environment::ThisProcess => {
                let mut command = Command::new("git");
                for name in LOCATION_ENV {
                    command.env_remove(name);
                }
                command
                    .env("GIT_TERMINAL_PROMPT", "0")
                    .stdin(Stdio::null())
                    .kill_on_drop(true);
                command
            }
        };
        match self.starts {
            Starts::InFolder => command.current_dir(self.dir),
            Starts::Elsewhere => command.arg("-C").arg(self.dir),
        };
        if let Some(git_dir) = self.git_dir {
            command
                .env("GIT_DIR", git_dir)
                .env("GIT_WORK_TREE", self.dir);
        }
        command
            // Has `git config` read that one file alone.
            .env_remove("GIT_CONFIG")
            .env("GIT_LFS_SKIP_SMUDGE", "1")
            // Git before 2.44 knows only the first: no transport may run.
            .env("GIT_ALLOW_PROTOCOL", "none")
            .env("GIT_NO_LAZY_FETCH", "1")
            // Empty, as git before 2.36 takes `false` for a program's name.
            .args(["-c", "core.fsmonitor="])
            .args(["-c", "core.hooksPath=/dev/null"]);
        command
    }

    /// Reads the settings of the folder and of every submodule checked out
    /// below it, which `status` and `diff` go into, with `run` running git.
    async fn look_up<R>(&self, run: impl Fn(Command, PathBuf) -> R) -> Result<Contents, String>
    where
        R: Future<Output = Result<Output, String>>,
    {
        let mut settings = Settings::default();
        let mut folders = vec![self.dir.to_path_buf()];
        let mut seen = HashSet::new();
        while let Some(folder) = folders.pop() {
            let at = Reader {
                dir: &folder,
                environment: self.environment,
                starts: self.starts,
                git_dir: self.git_dir.filter(|_| folder == self.dir),
            };
            let git = |args: &[&str]| {
                let mut command = at.names(args);
                if folder != self.dir {
                    // As git goes into a submodule, whoever owns it.
                    command.env("GIT_DIR", ".git");
                }
                command
            };
            let look_up = |options: &[&str]| {
                let mut command = git(&[&["config", "-z"], options].concat());
                // In others `.` matches no byte that isn't text.
                command.env("LC_ALL", "C");
                command
            };
            let scoped = run(
                look_up(&["--show-scope", "--get-regexp", LOOKED_UP]),
                folder.clone(),
            )
            .await?;
            match scoped.status.code() {
                Some(0) => settings.read(&scoped.stdout),
                Some(1) => {}
                // Git before 2.26 can't say whose a setting is.
                Some(USAGE_ERROR) => {
                    let any = run(
                        look_up(&["--get-regexp", LOOKED_UP_UNSCOPED]),
                        folder.clone(),
                    )
                    .await?;
                    if any.status.code() != Some(1) {
                        return Err(
                            "git 2.26 or later is needed to read changes where a git filter or text converter is set up"
                                .to_owned(),
                        );
                    }
                }
                _ => return Err(git_failure(&scoped.stderr, scoped.status)),
            }
            // From the top, wherever in the work tree the folder is.
            let mut index = git(&["ls-files", "-z", "--full-name", "--stage", "--", ":/"]);
            index.env("GIT_LITERAL_PATHSPECS", "0");
            let index = run(index, folder.clone()).await?;
            if !index.status.success() {
                return Err(git_failure(&index.stderr, index.status));
            }
            let mut submodules = submodules(&index.stdout).peekable();
            if submodules.peek().is_none() {
                continue;
            }
            // Not always above the folder: a setting can name another.
            let top = run(git(&["rev-parse", "--show-toplevel"]), folder.clone()).await?;
            if !top.status.success() {
                return Err(git_failure(&top.stderr, top.status));
            }
            let top = os_string(top.stdout.strip_suffix(b"\n").unwrap_or(&top.stdout))
                .ok_or("the work tree's path is not UTF-8")?;
            for path in submodules {
                let submodule = checked_out(Path::new(&top), Path::new(&path))?;
                // A conflicted one is listed more than once.
                folders.extend(submodule.filter(|submodule| seen.insert(submodule.clone())));
            }
        }
        let converters = settings.names_converters();
        let mut contents = settings.contents()?;
        if contents.textconv && converters {
            let mut files = self.names(&["ls-files", "-z", "--", ":(top,attr:filter=lfs)"]);
            files.env("GIT_LITERAL_PATHSPECS", "0");
            let files = run(files, self.dir.to_path_buf()).await?;
            if !files.status.success() {
                return Err(git_failure(&files.stderr, files.status));
            }
            contents.textconv = files.stdout.is_empty();
        }
        Ok(contents)
    }
}

/// Where the submodules are that `git ls-files -z --stage` printed, each as
/// `160000 <commit> <stage>\t<path>`.
fn submodules(index: &[u8]) -> impl Iterator<Item = OsString> + '_ {
    index
        .split(|&byte| byte == 0)
        .filter(|record| record.starts_with(b"160000 "))
        .filter_map(|record| {
            let tab = record.iter().position(|&byte| byte == b'\t')?;
            os_string(&record[tab + 1..])
        })
}

/// The submodule at `path` in the work tree `top`, when it is checked out
/// there; an error, for people, when a link stands in its place: some
/// versions of git go through that one, out of the folder, and others fail.
fn checked_out(top: &Path, path: &Path) -> Result<Option<PathBuf>, String> {
    let mut at = top.to_path_buf();
    for part in path.components() {
        let Component::Normal(name) = part else {
            return Ok(None);
        };
        at.push(name);
        match at.symlink_metadata() {
            Ok(found) if found.is_dir() => {}
            // Git goes through none above it, but on Windows this may be a
            // junction, which it does go through.
            Ok(found) if found.is_symlink() && (cfg!(windows) || at == top.join(path)) => {
                return Err(format!(
                    "rho can't read changes here: a link leads to the submodule {}",
                    path.display()
                ));
            }
            _ => return Ok(None),
        }
    }
    let checked_out = at.join(".git").symlink_metadata().is_ok();
    Ok(checked_out.then_some(at))
}

/// What [`Reader::contents`] found: how `git status` and `git diff` run in
/// that folder.
//
// Settings changed between that look-up and the command are not seen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Contents {
    /// `<key>=<value>` for `-c`.
    settings: Vec<OsString>,
    /// Whether text converters run: not when the folder names one.
    textconv: bool,
}

impl Contents {
    /// `git status` as `reader` runs it, taking no optional lock, so it
    /// never races the person's own git.
    pub(crate) fn status(&self, reader: Reader<'_>) -> Command {
        let mut command = self.git(reader);
        command.arg("status");
        command
    }

    /// `git diff` as `reader` runs it, with no external diff program and
    /// names that are not ASCII unquoted. A submodule's change is a patch of
    /// its commit whatever `diff.submodule` says: git would read the
    /// submodule with none of these options.
    pub(crate) fn diff(&self, reader: Reader<'_>) -> Command {
        let mut command = self.git(reader);
        command.args(["diff", "--no-ext-diff", "--submodule=short"]);
        if !self.textconv {
            command.arg("--no-textconv");
        }
        command
    }

    /// `<key>=<value>` for the `-c` of a `git status` made elsewhere.
    pub(crate) fn settings(&self) -> &[OsString] {
        &self.settings
    }

    fn git(&self, reader: Reader<'_>) -> Command {
        let mut command = reader.git();
        for setting in &self.settings {
            command.arg("-c").arg(setting);
        }
        command.args(["--no-optional-locks", "-c", "core.quotePath=false"]);
        command
    }
}

/// Whose a setting is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Whose {
    /// The person's own: system, global, command line.
    Persons,
    Folders,
}

/// Each setting `git config --show-scope -z --get-regexp` printed, as
/// `<scope>`, then `<key>\n<value>`, or the key alone for one that is only
/// switched on.
pub(crate) fn entries(printed: &[u8]) -> impl Iterator<Item = (Whose, &[u8], &[u8])> {
    let mut printed = printed.split(|&byte| byte == 0);
    std::iter::from_fn(move || {
        let (scope, entry) = (printed.next()?, printed.next()?);
        let whose = match scope {
            b"system" | b"global" | b"command" => Whose::Persons,
            _ => Whose::Folders,
        };
        let (key, value) = match entry.iter().position(|&byte| byte == b'\n') {
            Some(end) => (&entry[..end], &entry[end + 1..]),
            None => (entry, &b"true"[..]),
        };
        Some((whose, key, value))
    })
}

/// The settings [`LOOKED_UP`] names, by whose they are.
#[derive(Debug, Default)]
struct Settings {
    /// The person's own, by key.
    person: HashMap<Vec<u8>, Vec<u8>>,
    /// The keys the folder, or a submodule, sets.
    folder: BTreeSet<Vec<u8>>,
    /// The hooks set up by name, `hook.<name>`, whoever set them.
    hooks: BTreeSet<Vec<u8>>,
}

impl Settings {
    /// Takes in what `git config --show-scope -z --get-regexp` printed. The
    /// last of a key counts.
    fn read(&mut self, printed: &[u8]) {
        for (whose, key, value) in entries(printed) {
            if key.starts_with(b"hook.") {
                self.hooks.extend(named(key));
                continue;
            }
            match whose {
                Whose::Persons => {
                    self.person.insert(key.to_owned(), value.to_owned());
                }
                Whose::Folders => {
                    self.folder.insert(key.to_owned());
                }
            }
        }
    }

    /// Whether the person has a text converter set up.
    fn names_converters(&self) -> bool {
        self.person.keys().any(|key| key.ends_with(b".textconv"))
    }

    /// Each filter the folder sets goes back to the person's own, or off;
    /// hooks are off, as those in files are.
    fn contents(self) -> Result<Contents, String> {
        let mut filters = BTreeSet::new();
        let mut lfs_extended = false;
        let mut textconv = true;
        for key in &self.folder {
            if key.starts_with(b"filter.") {
                filters.extend(named(key));
            } else if key.starts_with(b"lfs.") {
                // Git LFS fails when an extension it knows of can't run.
                lfs_extended = true;
                filters.insert(b"filter.lfs".to_vec());
            } else {
                textconv = false;
            }
        }
        // `-c` ends a key at the first one.
        let unsettable = |name: &&Vec<u8>| name.contains(&b'=');
        if let Some(name) = filters.iter().chain(&self.hooks).find(unsettable) {
            return Err(format!(
                "rho can't read changes here: the name of the git {} holds a `=`",
                String::from_utf8_lossy(name).replacen('.', " ", 1)
            ));
        }
        let mut settings = Vec::new();
        for hook in &self.hooks {
            let setting = os_string(&[hook, &b".enabled=false"[..]].concat());
            settings.push(setting.ok_or("a git hook's name is not UTF-8")?);
        }
        for filter in filters {
            let off = lfs_extended && filter == b"filter.lfs";
            let key = |part: &str| [&filter[..], b".", part.as_bytes()].concat();
            let persons = |part: &str| self.person.get(&key(part)).filter(|_| !off);
            let set = |part: &str| off || self.folder.contains(&key(part));
            let mut put = |part: &str, value: &[u8]| {
                let setting = os_string(&[&key(part), &b"="[..], value].concat());
                let setting = setting.ok_or("a git filter's settings are not UTF-8")?;
                settings.push(setting);
                Ok::<_, String>(())
            };
            for part in ["clean", "smudge", "process"] {
                if set(part) {
                    put(part, persons(part).map_or(&b""[..], Vec::as_slice))?;
                }
            }
            // Git runs `process` alone where it is set, even to nothing, and
            // fails on a required filter that doesn't run.
            let runs = match (persons("process"), set("process")) {
                (Some(process), _) => !process.is_empty(),
                (None, true) => false,
                (None, false) => persons("clean").is_some_and(|clean| !clean.is_empty()),
            };
            let required = persons("required").filter(|_| runs);
            put("required", required.map_or(&b"false"[..], Vec::as_slice))?;
        }
        Ok(Contents { settings, textconv })
    }
}

/// The `<section>.<name>` of the setting `key`, less its last part; none for
/// one with no name, which git ignores.
pub(crate) fn named(key: &[u8]) -> Option<Vec<u8>> {
    let first = key.iter().position(|&byte| byte == b'.')?;
    let last = key.iter().rposition(|&byte| byte == b'.')?;
    (last > first).then(|| key[..last].to_owned())
}

/// What git printed, as an argument or a path: its bytes on Unix.
#[cfg(unix)]
pub(crate) fn os_string(bytes: &[u8]) -> Option<OsString> {
    use std::os::unix::ffi::OsStrExt as _;
    Some(std::ffi::OsStr::from_bytes(bytes).to_owned())
}

/// What git printed, as an argument or a path: git prints UTF-8 here.
#[cfg(not(unix))]
pub(crate) fn os_string(bytes: &[u8]) -> Option<OsString> {
    String::from_utf8(bytes.to_vec()).ok().map(OsString::from)
}

#[cfg(test)]
#[path = "reading_tests.rs"]
mod tests;
