//! Which programs a repository's own git settings name, and the settings with
//! which git runs without them.

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    path::Path,
};

use super::{WorktreeError, REMOTE};
use crate::git::{entries, named, os_string, Whose};
use rho_other_agents::control_chars::{escape_controls, LineBreaks};

/// The settings that name a program one of these commands may start, or say
/// that one runs. Those for editors, pagers and signatures are not among
/// them: nothing here starts one.
///
/// Git LFS and credential helpers have settings of their own, which name
/// programs too, so all of theirs are looked up, and count unless they are
/// among [`HARMLESS_LFS`] or [`HARMLESS_CREDENTIAL`].
const LOOKED_UP: &str = concat!(
    r"^(filter\..*|merge\..*\.driver|hook\..*|lfs\..*|credential\..*",
    // Git LFS before 3.8.1 finds its transfer programs anywhere in a key.
    r"|.*[Ll][Ff][Ss].[Cc][Uu][Ss][Tt][Oo][Mm][Tt][Rr][Aa][Nn][Ss][Ff][Ee][Rr].*",
    r"|remote\..*\.(uploadpack|vcs)|protocol\..*",
    r"|core\.(hookspath|sshcommand|gitproxy|askpass|alternaterefscommand)",
    r"|gc\.recentobjectshook)$"
);

/// The last part of the settings of Git LFS that name no program, by its manual
/// and source. `storage` has it write there, but only files named by a hash.
const HARMLESS_LFS: [&str; 45] = [
    "access",
    "activitytimeout",
    "allowincompletepush",
    "automultiplex",
    "autodetect",
    "basictransfersonly",
    "batchsize",
    "cachecredentials",
    "concurrenttransfers",
    "contenttype",
    "defaulttokenttl",
    "dialtimeout",
    "enablehrefrewrite",
    "fetchexclude",
    "fetchinclude",
    "fetchrecentalways",
    "fetchrecentcommitsdays",
    "fetchrecentrefsdays",
    "fetchrecentremoterefs",
    "forceprogress",
    "gitprotocol",
    "httpdownloadencoding",
    "keepalive",
    "largefilewarning",
    "lockignoredfiles",
    "locksverify",
    "maxretries",
    "maxretrydelay",
    "maxretrytime",
    "maxverifies",
    "pathfiltercachesize",
    "pruneoffsetdays",
    "pruneremotetocheck",
    "pruneverifyremotealways",
    "pruneverifyunreachablealways",
    "pushurl",
    "repositoryformatversion",
    "retries",
    "searchall",
    "setlockablereadonly",
    "skipdownloaderrors",
    "sshtransfer",
    "storage",
    "tlstimeout",
    "url",
];

/// The same of git's credentials and of Git Credential Manager. Not among them
/// are its settings that write a file, say where it keeps passwords, or give
/// an address it opens in a browser.
const HARMLESS_CREDENTIAL: [&str; 17] = [
    "allowunsaferemotes",
    "allowwindowsauth",
    "autodetecttimeout",
    "azreposcredentialtype",
    "bitbucketauthmodes",
    "githubaccountfiltering",
    "githubauthmodes",
    "gitlabauthmodes",
    "guiprompt",
    "guisoftwarerendering",
    "interactive",
    "namespace",
    "protectprotocol",
    "provider",
    "sanitizeprompt",
    "usehttppath",
    "username",
];

/// How much of a program a message shows. The longest in use, those of Git LFS
/// and git-crypt, have some 40 characters.
const MAX_SHOWN: usize = 200;

/// How `git config` exits when it doesn't know an option.
const USAGE_ERROR: i32 = 129;

/// What a setting that [`LOOKED_UP`] finds is about.
enum Kind {
    Filter,
    /// A hook by name: whether this says which program runs, and when.
    Hook {
        says_what: bool,
    },
    /// What Git LFS runs.
    Lfs,
    /// Nothing starts by it.
    Harmless,
    MergeDriver,
    /// Which transports may run.
    Protocol,
    HooksPath,
    /// What a clean-up asks which old objects to keep.
    RecentObjects,
    /// What a fetch runs.
    Transport(Transport),
}

