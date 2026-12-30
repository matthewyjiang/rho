use std::{fs, io, process::Command};

use super::Dir;

// Owner: Windows upload storage. A user's ordinary inherited ACL is not
// proof that an existing entry belongs in the private store.
#[test]
fn cleanup_refuses_inherited_acls_and_hard_links() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let home = Dir::home(&rho_other_agents::paths::canonicalize(temp.path())?)?;
    let ordinary = temp.path().join("ordinary");
    fs::create_dir(&ordinary)?;
    assert!(home.open("ordinary").is_err());
    assert!(home.rmdir("ordinary").is_err());
    assert!(ordinary.is_dir());

    let private = home.create("private")?;
    let path = temp.path().join("private");
    let foreign = path.join("foreign");
    fs::write(temp.path().join("plain"), b"retain")?;
    fs::rename(temp.path().join("plain"), &foreign)?;
    assert!(private.file_size("foreign").is_err());
    assert!(private.unlink("foreign").is_err());
    assert_eq!(fs::read(foreign)?, b"retain");

    drop(private.file("slot")?);
    fs::hard_link(path.join("slot"), temp.path().join("alias"))?;
    assert!(private.file_size("slot").is_err());
    assert!(private.unlink("slot").is_err());
    assert!(path.join("slot").is_file());
    Ok(())
}

// Owner: Windows upload storage. A junction in the home walk must be refused
// even though no owner-only ACL is required until the uploads directory.
#[test]
fn home_rejects_intermediate_junction_and_normalization() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = &rho_other_agents::paths::canonicalize(temp.path())?;
    fs::create_dir_all(root.join("real").join("home"))?;
    let output = Command::new("cmd.exe")
        .current_dir(root)
        .args(["/D", "/C", "mklink", "/J", "redirect", "real"])
        .output()?;
    assert!(output.status.success(), "junction setup failed: {output:?}");
    Dir::home(&root.join("real").join("home"))?;
    for path in [r"redirect\home", r"real\.\home", r"real\..\real", "real."] {
        assert!(Dir::home(&root.join(path)).is_err(), "accepted {path}");
    }
    Ok(())
}
