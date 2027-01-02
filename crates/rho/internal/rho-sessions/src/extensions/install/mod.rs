//! A review is stateless. Re-resolve the source on confirmation and bind the
//! decision to the exact tree, location and prior approval, not a moving ref.
mod commit;
mod tree;
mod update;

use super::{
    inventory::{self, Root, Roots, Scope},
    management,
    source::{self, Package, Resolved},
    Definition,
};
use anyhow::{bail, ensure, Context, Result};
use rho_protocol::{
    ExtensionAction, ExtensionInstall, ExtensionOrigin, ExtensionReview, ExtensionsApplyParams,
    ExtensionsListResponse, ExtensionsPrepareParams, ExtensionsPrepareResponse,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs, io::ErrorKind, path::Path};
use tree::Layout;
use update::Update;

const UPDATING: &str = ".rho-update-";
const STAGED: &str = "package";
const PREVIOUS: &str = "previous";

// Publishing moves STAGED out in one rename. A leftover backup alone
// means only cleanup was interrupted, not the update itself.
pub(super) fn interrupted_backup(dir: &Path) -> Option<std::path::PathBuf> {
    if !dir.file_name()?.to_str()?.starts_with(UPDATING) {
        return None;
    }
    let backup = dir.join(PREVIOUS);
    (backup.exists() && dir.join(STAGED).exists()).then_some(backup)
}

const STALE: &str = "the extension changed during review; review it again";

#[derive(PartialEq, Eq, Serialize, Deserialize)]
struct Receipt {
    install: ExtensionInstall,
    layout: Layout,
    version: String,
    digest: String,
    script_digest: [u8; 32],
}

fn receipt(path: &Path) -> Result<Option<Receipt>> {
    if !path.try_exists()? {
        return Ok(None);
    }
    let mut record: Receipt = serde_json::from_str(&inventory::read_text(path, "receipt")?)?;
    if Path::new(&record.install.source).is_absolute() {
        record.install.source =
            rho_other_agents::paths::without_verbatim_prefix(record.install.source.into())
                .to_string_lossy()
                .into_owned();
    }
    Ok(Some(record))
}

pub(super) fn recorded_source(path: &Path, digest: Option<[u8; 32]>) -> Option<ExtensionInstall> {
    let mut record = receipt(path).ok().flatten()?;
    record.install.script_changed = digest.is_some_and(|read| record.script_digest != read);
    Some(record.install)
}

pub fn prepare(params: ExtensionsPrepareParams) -> Result<ExtensionsPrepareResponse> {
    resolve(&params, /*confirmation*/ None)
}

pub fn apply_install(params: ExtensionsApplyParams) -> Result<ExtensionsListResponse> {
    match resolve(&params.request, Some(&params.revision))? {
        ExtensionsPrepareResponse::Review { .. } => {
            management::list(params.request.workspace.as_deref())
        }
        _ => bail!("choose an extension from the repository first"),
    }
}

fn resolve(
    request: &ExtensionsPrepareParams,
    confirmation: Option<&str>,
) -> Result<ExtensionsPrepareResponse> {
    let workspace = management::workspace_dir(request.workspace.as_deref())?;
    let roots = Roots::new(&rho_other_agents::paths::rho_dir()?, workspace)?;
    let (scope, name, package) = match &request.action {
        ExtensionAction::Add {
            source,
            path,
            git_ref,
            origin,
        } => {
            let scope = match origin {
                ExtensionOrigin::User => Scope::User,
                ExtensionOrigin::Project => Scope::Project,
                _ => bail!("unsupported extension location"),
            };
            match source::resolve(workspace, source, path.as_deref(), git_ref.as_deref())? {
                Resolved::Select(names) => return Ok(ExtensionsPrepareResponse::Select { names }),
                Resolved::Package(package) => (scope, package.name.clone(), Some(package)),
            }
        }
        ExtensionAction::Remove { id } | ExtensionAction::Update { id } => {
            let (prefix, name) = id
                .split_once('/')
                .context("expected an extension ID like user/<name> or project/<name>")?;
            let scope = match prefix {
                "user" => Scope::User,
                "project" => Scope::Project,
                "built-in" => {
                    bail!(
                        "{name} comes with Rho and updates with it; you can only turn it on or off"
                    )
                }
                _ => bail!("unsupported extension location"),
            };
            (scope, name.to_owned(), None)
        }
        _ => bail!("unsupported extension action"),
    };
    ensure!(source::valid_name(&name), "expected a plain extension name");
    let root = roots.for_scope(scope)?;
    let id = format!("{}/{name}", scope.prefix());
    checked_parent(root)?;
    let action = match package {
        Some(package) => Action::Add(package),
        None if matches!(request.action, ExtensionAction::Update { .. }) => {
            let installed = managed(root, &name, "update")?;
            let path = installed.layout.destination(&root.dir, &name);
            let previous = match verify_copy(&path, &installed, &path, "update") {
                Ok(previous) => previous,
                Err(_) if confirmation.is_none() => {
                    return Ok(ExtensionsPrepareResponse::Edited { id, path })
                }
                Err(error) => return Err(error),
            };
            Action::Update(Box::new(Update::resolve(root, &name, installed, previous)?))
        }
        None => Action::Remove,
    };
    let grant = root.grant(&name);
    let _lock = confirmation
        .map(|_| crate::edit_lock::acquire_edit_lock(&grant))
        .transpose()?;
    let (record, definition) = action.inspect(root, &name)?;
    let previous = if let Action::Update(update) = &action {
        update.check_current(root, &name)?;
        if record.digest == update.installed.digest {
            ensure!(confirmation.is_none(), "{STALE}");
            return Ok(ExtensionsPrepareResponse::Unchanged { id });
        }
        Some(&update.installed)
    } else {
        None
    };
    let destination = record.layout.destination(&root.dir, &name);
    if !matches!(action, Action::Remove) {
        check_approved_links(roots.for_scope(Scope::User)?, &destination)?;
    }
    let settings = root.settings(&name);
    let kept = (matches!(action, Action::Remove) && settings.try_exists()?).then_some(settings);
    let grant_bytes = match fs::read(&grant) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    let revision = hex::encode(Sha256::digest(serde_json::to_vec(&(
        request,
        &record,
        &destination,
        &kept,
        previous,
        grant_bytes.as_deref().map(Sha256::digest).as_deref(),
    ))?));
    if let Some(approved) = confirmation {
        ensure!(revision == approved, "{STALE}");
        action.commit(root, &name, &record, &destination, grant_bytes.as_deref())?;
    }
    let comparison = match action {
        Action::Update(update) => Some(update.comparison(root, grant_bytes.as_deref(), &record)),
        Action::Add(_) | Action::Remove => None,
    };
    let mut preview = ExtensionReview::new(
        id,
        destination,
        record.install,
        management::wire_definition(definition),
        revision,
    );
    preview.settings_path = kept;
    preview.update = comparison;
    Ok(ExtensionsPrepareResponse::Review {
        preview: Box::new(preview),
    })
}

