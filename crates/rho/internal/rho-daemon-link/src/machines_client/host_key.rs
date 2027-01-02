//! An ssh host key this machine doesn't know: showing it to the person
//! before it is trusted, and writing it to `known_hosts` once they said
//! yes, for a link made without a terminal ssh could ask at.
//!
//! ssh decides, and this only ever adds to its refusals:
//!
//! 1. Linking runs ssh with `StrictHostKeyChecking=yes`. Only once ssh
//!    refused the host's key is [`HostKeys::examine`] asked why.
//! 2. It connects again, offering no key or password, with an empty file
//!    before the person's own `known_hosts` files. ssh checks the key
//!    against all of them, and writes one that none refuses to the empty
//!    file, as the one line it would add itself.
//! 3. ssh also takes a key as new when the host is listed with only a
//!    `@cert-authority`, or with another key `@revoked`. So the name on
//!    that line must be listed nowhere, as `ssh-keygen -F` finds it.
//!    Whatever can't be checked is not offered.
//! 4. [`OfferedKey::trust`] checks once more and appends that same line.
//!    It changes no line that is there. The link then runs as in 1, so a
//!    host that shows another key by then is refused.

use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io::{self, Read as _, Seek as _, SeekFrom, Write as _},
    path::{Path, PathBuf},
    process::Output,
    time::Duration,
};

use base64::Engine as _;
use sha2::{Digest as _, Sha256};

use super::ssh;

/// The longest one connection that only reads a host's key may take.
//
// Tripwire: ssh connects within CONNECT_TIMEOUT (10 s), a jump host
// before it within as much again, and the two then exchange keys, which a
// host that answers at all does well within 10 s: 30 s, and a fifth.
const READ_KEY_TIMEOUT: Duration = Duration::from_secs(36);

/// The longest `ssh -G` or `ssh-keygen -F` runs. Both read local files, in
/// milliseconds; only a hung file system or `Match exec` reaches this.
const LOCAL_TIMEOUT: Duration = Duration::from_secs(10);

/// Why ssh refused a host's key, as far as a person can act on it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The host is listed nowhere: the person may trust the key it showed.
    New(Box<OfferedKey>),
    /// The host is listed with a key of its own, and showed another.
    Changed,
    /// Anything else, such as a revoked key, or files this can't check or
    /// wouldn't write to. Never offered for trust.
    Unverified,
}

/// The one key ssh saw at a host listed nowhere, and where it goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfferedKey {
    line: KeyLine,
    fingerprint: String,
    settings: Settings,
    keys: HostKeys,
}

/// A plain `known_hosts` line, as ssh writes one: `name type base64`.
#[derive(Clone, Debug, PartialEq, Eq)]
struct KeyLine {
    name: String,
    kind: String,
    key: String,
}

/// The programs and the home folder host keys are read and written with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct HostKeys {
    pub(super) ssh: OsString,
    pub(super) ssh_keygen: OsString,
    pub(super) home: PathBuf,
}

/// What `ssh -G` says of a host whose key may be offered: any other
/// setup makes [`Settings::read`] give none.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Settings {
    /// `~/.ssh/known_hosts` and `known_hosts2`: the person's own.
    user_files: [PathBuf; 2],
    system_files: Vec<PathBuf>,
    hash_names: bool,
}

/// How a name is listed in `known_hosts` files.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Listed {
    /// With the key asked about, plainly.
    same_key: bool,
    /// With another key of its own.
    other_key: bool,
    /// On a line with a marker: `@revoked` or `@cert-authority`.
    marked: bool,
}

impl HostKeys {
    /// The `ssh` and `ssh-keygen` on `PATH`; none without a home folder.
    pub(super) fn of_this_user() -> Option<Self> {
        Some(Self {
            ssh: "ssh".into(),
            ssh_keygen: "ssh-keygen".into(),
            home: rho_other_agents::paths::home_dir()?,
        })
    }

    /// Why ssh, checking strictly, refused the key of `host`.
    pub(super) async fn examine(&self, host: &str) -> Refused {
        match self.offered(host).await {
            Ok(refused) => refused,
            Err(why) => {
                tracing::warn!(target: "rho_coding_agent::app::machines_cli::host_key", %host, %why, "could not check the ssh host key");
                Refused::Unverified
            }
        }
    }