enum Transport {
    CredentialHelper,
    /// What a credential helper runs, by a setting of its own.
    OfCredentialHelper,
    UploadPack,
    RemoteHelper,
    SshCommand,
    Proxy,
    AskPass,
    AlternateRefs,
}

impl Kind {
    fn of(key: &[u8]) -> Option<Self> {
        let first = key.split(|&byte| byte == b'.').next()?;
        let last = key.rsplit(|&byte| byte == b'.').next()?;
        let is_in = |harmless: &[&str]| harmless.iter().any(|one| one.as_bytes() == last);
        Some(match (first, last) {
            _ if names_transfer(key) => Self::Lfs,
            (b"lfs", _) if is_in(&HARMLESS_LFS) => Self::Harmless,
            (b"lfs", _) => Self::Lfs,
            (b"credential", _) if is_in(&HARMLESS_CREDENTIAL) => Self::Harmless,
            (b"filter", _) => Self::Filter,
            (b"hook", _) => Self::Hook {
                // Any other, such as how many run at once, leaves whose
                // program it is.
                says_what: matches!(last, b"command" | b"event" | b"enabled"),
            },
            (b"merge", b"driver") => Self::MergeDriver,
            (b"protocol", _) => Self::Protocol,
            (b"core", b"hookspath") => Self::HooksPath,
            (b"gc", b"recentobjectshook") => Self::RecentObjects,
            (b"credential", b"helper") => Self::Transport(Transport::CredentialHelper),
            (b"credential", _) => Self::Transport(Transport::OfCredentialHelper),
            (b"remote", b"uploadpack") => Self::Transport(Transport::UploadPack),
            (b"remote", b"vcs") => Self::Transport(Transport::RemoteHelper),
            (b"core", b"sshcommand") => Self::Transport(Transport::SshCommand),
            (b"core", b"gitproxy") => Self::Transport(Transport::Proxy),
            (b"core", b"askpass") => Self::Transport(Transport::AskPass),
            (b"core", b"alternaterefscommand") => Self::Transport(Transport::AlternateRefs),
            _ => return None,
        })
    }
}

/// Whether some Git LFS takes `key` for one of a transfer program.
fn names_transfer(key: &[u8]) -> bool {
    let key = key.to_ascii_lowercase();
    let mut parts = key.windows(b"lfs.customtransfer".len());
    // Older ones take any byte for the dot.
    parts.any(|part| part.starts_with(b"lfs") && part.ends_with(b"customtransfer"))
}

/// How git runs in a repository without the programs its own settings name.
#[derive(Debug, Default)]
pub(super) struct Without {
    /// `<key>=<value>` for `-c`, but for hooks.
    settings: Vec<OsString>,
    /// Those for hooks.
    hooks: Vec<OsString>,
    /// What each filter would run that a checkout then needs, by its name and
    /// for people.
    pub(super) filters: BTreeMap<String, Vec<String>>,
    /// What a fetch would run, for people: which settings name it, not their
    /// values, as a credential helper may have a password in it.
    pub(super) transport: BTreeSet<String>,
    /// The same for a remote other than [`REMOTE`]: only a checkout in a
    /// partial clone of it fetches from there.
    elsewhere: BTreeSet<String>,
    /// Whether the settings name a proxy command.
    names_proxy: bool,
    /// Whether git looks for hooks where the person's own settings say.
    pub(super) persons_hooks: bool,
    /// Whether the repository's settings name a `post-checkout` hook.
    pub(super) names_hook: bool,
}