fn checked_parent(root: &Root) -> Result<&Path> {
    // In a project both .rho and extensions can be supplied by a checkout.
    let parent = root
        .dir
        .parent()
        .context("expected an absolute workspace directory")?;
    for dir in [parent, &root.dir] {
        ensure!(
            !dir.is_symlink(),
            "expected a file or folder without symlinks: {dir:?}"
        );
    }
    Ok(parent)
}

enum Action {
    Add(Package),
    Update(Box<Update>),
    Remove,
}

impl Package {
    fn layout(&self) -> Layout {
        if self.path.is_dir() {
            Layout::Folder
        } else {
            Layout::File
        }
    }
}

impl Action {
    fn inspect(&self, root: &Root, name: &str) -> Result<(Receipt, Definition)> {
        let package = match self {
            Self::Add(package) => {
                ensure_vacant(root, name)?;
                package
            }
            Self::Update(update) => &update.package,
            Self::Remove => {
                let record = managed(root, name, "remove")?;
                let path = record.layout.destination(&root.dir, name);
                let definition = verify_copy(&path, &record, &path, "remove")?;
                return Ok((record, definition));
            }
        };
        let layout = package.layout();
        let (digest, script_digest, definition) = tree::inspect(&package.path, layout)?;
        let record = Receipt {
            install: package.install.clone(),
            layout,
            version: definition.version.clone(),
            digest,
            script_digest,
        };
        Ok((record, definition))
    }
}

fn managed(root: &Root, name: &str, verb: &str) -> Result<Receipt> {
    receipt(&root.receipt(name))?.with_context(|| {
        let folder = root.dir.join(name);
        let path = if folder.exists() {
            folder
        } else {
            Layout::File.destination(&root.dir, name)
        };
        format!("Rho didn't add {path:?}; {verb} it yourself")
    })
}

// A dangling user link can point into the new package, even in a project.
// It has its own approval; revoking only the destination would revive it.
fn check_approved_links(user: &Root, destination: &Path) -> Result<()> {
    if !user.dir.try_exists()? {
        return Ok(());
    }
    for item in fs::read_dir(&user.dir)? {
        let path = item?.path();
        let script = path.join("extension.star");
        let link = if path.is_symlink() {
            &path
        } else if script.is_symlink() {
            &script
        } else {
            continue;
        };
        let target = link.canonicalize();
        if target.as_ref().is_ok_and(|p| !p.starts_with(destination)) {
            continue;
        }
        for name in [path.file_name(), path.file_stem()]
            .into_iter()
            .flatten()
            .filter_map(|n| n.to_str())
        {
            if user.grant(name).is_file() {
                ensure!(target.is_ok(), "turn off or remove the broken extension link at {path:?} before adding extensions");
                bail!(
                    "turn off or remove the extension link at {path:?} before updating its target"
                );
            }
        }
    }
    Ok(())
}

fn ensure_vacant(root: &Root, name: &str) -> Result<()> {
    for path in [
        Layout::File.destination(&root.dir, name),
        root.dir.join(name),
    ] {
        ensure!(
            !path.try_exists()? && !path.is_symlink(),
            "an extension already exists at {path:?}; Rho won't replace it"
        );
    }
    Ok(())
}

fn verify_copy(path: &Path, record: &Receipt, installed: &Path, verb: &str) -> Result<Definition> {
    match tree::inspect(path, record.layout) {
        Ok((digest, _, definition)) if digest == record.digest => Ok(definition),
        _ => bail!("the copy at {installed:?} has changed; Rho won't {verb} it"),
    }
}
