//! What a command gets on Windows, where there is no `bash` in the sandbox:
//! PowerShell and Git, with checkouts whose Git data is put there from outside.

use std::{
    fs::{self, File},
    io,
    os::windows::{io::AsRawHandle, process::CommandExt},
    path::{Component, Path, PathBuf, Prefix},
    process::Command,
};

use base64::Engine;
use mxc_sdk::v1::{
    configs::ProcessContainerConfig, ContainerRequest, Containment, FilesystemPolicy, UiPolicy,
};
use windows_sys::Win32::System::{
    Console::{SetStdHandle, STD_INPUT_HANDLE},
    Threading::CREATE_NO_WINDOW,
};

use super::{helper::say, Project, Request};

/// What Windows' `CreateProcess` takes, with the zero at its end.
const MAX_COMMAND_LINE: usize = 32_767;

/// What Windows itself sets. All else of the environment stays out.
pub(super) const KNOWN: [&str; 13] = [
    "SystemRoot",
    "SystemDrive",
    "windir",
    "ComSpec",
    "PATHEXT",
    "OS",
    "PROCESSOR_ARCHITECTURE",
    "NUMBER_OF_PROCESSORS",
    "ProgramFiles",
    "ProgramFiles(x86)",
    "ProgramData",
    "CommonProgramFiles",
    "LOCALAPPDATA",
];

/// What the command may see: Git, the projects' objects and its own folder,
/// and what Windows shows every sandbox, which is its own programs. That also
/// has the user's part of the registry, with the environment variables saved
/// for the account (microsoft/mxc#1670). `docs/bot.md` warns of it.
///
/// CI can't try this: Windows Server has no such sandbox, so there it only
/// refuses. A change needs the tests run on Windows 11.
pub(super) fn policy(request: &Request, scratch: &Path) -> Result<ContainerRequest, String> {
    let git = git()?;
    let mut filesystem = FilesystemPolicy::default();
    filesystem.readonly_paths.push(text(&git)?);
    filesystem.readwrite_paths.push(text(scratch)?);
    let mut names = Vec::new();
    let mut checkouts = String::new();
    for project in &request.projects {
        let shown = plain(&project.folder);
        let mut name = shown
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        // As Windows compares them, also with those that failed.
        while names.contains(&name.to_lowercase()) {
            name += "-2";
        }
        names.push(name.to_lowercase());
        match prepare(project, &scratch.join(&name)) {
            Ok(objects) => {
                filesystem.readonly_paths.push(text(&objects)?);
                checkouts += &format!("CheckOut {} {}\n", quoted(&name), quoted(&text(&shown)?));
            }
            Err(why) => say(format_args!(
                "{} is not here, as it could not be checked out. {why}",
                shown.display()
            )),
        }
    }
    let known = KNOWN.map(|name| Some((name.to_owned(), std::env::var(name).ok()?)));
    let mut environment: Vec<_> = known.into_iter().flatten().collect();
    let windows = std::env::var("SystemRoot").map_err(|error| error.to_string())?;
    let shell = format!(r"{windows}\System32\WindowsPowerShell\v1.0");
    let scratch = text(scratch)?;
    environment.extend([
        (
            "PATH".into(),
            format!(r"{windows}\System32;{windows};{shell};{}\cmd", text(&git)?),
        ),
        ("PSModulePath".into(), format!(r"{shell}\Modules")),
        ("TEMP".into(), scratch.clone()),
        ("TMP".into(), scratch.clone()),
        // The machine's own settings for Git can ask for LFS files, which are
        // not here, or for other line ends.
        ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
    ]);
    let script = include_str!("checkout.ps1").replace("<checkouts>", &checkouts)
        + &crate::powershell::wrapped_command(&request.command);
    let script = base64::engine::general_purpose::STANDARD.encode(script);
    // Not with `-EncodedCommand`, which has PowerShell print errors as XML.
    let command = format!(
        r#""{shell}\powershell.exe" -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command ". ([scriptblock]::Create([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{script}'))))""#
    );
    if command.len() >= MAX_COMMAND_LINE {
        return Err(format!(
            "the command is too long: encoded and with the checkouts it takes {} characters, and Windows allows {MAX_COMMAND_LINE}",
            command.len()
        ));
    }
    let mut policy = ContainerRequest::new(command);
    policy.containment = Containment::ProcessContainer(ProcessContainerConfig::default());
    // PowerShell doesn't start without. The clipboard stays closed.
    policy.ui = Some(UiPolicy {
        disable: false,
        ..UiPolicy::default()
    });
    policy.environment = Some(environment);
    policy.filesystem = Some(filesystem);
    policy.working_directory = Some(scratch);
    Ok(policy)
}