    async fn offered(&self, host: &str) -> Result<Refused, String> {
        let settings = Settings::read(&settings_of(&self.ssh, host).await?, &self.home)?;
        let folder = tempfile::tempdir().map_err(|error| error.to_string())?;
        if let Some(line) = self.read_key(host, folder.path(), Some(&settings)).await? {
            let listed = self.listed(&line, &settings).await?;
            return Ok(if listed == Listed::default() {
                Refused::New(Box::new(OfferedKey {
                    fingerprint: line.fingerprint()?,
                    line,
                    settings,
                    keys: self.clone(),
                }))
            } else {
                listed.refusal()
            });
        }
        // One of the files refuses the key. Which key it is, and the name
        // it is listed by, only tells what to say.
        let line = self
            .read_key(host, folder.path(), None)
            .await?
            .ok_or("ssh reached no host key")?;
        Ok(self.listed(&line, &settings).await?.refusal())
    }

    /// The line ssh writes for the key `host` shows, when none of the
    /// files of `checked` refuses or already has it; with none, whatever
    /// the key. The files under `folder` are this module's own.
    async fn read_key(
        &self,
        host: &str,
        folder: &Path,
        checked: Option<&Settings>,
    ) -> Result<Option<KeyLine>, String> {
        let (written, empty) = match checked {
            Some(_) => (folder.join("new"), None),
            None => (folder.join("any"), Some(folder.join("none"))),
        };
        let mut files = vec![written.as_path()];
        files.extend(
            checked
                .iter()
                .flat_map(|settings| settings.user_files.iter().map(PathBuf::as_path)),
        );
        let mut command = ssh::batch(&self.ssh);
        command
            .arg("-o")
            .arg(format!("UserKnownHostsFile={}", quoted(&files)?));
        if let Some(empty) = &empty {
            fs::write(empty, "").map_err(|error| error.to_string())?;
            command
                .arg("-o")
                .arg(format!("GlobalKnownHostsFile={}", quoted(&[empty])?));
        }
        for option in [
            "StrictHostKeyChecking=accept-new",
            // The plain name, for `ssh-keygen -F`, and only the name.
            "HashKnownHosts=no",
            "CheckHostIP=no",
            // Ends once the key is read: signs in with nothing, and shares
            // no connection that is already open.
            "PreferredAuthentications=none",
            "ControlMaster=no",
            "ControlPath=none",
            "ClearAllForwardings=yes",
            "ForwardAgent=no",
            "PermitLocalCommand=no",
        ] {
            command.args(["-o", option]);
        }
        command.args(["--", host, "exit"]);
        // It always fails, unless the host asks for no sign-in at all: only
        // what ssh wrote counts.
        run(command, READ_KEY_TIMEOUT).await?;
        match fs::read_to_string(&written) {
            Ok(text) => KeyLine::only(&text).map(Some),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }

    /// How the name on `line` is listed in every file of `settings`.
    async fn listed(&self, line: &KeyLine, settings: &Settings) -> Result<Listed, String> {
        let mut listed = Listed::default();
        for file in settings.user_files.iter().chain(&settings.system_files) {
            match fs::metadata(file) {
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(format!("{}: {error}", file.display())),
            }
            let mut command = ssh::without_prompts(&self.ssh_keygen);
            command.args(["-F", &line.name, "-f"]).arg(file);
            let output = run(command, LOCAL_TIMEOUT).await?;
            let found = String::from_utf8(output.stdout).map_err(|error| error.to_string())?;
            match output.status.code() {
                Some(0) if !found.trim().is_empty() => listed.add(&found, line),
                Some(1) if found.trim().is_empty() => {}
                _ => return Err(format!("ssh-keygen could not read {}", file.display())),
            }
        }
        Ok(listed)
    }
}

impl OfferedKey {
    /// `SHA256:…`, as ssh shows it.
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// Appends the key to the person's `known_hosts`, after checking again
    /// that the host is still listed nowhere.
    pub async fn trust(&self) -> Result<(), String> {
        let path = &self.settings.user_files[0];
        let failed = |error: io::Error| format!("could not write {}: {error}", path.display());
        // Held until the line is in, so two of this add it once.
        let mut known_hosts = open(path).map_err(failed)?;
        let listed = self.keys.listed(&self.line, &self.settings).await?;
        let only_this = Listed {
            same_key: true,
            ..Listed::default()
        };
        if listed == only_this {
            return Ok(());
        }
        if listed != Listed::default() {
            return Err("its host key is listed differently by now".to_owned());
        }
        let name = if self.settings.hash_names {
            hashed(&self.line.name).map_err(failed)?
        } else {
            self.line.name.clone()
        };
        append(
            &mut known_hosts.0,
            &format!("{name} {} {}", self.line.kind, self.line.key),
        )
        .map_err(failed)
    }
}

impl KeyLine {
    /// The one line of `text`, as ssh writes it for a new host.
    fn only(text: &str) -> Result<Self, String> {
        let mut lines = text.lines();
        let (Some(line), None) = (lines.next(), lines.next()) else {
            return Err("ssh wrote more than one host key".to_owned());
        };
        let mut fields = line.split(' ');
        let (Some(name), Some(kind), Some(key), None) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            return Err("ssh wrote no plain host key".to_owned());
        };
        // One host's own name: no pattern, list, marker, hash or option.
        let plain = |c: char| c.is_ascii_alphanumeric() || "._-:[]%".contains(c);
        if name.is_empty() || name.starts_with('-') || !name.chars().all(plain) {
            return Err("ssh wrote a host key under a name that is not plain".to_owned());
        }
        Ok(Self {
            name: name.to_owned(),
            kind: kind.to_owned(),
            key: key.to_owned(),
        })
    }