impl Without {
    /// Reads the settings git has in `dir`, told `globals` before its command.
    pub(super) async fn read(dir: &Path, globals: &[OsString]) -> Result<Self, WorktreeError> {
        let config = |options: &[&str]| {
            let mut command = as_the_persons(dir);
            // Not `off`, whose settings it would print as the person's.
            command.env_remove("GIT_CONFIG");
            // In others `.` matches no byte that isn't text.
            command.env("LC_ALL", "C").args(globals);
            command.args(["config", "-z"]).args(options);
            command
        };
        let failed = |detail: String| WorktreeError::SettingsUnread {
            repository: dir.to_owned(),
            detail,
        };
        let mut scoped = config(&["--show-scope", "--get-regexp", LOOKED_UP]);
        let scoped = scoped.output().await.map_err(WorktreeError::NoGit)?;
        match scoped.status.code() {
            Some(0) => Self::of(&scoped.stdout).map_err(failed),
            Some(1) => Ok(Self::default()),
            // Git before 2.26 can't say whose a setting is, only which are the
            // repository's.
            Some(USAGE_ERROR) => {
                let own = format!(r"^extensions\.worktreeconfig$|{LOOKED_UP}");
                let mut own = config(&["--local", "--includes", "--get-regexp", &own]);
                let own = own.output().await.map_err(WorktreeError::NoGit)?;
                let mut keys = own.stdout.split(|&byte| byte == 0);
                let is_harmless = keys.all(|entry| {
                    let key = entry.split(|&byte| byte == b'\n').next();
                    let key = key.unwrap_or_default();
                    key.is_empty() || matches!(Kind::of(key), Some(Kind::Harmless))
                });
                match own.status.code() {
                    // So all there is of the others is the person's.
                    Some(0 | 1) if is_harmless => {
                        let mut hooks = config(&["--get-regexp", r"^core\.hookspath$"]);
                        let hooks = hooks.output().await.map_err(WorktreeError::NoGit)?;
                        let mut scoped = Vec::new();
                        for entry in hooks.stdout.split_inclusive(|&byte| byte == 0) {
                            scoped.extend_from_slice(b"global\0");
                            scoped.extend_from_slice(entry);
                        }
                        Self::of(&scoped).map_err(failed)
                    }
                    _ => Err(failed(
                        "git 2.26 or later is needed where a repository's own settings name programs"
                            .to_owned(),
                    )),
                }
            }
            _ => Err(failed(
                String::from_utf8_lossy(&scoped.stderr).trim().to_owned(),
            )),
        }
    }