/// Makes `to` a repository with the project's branches, whose objects stay
/// where they are, and returns their folder. Runs no Git, which would follow
/// the project's settings. As `checkout.sh` does it.
pub(super) fn prepare(project: &Project, to: &Path) -> Result<PathBuf, String> {
    let folder = plain(&project.folder);
    // A network drive has resolved to its `\\server\share` here.
    let has_letter = |first: Component| matches!(first, Component::Prefix(drive) if matches!(drive.kind(), Prefix::Disk(_)));
    if folder.file_name().is_none() || !folder.components().next().is_some_and(has_letter) {
        return Err(
            "It has to be in a folder of a drive with a letter, and not on a network.".into(),
        );
    }
    let data = folder.join(".git");
    let has = |name: &str| project.data.iter().any(|path| path.ends_with(name));
    if !has("HEAD") || !has("objects") {
        return Err("Its Git data is elsewhere, as for a linked worktree or a submodule, or has links in it.".into());
    } else if data.join("objects/info/alternates").exists() {
        return Err("It takes objects from another repository.".into());
    } else if !data.join("refs/heads").is_dir() {
        return Err("It keeps its branches in the reftable format.".into());
    }
    let git = to.join(".git");
    let objects = data.join("objects");
    let fill = || {
        fs::create_dir_all(git.join("objects/info"))?;
        let from = objects.to_string_lossy().replace('\\', "/");
        fs::write(git.join("objects/info/alternates"), from + "\n")?;
        fs::write(git.join("config"), "[core]\n\trepositoryformatversion = 0\n\tbare = false\n\tfilemode = false\n\tsymlinks = false\n\tignorecase = true\n\tlongpaths = true\n")?;
        // `packed-refs` after `refs`, as Git moves branches from there to it.
        for name in ["HEAD", "shallow", "refs", "packed-refs"] {
            if has(name) {
                copy(&data.join(name), &git.join(name))?;
            }
        }
        Ok(())
    };
    fill().map_err(|error: io::Error| {
        // Rather than a part of it, which would look like all.
        let _ = fs::remove_dir_all(to);
        error.to_string()
    })?;
    Ok(objects)
}

/// Copies files and folders, and leaves out links, which could lead anywhere.
fn copy(from: &Path, to: &Path) -> io::Result<()> {
    let kind = from.symlink_metadata()?.file_type();
    if kind.is_file() {
        fs::copy(from, to)?;
    } else if kind.is_dir() {
        fs::create_dir_all(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy(&entry.path(), &to.join(entry.file_name()))?;
        }
    }
    Ok(())
}

/// The folder of Git for Windows, wherever the machine has it.
fn git() -> Result<PathBuf, String> {
    let mut git = Command::new("git");
    git.arg("--exec-path").creation_flags(CREATE_NO_WINDOW);
    let said = git.output().ok().filter(|said| said.status.success());
    let core = said.map(|said| String::from_utf8_lossy(&said.stdout).trim().to_owned());
    // Such as `C:/Program Files/Git/mingw64/libexec/git-core`.
    let folder = core.and_then(|core| Path::new(&core).ancestors().nth(3)?.canonicalize().ok());
    let folder = folder.map(|folder| plain(&folder));
    folder
        .filter(|folder| folder.join(r"cmd\git.exe").is_file())
        .ok_or_else(|| "It needs Git for Windows".into())
}

/// Without the `\\?\` of a resolved path, which Git and the sandbox don't take.
pub(super) fn plain(path: &Path) -> PathBuf {
    let shown = path.to_string_lossy();
    match shown.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest.into(),
        _ => path.into(),
    }
}

fn text(path: &Path) -> Result<String, String> {
    let text = path.to_str().map(str::to_owned);
    text.ok_or_else(|| format!("{} is not Unicode", path.display()))
}

/// `text` as PowerShell takes it literally. A typographic quote ends it too.
pub(super) fn quoted(text: &str) -> String {
    let mut quoted = String::from("'");
    for letter in text.chars() {
        if matches!(letter, '\'' | '\u{2018}'..='\u{201b}') {
            quoted.push(letter);
        }
        quoted.push(letter);
    }
    quoted + "'"
}

/// Gives the command an empty input instead of this process's, whose end is
/// that of Rho, and returns that. MXC lets it have no other open files.
pub(super) fn keep_from_command() -> io::Result<File> {
    use std::os::windows::io::AsHandle;
    let input = io::stdin().as_handle().try_clone_to_owned()?;
    let nothing = File::open("NUL")?;
    // SAFETY: the file is open, and stays so as it is forgotten below.
    if unsafe { SetStdHandle(STD_INPUT_HANDLE, nothing.as_raw_handle()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    std::mem::forget(nothing);
    Ok(input.into())
}
