use std::path::Path;

use pretty_assertions::assert_eq;

use super::readable;

// Covers: the bot let read Rho's credentials, transcripts or its record, by
// any path to them
// Owner: pure unit
#[test]
fn only_individual_leads_and_projects_are_readable_inside_rho_home() {
    let temp = tempfile::tempdir().unwrap();
    let user = rho_other_agents::paths::canonicalize(temp.path()).unwrap();
    let home = user.join(".rho");
    for folder in [
        ".rho/daemon",
        ".rho/leads/release/notes",
        ".rho/projects/rho-ui/src",
        "code/shop",
    ] {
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
        (".rho/projects", None),
        (".rho/projects/rho-ui", Some(".rho/projects/rho-ui")),
        (".rho/projects/rho-ui/src", None),
        ("code/file", None),
        ("code/none", None),
    ];
    #[cfg(unix)]
    {
        let link = |to: &Path, at: &str| std::os::unix::fs::symlink(to, user.join(at)).unwrap();
        link(&home, "code/rho");
        link(&home.join("daemon"), ".rho/leads/sly");
        link(&home.join("daemon"), ".rho/projects/sly");
        link(&user.join("code/shop"), "code/short");
        rows.extend([
            ("code/rho/daemon", None),
            (".rho/leads/sly", None),
            (".rho/projects/sly", None),
            ("code/rho/projects/rho-ui", Some(".rho/projects/rho-ui")),
            ("code/short", Some("code/shop")),
        ]);
    }
    for (path, real) in rows {
        let read = readable(&user.join(path), &home).ok();
        assert_eq!(read, real.map(|real| user.join(real)), "{path}");
    }
    // Rho 4.0 moves the projects and leaves a link.
    #[cfg(unix)]
    {
        std::fs::create_dir(home.join("work")).unwrap();
        std::fs::rename(home.join("projects"), home.join("work/projects")).unwrap();
        std::os::unix::fs::symlink("work/projects", home.join("projects")).unwrap();
        let clone = home.join("work/projects/rho-ui");
        for path in [&home.join("projects/rho-ui"), &clone] {
            assert_eq!(readable(path, &home).as_ref(), Ok(&clone));
        }
        assert!(readable(&home.join("work"), &home).is_err());
    }
    assert!(readable(Path::new("code/shop"), &home).is_err());
    let whole = rho_other_agents::paths::home_dir().unwrap();
    let root = whole.ancestors().last().unwrap();
    for whole in [whole.as_path(), root] {
        assert!(readable(whole, &home).is_err(), "{}", whole.display());
    }
}
