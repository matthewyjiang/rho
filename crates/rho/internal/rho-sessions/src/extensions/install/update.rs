//! Resolve only the source recorded at installation. The review includes both
//! revisions; neither a moving branch nor a later toggle can reuse it.
use super::{receipt, source, Definition, Package, Receipt, Resolved, Root, STALE};
use crate::extensions::{grant::Grant, management};
use anyhow::{ensure, Context, Result};
use rho_protocol::ExtensionUpdate;

pub(super) struct Update {
    pub package: Package,
    pub installed: Receipt,
    previous: Definition,
}

impl Update {
    pub fn resolve(
        root: &Root,
        name: &str,
        installed: Receipt,
        previous: Definition,
    ) -> Result<Self> {
        let path = installed.layout.destination(&root.dir, name);
        let origin = &installed.install;
        let mismatch = || format!("the source no longer matches the extension at {path:?}");
        let Resolved::Package(package) = source::resolve(
            /*workspace*/ None,
            &origin.source,
            origin.path.as_deref(),
            origin.git_ref.as_deref(),
        )?
        else {
            anyhow::bail!(mismatch())
        };
        ensure!(
            package.name == name
                && package.install.path == origin.path
                && package.layout() == installed.layout
                && package.install.source == origin.source,
            "{}",
            mismatch()
        );
        Ok(Self {
            package,
            installed,
            previous,
        })
    }

    pub fn check_current(&self, root: &Root, name: &str) -> Result<()> {
        let current = receipt(&root.receipt(name))?.context(STALE)?;
        ensure!(current == self.installed, "{STALE}");
        let other = self.installed.layout.other().destination(&root.dir, name);
        ensure!(
            !other.try_exists()? && !other.is_symlink(),
            "both a file and a folder define this extension"
        );
        Ok(())
    }

    pub fn enabled(&self, root: &Root, grant: Option<&[u8]>) -> bool {
        grant.and_then(|bytes| Grant::approved_digest(root.scope, bytes))
            == Some(self.installed.script_digest)
    }

    pub fn comparison(self, root: &Root, grant: Option<&[u8]>, next: &Receipt) -> ExtensionUpdate {
        let enabled = self.enabled(root, grant);
        let previous_commit = self.installed.install.commit;
        let compare_url = previous_commit
            .as_deref()
            .zip(next.install.commit.as_deref())
            .and_then(|(old, new)| compare_url(&next.install.source, old, new));
        let script_changed = self.installed.script_digest != next.script_digest;
        ExtensionUpdate::new(
            management::wire_definition(self.previous),
            previous_commit,
            compare_url,
            enabled,
            script_changed,
        )
    }
}

fn compare_url(source: &str, old: &str, new: &str) -> Option<String> {
    let repo = crate::git::remote::location(source)?;
    let (owner, name) = repo.path.split_once('/')?;
    if repo.host != "github.com"
        || ![owner, name].into_iter().all(|part| {
            source::valid_name(part)
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
        || ![old, new]
            .into_iter()
            .all(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return None;
    }
    Some(format!(
        "https://github.com/{owner}/{name}/compare/{old}..{new}"
    ))
}
