//! A review is stateless. Re-resolve the source on confirmation and bind the
//! decision to the exact tree, location and prior approval, not a moving ref.
mod tree;

use super::{
    inventory::{self, Root, Roots, Scope},
    management,
    source::{self, Package, Resolved},
    Definition,
};
use anyhow::{bail, ensure, Context, Result};
use rho_atomic_file::{
    move_to_free_path, replace_regular_if_unchanged, ReplacedAccess, Replacement,
};
use rho_protocol::{
    ExtensionAction, ExtensionInstall, ExtensionOrigin, ExtensionReview, ExtensionsApplyParams,
    ExtensionsListResponse, ExtensionsPrepareParams, ExtensionsPrepareResponse,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs, io::ErrorKind, path::Path};
use tree::Layout;

const STALE: &str = "the extension changed during review; review it again";

#[derive(Serialize, Deserialize)]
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
    Ok(Some(serde_json::from_str(&inventory::read_text(
        path, "receipt",
    )?)?))
}

pub(super) fn recorded_source(path: &Path, digest: [u8; 32]) -> Option<ExtensionInstall> {
    let mut record = receipt(path).ok().flatten()?;
    record.install.script_changed = record.script_digest != digest;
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
    let (scope, name, action) = match &request.action {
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
                Resolved::Package(package) => (scope, package.name.clone(), Action::Add(package)),
            }
        }
        ExtensionAction::Remove { id } => {
            let (prefix, name) = id
                .split_once('/')
                .context("expected an extension ID like user/<name> or project/<name>")?;
            let scope = match prefix {
                "user" => Scope::User,
                "project" => Scope::Project,
                _ => bail!("unsupported extension location"),
            };
            (scope, name.to_owned(), Action::Remove)
        }
        _ => bail!("unsupported extension action"),
    };
    ensure!(source::valid_name(&name), "expected a plain extension name");
    let root = roots.for_scope(scope)?;
    let grant = root.grant(&name);
    let _lock = confirmation
        .map(|_| crate::edit_lock::acquire_edit_lock(&grant))
        .transpose()?;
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
    if matches!(action, Action::Add(_)) {
        check_approved_links(roots.for_scope(Scope::User)?)?;
    }
    let (record, definition) = action.inspect(root, &name)?;
    let destination = record.layout.destination(&root.dir, &name);
    let settings = root.settings(&name);
    let kept = (matches!(action, Action::Remove) && settings.try_exists()?).then_some(settings);
    let grant_bytes = match fs::read(&grant) {
        Ok(bytes) => Some(Sha256::digest(bytes)),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    let revision = hex::encode(Sha256::digest(serde_json::to_vec(&(
        request,
        &record,
        &destination,
        &kept,
        grant_bytes.as_deref(),
    ))?));
    if let Some(approved) = confirmation {
        ensure!(revision == approved, "{STALE}");
        action.commit(root, &name, &record, &destination, parent)?;
    }
    let id = format!("{}/{name}", scope.prefix());
    let mut preview = ExtensionReview::new(
        id,
        destination,
        record.install,
        management::wire_definition(definition),
        revision,
    );
    preview.settings_path = kept;
    Ok(ExtensionsPrepareResponse::Review {
        preview: Box::new(preview),
    })
}

enum Action {
    Add(Package),
    Remove,
}

impl Action {
    fn commit(
        &self,
        root: &Root,
        name: &str,
        record: &Receipt,
        destination: &Path,
        parent: &Path,
    ) -> Result<()> {
        let receipt = root.receipt(name);
        fs::create_dir_all(parent)?;
        let temp = tempfile::tempdir_in(parent)?;
        let stage = temp.path().join("package");
        match self {
            Action::Add(package) => {
                tree::copy(&package.path, &stage)?;
                ensure!(
                    tree::inspect(&stage, record.layout)?.0 == record.digest,
                    "{STALE}"
                );
                fs::create_dir_all(&root.dir)?;
                ensure!(!root.dir.is_symlink(), "{STALE}");
                ensure_vacant(root, name)?;
                revoke(&root.grant(name))?;
                rho_atomic_file::create_private_dir(
                    receipt.parent().context("missing receipt directory")?,
                )?;
                ensure!(
                    replace_regular_if_unchanged(
                        &receipt,
                        /*expected*/ None,
                        &serde_json::to_vec(record)?,
                        ReplacedAccess::Private
                    )? == Replacement::Done,
                    "{STALE}"
                );
                if let Err(error) = move_to_free_path(&stage, destination) {
                    fs::remove_file(receipt)?;
                    return Err(error.into());
                }
            }
            Action::Remove => {
                move_to_free_path(destination, &stage)?;
                let result = (|| -> Result<()> {
                    verify_copy(&stage, record, destination)?;
                    revoke(&root.grant(name))?;
                    fs::remove_file(&receipt)?;
                    Ok(())
                })();
                if let Err(error) = result {
                    if move_to_free_path(&stage, destination).is_err() {
                        let backup = temp.keep();
                        bail!("could not restore {destination:?}; your copy is at {backup:?}: {error}");
                    }
                    return Err(error);
                }
            }
        }
        Ok(())
    }

    fn inspect(&self, root: &Root, name: &str) -> Result<(Receipt, Definition)> {
        match self {
            Self::Add(package) => {
                ensure_vacant(root, name)?;
                let layout = if package.path.is_dir() {
                    Layout::Folder
                } else {
                    Layout::File
                };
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
            Self::Remove => {
                let record = receipt(&root.receipt(name))?.with_context(|| {
                    let folder = root.dir.join(name);
                    let path = if folder.exists() {
                        folder
                    } else {
                        Layout::File.destination(&root.dir, name)
                    };
                    format!("Rho didn't add {path:?}; remove it yourself")
                })?;
                let path = record.layout.destination(&root.dir, name);
                let definition = verify_copy(&path, &record, &path)?;
                Ok((record, definition))
            }
        }
    }
}

// A dangling user link can point into the new package, even in a project.
// It has its own approval; revoking only the destination would revive it.
fn check_approved_links(user: &Root) -> Result<()> {
    if !user.dir.try_exists()? {
        return Ok(());
    }
    for item in fs::read_dir(&user.dir)? {
        let path = item?.path();
        let script = path.join("extension.star");
        let broken = |p: &Path| p.is_symlink() && !p.exists();
        if !broken(&path) && !broken(&script) {
            continue;
        }
        for name in [path.file_name(), path.file_stem()]
            .into_iter()
            .flatten()
            .filter_map(|n| n.to_str())
        {
            ensure!(
                !user.grant(name).is_file(),
                "turn off or remove the broken extension link at {path:?} before adding extensions"
            );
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
    let path = root.receipt(name);
    ensure!(
        !path.try_exists()? && !path.is_symlink(),
        "a previous install record still exists at {path:?}; move it aside before adding this extension again"
    );
    Ok(())
}

fn verify_copy(path: &Path, record: &Receipt, installed: &Path) -> Result<Definition> {
    match tree::inspect(path, record.layout) {
        Ok((digest, _, definition)) if digest == record.digest => Ok(definition),
        _ => bail!("the copy at {installed:?} has changed; Rho won't remove it"),
    }
}

fn revoke(grant: &Path) -> Result<()> {
    match fs::remove_file(grant) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}