    /// What `git config --show-scope -z --get-regexp` printed; an error, for
    /// people, for a setting that can't be turned off.
    fn of(printed: &[u8]) -> Result<Self, String> {
        let mut persons: BTreeMap<Vec<u8>, Vec<Vec<u8>>> = BTreeMap::new();
        let mut own: BTreeMap<Vec<u8>, Vec<Vec<u8>>> = BTreeMap::new();
        for (whose, key, value) in entries(printed) {
            let of = match whose {
                Whose::Persons => &mut persons,
                Whose::Folders => &mut own,
            };
            of.entry(key.to_owned()).or_default().push(value.to_owned());
        }
        let settings = Named { persons, own };
        let mut without = Self::default();
        let mut filters = BTreeSet::new();
        let mut hooks = BTreeSet::new();
        let mut lfs = Vec::new();
        let mut misleads_helpers = false;
        for (key, values) in &settings.own {
            let kind =
                Kind::of(key).ok_or_else(|| format!("{} can't be turned off", shown(key)))?;
            // Off, or as the person has it.
            let back = |or: &str| settings.persons(key).cloned().unwrap_or_else(|| or.into());
            match kind {
                Kind::Filter => filters.extend(named(key)),
                Kind::Hook { says_what } => {
                    hooks.extend(named(key).filter(|_| says_what));
                    without.names_hook |= key.ends_with(b".event")
                        && values.iter().any(|event| event == b"post-checkout");
                }
                Kind::Harmless => {}
                Kind::Lfs => {
                    if settings.differs(key) {
                        lfs.push(program_in(&shown(key)));
                    }
                }
                Kind::MergeDriver => without.set(key, &back(""))?,
                Kind::Protocol => {
                    // The one transport whose address is itself a command.
                    let ext = b"protocol.ext.allow";
                    let allowed = settings.persons(ext);
                    without.set(ext, allowed.map_or(&b"never"[..], Vec::as_slice))?;
                }
                // The person's, if any, comes below.
                Kind::HooksPath => {}
                Kind::RecentObjects => {
                    // An empty one takes none before it away, so nothing is
                    // collected on the way.
                    without.set(b"gc.auto", b"0")?;
                    without.set(b"maintenance.auto", b"false")?;
                }
                Kind::Transport(transport) => {
                    let name = match transport {
                        // Its address may hold a password too.
                        Transport::CredentialHelper | Transport::OfCredentialHelper => {
                            let last = key.rsplit(|&byte| byte == b'.').next();
                            format!("credential.{}", shown(last.unwrap_or_default()))
                        }
                        Transport::UploadPack
                        | Transport::RemoteHelper
                        | Transport::SshCommand
                        | Transport::Proxy
                        | Transport::AskPass
                        | Transport::AlternateRefs => shown(key),
                    };
                    if settings.differs(key) {
                        let ours = format!("remote.{REMOTE}.");
                        let is_elsewhere =
                            key.starts_with(b"remote.") && !key.starts_with(ours.as_bytes());
                        let fetches = match is_elsewhere {
                            true => &mut without.elsewhere,
                            false => &mut without.transport,
                        };
                        fetches.insert(program_in(&name));
                    }
                    match transport {
                        Transport::CredentialHelper => without.persons_helpers(&settings)?,
                        // Below, as it takes the person's helpers away too.
                        Transport::OfCredentialHelper => {
                            misleads_helpers |= settings.differs(key);
                        }
                        Transport::UploadPack => without.set(key, &back("git-upload-pack"))?,
                        Transport::SshCommand => without.set(key, &back("ssh"))?,
                        Transport::AlternateRefs => without.set(key, &back("true"))?,
                        // Git takes the first one that fits, so only a
                        // variable turns it off.
                        Transport::Proxy => without.names_proxy = true,
                        Transport::RemoteHelper | Transport::AskPass => {
                            without.set(key, &back(""))?;
                        }
                    }
                }
            }
        }
        if misleads_helpers {
            // The person's own helper would read it, and may take one for an
            // address over any that turns it off.
            without.set(b"credential.helper", b"")?;
        }
        // Not where the repository has another one, which may be there to keep
        // the person's off. Git looks for a relative one in the checkout, where
        // it is the repository's.
        let hooks_path = settings.persons(b"core.hookspath");
        let hooks_path = hooks_path.filter(|path| {
            let own = settings.own(b"core.hookspath");
            own.is_none_or(|own| own == *path)
        });
        let hooks_path = hooks_path.filter(|path| {
            path.starts_with(b"~")
                || os_string(path).is_some_and(|path| Path::new(&path).is_absolute())
        });
        if let Some(path) = hooks_path {
            without.hooks.push(setting(b"core.hooksPath", path)?);
            without.persons_hooks = true;
        }
        if !(without.transport.is_empty() && without.elsewhere.is_empty()) {
            // Else Git LFS leaves its pointers where it can't fetch.
            without.set(b"lfs.skipdownloaderrors", b"false")?;
        }
        for hook in hooks {
            let enabled = [&hook, &b".enabled"[..]].concat();
            without.hooks.push(setting(&enabled, b"false")?);
        }
        if !lfs.is_empty() {
            filters.insert(b"filter.lfs".to_vec());
        }
        for filter in filters {
            let lfs = match filter == b"filter.lfs" {
                true => std::mem::take(&mut lfs),
                false => Vec::new(),
            };
            without.filter(&settings, &filter, lfs)?;
        }
        Ok(without)
    }