    fn fingerprint(&self) -> Result<String, String> {
        let key = base64::engine::general_purpose::STANDARD
            .decode(&self.key)
            .map_err(|error| error.to_string())?;
        let digest = base64::engine::general_purpose::STANDARD_NO_PAD.encode(Sha256::digest(key));
        Ok(format!("SHA256:{digest}"))
    }
}

impl Settings {
    /// What `ssh -G` printed, for a person whose files are the default
    /// ones under `home` and who left asking about new hosts to ssh.
    fn read(printed: &str, home: &Path) -> Result<Self, String> {
        let value = |name| setting(printed, name);
        if matches!(value("stricthostkeychecking"), Some("yes" | "true")) {
            return Err("StrictHostKeyChecking is yes".to_owned());
        }
        if value("knownhostscommand").is_some_and(|command| command != "none") {
            return Err("KnownHostsCommand is set".to_owned());
        }
        let user_files = ["known_hosts", "known_hosts2"].map(|name| home.join(".ssh").join(name));
        let slashes = |text: &str| {
            if cfg!(windows) {
                text.replace('\\', "/")
            } else {
                text.to_owned()
            }
        };
        let spelled = |under: &str| format!("{under}/.ssh/known_hosts {under}/.ssh/known_hosts2");
        let set = slashes(value("userknownhostsfile").unwrap_or_default());
        if set != spelled(&slashes(&home.to_string_lossy())) && set != spelled("~") {
            return Err("UserKnownHostsFile is not the default".to_owned());
        }
        let program_data = std::env::var("ProgramData").unwrap_or_default();
        let system_files = value("globalknownhostsfile")
            .ok_or("ssh -G named no GlobalKnownHostsFile")?
            .split_whitespace()
            .filter(|file| *file != "none")
            .map(|file| PathBuf::from(file.replace("__PROGRAMDATA__", &program_data)))
            .collect::<Vec<_>>();
        // As a path with a space in it, which this can't tell apart.
        if !system_files.iter().all(|file| file.is_absolute()) {
            return Err("GlobalKnownHostsFile has a path this can't read".to_owned());
        }
        Ok(Self {
            user_files,
            system_files,
            hash_names: matches!(value("hashknownhosts"), Some("yes" | "true")),
        })
    }
}

impl Listed {
    /// Adds what `ssh-keygen -F` found, against the key on `line`.
    fn add(&mut self, found: &str, line: &KeyLine) {
        for entry in found.lines().filter(|entry| !entry.starts_with('#')) {
            let mut fields = entry.split_whitespace();
            let names = fields.next().unwrap_or_default();
            if names.starts_with('@') {
                self.marked = true;
            } else if (fields.next(), fields.next())
                == (Some(line.kind.as_str()), Some(line.key.as_str()))
            {
                self.same_key = true;
            } else {
                self.other_key = true;
            }
        }
    }

    /// What to say of a listed host ssh refused.
    fn refusal(self) -> Refused {
        if self.other_key && !self.same_key {
            Refused::Changed
        } else {
            Refused::Unverified
        }
    }
}

