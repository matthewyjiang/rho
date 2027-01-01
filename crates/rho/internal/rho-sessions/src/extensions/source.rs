//! Resolve explicit sources without executing extension code. A checkout lives
//! only until the caller has inspected or staged the selected package.

use std::{
    collections::BTreeMap,
    fs,
    path::{Component, Path, PathBuf},
};

use anyhow::{bail, ensure, Context, Result};
use rho_protocol::ExtensionInstall;

use crate::git_source::{self, Checkout, GitPrompts};

mod repository;

pub(super) fn valid_name(value: &str) -> bool {
    !(value.is_empty()
        || matches!(value, "." | "..")
        || value.eq_ignore_ascii_case(".git")
        || value.contains(['/', '\\', ':'])
        || value.chars().any(char::is_control)
        || cfg!(windows) && value.ends_with(['.', ' ']))
}

pub(super) enum Resolved {
    Select(Vec<String>),
    Package(Package),
}

pub(super) struct Package {
    pub(super) name: String,
    pub(super) path: PathBuf,
    pub(super) install: ExtensionInstall,
    _checkout: Option<Box<Checkout>>,
}

pub(super) fn resolve(
    workspace: Option<&Path>,
    source: &str,
    path: Option<&str>,
    git_ref: Option<&str>,
) -> Result<Resolved> {
    let local = Path::new(source);
    if local.is_absolute() || local.starts_with(".") || local.starts_with("..") {
        ensure!(
            path.is_none() && git_ref.is_none(),
            "--path and --ref need a Git repository"
        );
        let base = if local.is_absolute() {
            PathBuf::new()
        } else {
            workspace
                .filter(|p| p.is_absolute())
                .context("relative extension paths need a workspace")?
                .canonicalize()?
        };
        let path = without_links(base, local)?;
        let name = package_name(&path)?
            .context("expected a .star file or a folder with extension.star")?;
        let source = path
            .to_str()
            .context("extension paths must be valid UTF-8")?
            .to_owned();
        return Ok(Resolved::Package(Package {
            name,
            path,
            install: ExtensionInstall::new(
                source, /*path*/ None, /*git_ref*/ None, /*commit*/ None,
            ),
            _checkout: None,
        }));
    }

    let (url, selector) = repository::parse(source, path, git_ref)?;
    let checkout = git_source::fetch(&url, git_ref, GitPrompts::Never)?;
    // An explicit path can name a nested package, but discovery never recurses.
    let (parent, wanted) = match selector {
        Some(path) => path
            .rsplit_once('/')
            .map_or(("", Some(path)), |(dir, name)| (dir, Some(name))),
        None => ("", None),
    };
    let directory = without_links(checkout.repo.clone(), Path::new(parent))?;
    let mut packages = BTreeMap::new();
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        let Some(name) = package_name(&path)? else {
            continue;
        };
        if wanted.is_some_and(|value| {
            value != name && path.file_name().and_then(|n| n.to_str()) != Some(value)
        }) {
            continue;
        }
        ensure!(
            packages.insert(name.clone(), path).is_none(),
            "more than one extension named {name} in the repository"
        );
    }
    let Some(wanted) = wanted else {
        ensure!(
            !packages.is_empty(),
            "no extensions at the top of this repository"
        );
        return Ok(Resolved::Select(packages.into_keys().collect()));
    };
    // A logical name returned by Select takes priority over a filename.
    let Some((name, path)) = packages
        .remove_entry(wanted)
        .or_else(|| packages.pop_first())
    else {
        bail!("no extension at {wanted} in this repository")
    };
    let relative = path
        .strip_prefix(&checkout.repo)?
        .to_str()
        .context("extension paths must be valid UTF-8")?
        .replace('\\', "/");
    let install = ExtensionInstall::new(
        url,
        Some(relative),
        git_ref.map(str::to_owned),
        Some(checkout.commit.clone()),
    );
    Ok(Resolved::Package(Package {
        name,
        path,
        install,
        _checkout: Some(Box::new(checkout)),
    }))
}

// Check components in order, including those before a local `..`. Canonicalizing
// first would silently turn a symlink into an apparently regular package.
fn without_links(mut base: PathBuf, path: &Path) -> Result<PathBuf> {
    for part in path.components() {
        match part {
            Component::CurDir => (),
            Component::ParentDir => {
                base.pop();
            }
            Component::Prefix(_) | Component::RootDir => base.push(part),
            Component::Normal(_) => {
                base.push(part);
                let metadata = fs::symlink_metadata(&base)
                    .with_context(|| format!("could not read {}", base.display()))?;
                ensure!(
                    !metadata.is_symlink(),
                    "extension sources cannot use symlinks: {}",
                    base.display()
                );
            }
        }
    }
    Ok(base)
}

fn package_name(path: &Path) -> Result<Option<String>> {
    let kind = fs::symlink_metadata(path)?.file_type();
    let name = if kind.is_dir() {
        match fs::symlink_metadata(path.join("extension.star")) {
            Ok(entry) if entry.is_file() => path.file_name(),
            Ok(_) => None,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        }
    } else if kind.is_file() && path.extension().is_some_and(|ext| ext == "star") {
        path.file_stem()
    } else {
        None
    };
    Ok(name
        .and_then(|n| n.to_str())
        .filter(|n| valid_name(n))
        .map(str::to_owned))
}

#[cfg(test)]
#[path = "source/source_tests.rs"]
mod tests;