    /// Has the credential helpers be the person's alone, but for those the
    /// repository turns off.
    fn persons_helpers(&mut self, settings: &Named) -> Result<(), String> {
        // An empty one drops all before it.
        self.set(b"credential.helper", b"")?;
        for (key, values) in &settings.persons {
            // One for an address with a `=` can't be named on a command line;
            // git then asks for less than the person set up.
            if is_helper(key) && !key.contains(&b'=') {
                for value in values {
                    self.set(key, value)?;
                }
            }
        }
        for (key, values) in &settings.own {
            if !is_helper(key) || key.contains(&b'=') {
                continue;
            }
            let Some(reset) = values.iter().rposition(Vec::is_empty) else {
                continue;
            };
            self.set(key, b"")?;
            // It may name some of the person's again.
            let persons = settings.persons.get(key);
            for value in &values[reset + 1..] {
                if persons.is_some_and(|persons| persons.contains(value)) {
                    self.set(key, value)?;
                }
            }
        }
        Ok(())
    }

    /// Turns off `filter`, as `filter.<name>`, where the repository's program
    /// would run, and has git stop where it is needed. `beside` is what that
    /// would run besides.
    fn filter(
        &mut self,
        settings: &Named,
        filter: &[u8],
        beside: Vec<String>,
    ) -> Result<(), String> {
        let key = |part: &str| [filter, b".", part.as_bytes()].concat();
        // Git runs `process` alone where it is set, even to nothing.
        let runs = ["process", "smudge"].into_iter().find_map(|part| {
            let (own, persons) = (settings.own(&key(part)), settings.persons(&key(part)));
            own.or(persons).map(|runs| (runs, persons != Some(runs)))
        });
        // `cat`, which tools that only clean set, changes nothing.
        let runs = runs.filter(|(runs, _)| !matches!(runs.trim_ascii(), b"" | b"cat"));
        let mut needs = Vec::new();
        if let Some((runs, is_own)) = runs {
            needs = beside;
            if is_own {
                let runs = cut(&shown(runs));
                let filter = shown(filter).replacen('.', " ", 1);
                needs.push(format!("`{runs}` ({filter})"));
            }
        }
        for part in ["clean", "smudge", "process"] {
            let own = settings.own(&key(part));
            if !needs.is_empty() {
                self.set(&key(part), b"")?;
            } else if let Some(own) = own.filter(|own| !own.is_empty()) {
                // As the person has it too, or off.
                let same = settings.persons(&key(part)) == Some(own);
                self.set(&key(part), if same { own } else { b"" })?;
            }
        }
        if !needs.is_empty() {
            self.set(&key("required"), b"true")?;
            let name = String::from_utf8_lossy(&filter[b"filter.".len()..]);
            self.filters.insert(name.into_owned(), needs);
        } else if runs.is_none() {
            self.set(&key("required"), b"false")?;
        }
        Ok(())
    }

    fn set(&mut self, key: &[u8], value: &[u8]) -> Result<(), String> {
        self.settings.push(setting(key, value)?);
        Ok(())
    }

    /// Whether a checkout may lack a program.
    pub(super) fn lacks_some(&self) -> bool {
        !(self.filters.is_empty() && self.transport.is_empty() && self.elsewhere.is_empty())
    }

    /// What a fetch from [`REMOTE`] would run, for a sentence.
    pub(super) fn fetch_runs(&self) -> Option<String> {
        joined(self.transport.iter())
    }

    /// What a checkout that fetches would run for that.
    fn checkout_fetch_runs(&self) -> Option<String> {
        joined(self.transport.iter().chain(&self.elsewhere))
    }

    /// What a checkout that ended with `stderr` lacked, for a sentence; none
    /// when it failed for another reason.
    pub(super) fn lacked(&self, stderr: &str) -> Option<String> {
        let failed = |name: &str| stderr.contains(&format!("smudge filter {name} failed"));
        if let Some((_, programs)) = self.filters.iter().find(|(name, _)| failed(name)) {
            return joined(programs.iter());
        }
        // Git LFS and a partial clone fetch as they check out. A file that did
        // not come is one git can't read.
        let fetches = ["promisor remote", "unable to read sha1 file"];
        let fetched = failed("lfs") || fetches.iter().any(|fetch| stderr.contains(fetch));
        self.checkout_fetch_runs().filter(|_| fetched)
    }
}

