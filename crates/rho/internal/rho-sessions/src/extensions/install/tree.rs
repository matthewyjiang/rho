//! Hash the entry script and every other regular file and directory, including
//! empty directories and untracked additions. A symlink is never a package file.
use super::super::{inventory, Definition};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, BufRead},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Layout {
    File,
    Folder,
}
impl Layout {
    pub fn other(self) -> Self {
        match self {
            Self::File => Self::Folder,
            Self::Folder => Self::File,
        }
    }
    pub fn destination(self, dir: &Path, name: &str) -> PathBuf {
        match self {
            Self::File => dir.join(format!("{name}.star")),
            Self::Folder => dir.join(name),
        }
    }
    fn script(self, path: &Path) -> PathBuf {
        match self {
            Self::File => path.to_owned(),
            Self::Folder => path.join("extension.star"),
        }
    }
}

fn walk(root: &Path, mut visit: impl FnMut(&Path, &fs::Metadata) -> Result<()>) -> Result<()> {
    let mut stack = vec![root.to_path_buf()];
    while let Some(path) = stack.pop() {
        let meta = fs::symlink_metadata(&path)?;
        ensure!(
            meta.is_dir() || meta.is_file(),
            "expected a file or folder without symlinks: {path:?}"
        );
        visit(&path, &meta)?;
        if meta.is_dir() {
            let mut children = fs::read_dir(&path)?
                .map(|entry| entry.map(|f| f.path()))
                .collect::<io::Result<Vec<_>>>()?;
            children.sort_unstable();
            for child in children {
                ensure!(
                    !child
                        .file_name()
                        .is_some_and(|name| name.eq_ignore_ascii_case(".git")),
                    "an extension cannot contain a .git directory: {child:?}"
                );
                stack.push(child);
            }
        }
    }
    Ok(())
}

pub(super) fn inspect(root: &Path, layout: Layout) -> Result<(String, [u8; 32], Definition)> {
    let script = layout.script(root);
    let mut hash = Sha256::new();
    let mut definition = None;
    walk(root, |path, meta| {
        let relative = path.strip_prefix(root)?.as_os_str().as_encoded_bytes();
        hash.update((relative.len() as u64).to_le_bytes());
        hash.update(relative);
        hash.update([u8::from(meta.is_dir())]);
        if meta.is_file() {
            let mut contents = Sha256::new();
            if path == script {
                let text = inventory::source(path)?;
                contents.update(text.as_bytes());
                definition = Some((
                    contents.clone().finalize().into(),
                    inventory::parse(path, text)?.1,
                ));
            } else {
                let mut file = io::BufReader::new(rho_workflow::open_resolved_file(path)?);
                loop {
                    let chunk = file.fill_buf()?;
                    if chunk.is_empty() {
                        break;
                    }
                    contents.update(chunk);
                    let len = chunk.len();
                    file.consume(len);
                }
            }
            hash.update(contents.finalize());
        }
        Ok(())
    })?;
    let (script_digest, definition) =
        definition.with_context(|| format!("missing extension script: {script:?}"))?;
    Ok((hex::encode(hash.finalize()), script_digest, definition))
}

pub(super) fn copy(root: &Path, stage: &Path) -> Result<()> {
    ensure!(
        !stage.starts_with(root),
        "cannot copy an extension into itself"
    );
    walk(root, |path, meta| {
        let target = if path == root {
            stage.to_owned()
        } else {
            stage.join(path.strip_prefix(root)?)
        };
        if meta.is_dir() {
            rho_atomic_file::create_private_dir(&target)?;
        } else {
            let mut file = rho_workflow::open_resolved_file(path)?;
            let mut output = fs::OpenOptions::new();
            output.create_new(true).write(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                output.mode(0o600);
            }
            let mut output = output.open(&target)?;
            io::copy(&mut file, &mut output)?;
        }
        Ok(())
    })
}
