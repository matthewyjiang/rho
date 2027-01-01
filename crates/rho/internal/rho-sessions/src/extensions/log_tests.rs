use super::append;
use std::fs;

#[test]
fn each_append_creates_a_private_file_with_the_complete_pair() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?.join("projects");
    let directory = "-work/rho-sessions";
    let pairs = [
        "{\"id\":1}\n{\"result\":1}\n",
        "{\"id\":2}\n{\"result\":2}\n",
    ];
    for pair in pairs {
        append(&root, directory, pair)?;
    }
    let mut records = Vec::new();
    for entry in fs::read_dir(root.join(directory))? {
        let entry = entry?;
        let name = entry.file_name();
        let id = name
            .to_str()
            .unwrap()
            .strip_prefix("rho-")
            .unwrap()
            .strip_suffix(".jsonl")
            .unwrap();
        uuid::Uuid::parse_str(id)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(entry.metadata()?.permissions().mode() & 0o077, 0);
        }
        records.push(fs::read_to_string(entry.path())?);
    }
    records.sort();
    assert_eq!(records, pairs);
    Ok(())
}

#[test]
fn rejects_traversal_before_creating_any_directories() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?.join("projects");
    let absolute = temp.path().join("elsewhere");
    for directory in [
        "",
        "..",
        "a/../../elsewhere",
        r"a\..\..\elsewhere",
        absolute.to_str().unwrap(),
    ] {
        assert!(append(&root, directory, "record").is_err(), "{directory:?}");
    }
    assert!(fs::read_dir(temp.path())?.next().is_none());
    Ok(())
}

#[cfg(unix)]
#[test]
fn rejects_symlinks_in_the_root_and_extension_directory() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    let outside = tempfile::tempdir()?;
    std::os::unix::fs::symlink(outside.path(), root.join("link"))?;
    assert!(append(&root, "link/subdir", "record").is_err());
    assert!(append(&root.join("link/projects"), "subdir", "record").is_err());
    assert!(super::create_relative(&root, "link/subdir", "record").is_err());
    assert!(fs::read_dir(outside.path())?.next().is_none());
    Ok(())
}