/// The settings [`LOOKED_UP`] finds: each key's values, in git's order.
struct Named {
    persons: BTreeMap<Vec<u8>, Vec<Vec<u8>>>,
    /// The repository's own.
    own: BTreeMap<Vec<u8>, Vec<Vec<u8>>>,
}

impl Named {
    /// The one that counts of the person's.
    fn persons(&self, key: &[u8]) -> Option<&Vec<u8>> {
        self.persons.get(key)?.last()
    }

    /// The one that counts of the repository's.
    fn own(&self, key: &[u8]) -> Option<&Vec<u8>> {
        self.own.get(key)?.last()
    }

    /// Whether the repository names something for `key` that the person
    /// doesn't. An empty one names nothing, and most often resets a list.
    fn differs(&self, key: &[u8]) -> bool {
        let persons = self.persons.get(key).map_or(&[][..], Vec::as_slice);
        let mut own = self.own.get(key).into_iter().flatten();
        own.any(|value| !value.is_empty() && !persons.contains(value))
    }
}

/// `programs` for a sentence; none for none.
fn joined<'a>(programs: impl Iterator<Item = &'a String>) -> Option<String> {
    let programs: Vec<&str> = programs.map(String::as_str).collect();
    (!programs.is_empty()).then(|| programs.join(", "))
}

fn is_helper(key: &[u8]) -> bool {
    key.starts_with(b"credential.") && key.ends_with(b".helper")
}

fn program_in(setting: &str) -> String {
    format!("the program in `{}`", cut(setting))
}

/// `<key>=<value>` for `-c`; an error, for people, when it can't say that.
fn setting(key: &[u8], value: &[u8]) -> Result<OsString, String> {
    // `-c` ends a key at the first one.
    if key.contains(&b'=') {
        let end = key.iter().rposition(|&byte| byte == b'.');
        return Err(format!(
            "the name of its own settings `{}` holds a `=`",
            shown(&key[..end.unwrap_or(key.len())])
        ));
    }
    os_string(&[key, b"=", value].concat()).ok_or_else(|| format!("{} is not UTF-8", shown(key)))
}

/// A setting for people: one line, with nothing in it that hides the rest or
/// ends the quotes a message has around it.
fn shown(text: &[u8]) -> String {
    escape_controls(&String::from_utf8_lossy(text), LineBreaks::Escape).replace('`', "'")
}

/// `program`, with the end left out past [`MAX_SHOWN`] characters.
fn cut(program: &str) -> String {
    match program.char_indices().nth(MAX_SHOWN) {
        Some((end, _)) => format!("{}…", &program[..end]),
        None => program.to_owned(),
    }
}

impl Without {
    /// Has `command` run so, once it is [`off`].
    pub(super) fn apply(&self, command: &mut tokio::process::Command) {
        for setting in &self.settings {
            command.arg("-c").arg(setting);
        }
        self.apply_hooks(command);
        if self.names_proxy {
            command.env("GIT_PROXY_COMMAND", "");
        }
    }

    /// Has the hooks `command` starts itself be those of the person here,
    /// whatever was applied before.
    pub(super) fn only_these_hooks(&self, command: &mut tokio::process::Command) {
        command.args(["-c", "core.hooksPath=/dev/null"]);
        self.apply_hooks(command);
    }

    fn apply_hooks(&self, command: &mut tokio::process::Command) {
        for setting in &self.hooks {
            command.arg("-c").arg(setting);
        }
    }
}

#[cfg(test)]
#[path = "settings_tests.rs"]
mod tests;

use rho_git::checkout::as_the_persons;
