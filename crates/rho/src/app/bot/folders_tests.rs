use std::path::Path;

use pretty_assertions::assert_eq;

use super::readable;

// Covers: the bot let read Rho's credentials, transcripts or its record, by
// any path to them
// Owner: pure unit
#[test]
fn rho_s_own_folder_is_never_readable_but_a_lead_s() {
    let temp = tempfile::tempdir().unwrap();
    let user = crate::paths::canonicalize(temp.path()).unwrap();
    let home = user.join(".rho");
    for folder in [".rho/daemon", ".rho/leads/release/notes", "code/shop"] {
        std::fs::create_dir_all(user.join(folder)).unwrap();
    }
    std::fs::write(user.join("code/file"), "").unwrap();
    let mut rows = vec![
        ("code/shop", Some("code/shop")),
        (".rho/leads/release", Some(".rho/leads/release")),
        ("", None),
        (".rho", None),
        (".rho/daemon", None),
        (".rho/leads", None),
        (".rho/leads/release/..", None),
        (".rho/leads/release/notes", None),
        ("code/file", None),
        ("code/none", None),
    ];
    #[cfg(unix)]
    {
        let link = |to: &Path, at: &str| std::os::unix::fs::symlink(to, user.join(at)).unwrap();
        link(&home, "code/rho");
        link(&home.join("daemon"), ".rho/leads/sly");
        link(&user.join("code/shop"), "code/short");
        rows.extend([
            ("code/rho/daemon", None),
            (".rho/leads/sly", None),
            ("code/short", Some("code/shop")),
        ]);
    }
    for (path, real) in rows {
        let read = readable(&user.join(path), &home).ok();
        assert_eq!(read, real.map(|real| user.join(real)), "{path}");
    }
    assert!(readable(Path::new("code/shop"), &home).is_err());
    let whole = crate::paths::home_dir().unwrap();
    let root = whole.ancestors().last().unwrap();
    for whole in [whole.as_path(), root] {
        assert!(readable(whole, &home).is_err(), "{}", whole.display());
    }
}