/// `ssh -G`: the settings the program `ssh` would use for `host`.
pub(super) async fn settings_of(ssh: &OsStr, host: &str) -> Result<String, String> {
    let mut command = ssh::without_prompts(ssh);
    command.args(["-G", "--", host]);
    let output = run(command, LOCAL_TIMEOUT).await?;
    if !output.status.success() {
        return Err("ssh -G failed".to_owned());
    }
    String::from_utf8(output.stdout).map_err(|error| error.to_string())
}

/// The value of `name` among the settings [`settings_of`] `printed`.
pub(super) fn setting<'a>(printed: &'a str, name: &str) -> Option<&'a str> {
    printed.lines().find_map(|line| {
        let (key, value) = line.split_once(' ')?;
        key.eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

/// Runs `command` for at most `limit`.
async fn run(mut command: tokio::process::Command, limit: Duration) -> Result<Output, String> {
    tokio::time::timeout(limit, command.output())
        .await
        .map_err(|_| format!("no answer within {limit:?}"))?
        .map_err(|error| error.to_string())
}

/// `files` as the value of an ssh option that takes several.
fn quoted(files: &[&Path]) -> Result<String, String> {
    let quoted = files
        .iter()
        .map(|file| {
            let file = file.to_str().filter(|file| !file.contains(['"', '\n']))?;
            let file = if cfg!(windows) {
                file.replace('\\', "/")
            } else {
                file.to_owned()
            };
            Some(format!("\"{}\"", file.replace('%', "%%")))
        })
        .collect::<Option<Vec<_>>>()
        .ok_or("a known_hosts path ssh can't be given")?;
    Ok(quoted.join(" "))
}

/// Opens the `known_hosts` file at `path` to append to, creating it and its
/// folder as ssh does; not through a link, which may lead to a file that
/// isn't only this person's.
fn open(path: &Path) -> io::Result<Locked> {
    let folder = path
        .parent()
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut create = fs::DirBuilder::new();
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
        create.mode(0o700);
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
        };
        // Others may read it meanwhile, as `ssh-keygen` does, not write.
        options
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    match create.create(folder) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
        _ => {}
    }
    if !fs::symlink_metadata(folder)?.is_dir() {
        return Err(io::Error::other("its folder is a link"));
    }
    let file = options.create(true).read(true).append(true).open(path)?;
    if !fs::symlink_metadata(path)?.is_file() || !file.metadata()?.is_file() {
        return Err(io::Error::other("it is not a plain file"));
    }
    #[cfg(unix)]
    fs2::FileExt::try_lock_exclusive(&file)?;
    Ok(Locked(file))
}

/// The open `known_hosts`, which no other of these writes meanwhile.
struct Locked(File);

/// Closing alone would leave the lock to a child this process is just
/// starting, which shares the open file until it runs its own program.
#[cfg(unix)]
impl Drop for Locked {
    fn drop(&mut self) {
        let _ = fs2::FileExt::unlock(&self.0);
    }
}

/// Adds `line` in one write, after ending a last line that has no end.
fn append(file: &mut File, line: &str) -> io::Result<()> {
    let mut last = *b"\n";
    if file.metadata()?.len() > 0 {
        file.seek(SeekFrom::End(-1))?;
        file.read_exact(&mut last)?;
    }
    let end = if last == *b"\n" { "" } else { "\n" };
    file.write_all(format!("{end}{line}\n").as_bytes())
}

/// `name` as `HashKnownHosts` keeps it: `|1|salt|HMAC-SHA1(salt, name)`.
fn hashed(name: &str) -> io::Result<String> {
    use ring::{
        hmac,
        rand::{SecureRandom as _, SystemRandom},
    };

    let algorithm = hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY;
    let mut salt = vec![0; algorithm.digest_algorithm().output_len()];
    SystemRandom::new()
        .fill(&mut salt)
        .map_err(|_| io::Error::other("no random salt"))?;
    let tag = hmac::sign(&hmac::Key::new(algorithm, &salt), name.as_bytes());
    let base64 = base64::engine::general_purpose::STANDARD;
    Ok(format!(
        "|1|{}|{}",
        base64.encode(&salt),
        base64.encode(tag.as_ref())
    ))
}

#[cfg(all(test, unix))]
#[path = "host_key_tests.rs"]
mod tests;

#[cfg(all(test, windows))]
#[path = "host_key_windows_tests.rs"]
mod windows_tests;
