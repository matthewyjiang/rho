use pretty_assertions::assert_eq;

use super::*;

// Covers: a path on a share or a device taken for one on this machine's
// drives or in WSL, or the other way round, in any spelling Windows takes.
// Owner: workspace paths (pure unit).
#[test]
fn a_path_leads_where_windows_takes_it() {
    use Place::{Device, Local};
    let share = |names: &[&'static str]| Place::Share(names.to_vec());
    for (path, expected) in [
        (r"C:\dir\a.txt", Local),
        (r"\dir\a.txt", Local),
        (r"dir\a.txt", Local),
        (r"\\?\C:\dir\a.txt", Local),
        ("//?/C:/dir/a.txt", Local),
        (r"\\.\C:\dir\a.txt", Local),
        ("//?/C:/dir/../a.txt", Local),
        (r"\\wsl.localhost\Ubuntu\a.txt", Local),
        (r"\\WSL$\Ubuntu\a.txt", Local),
        (r"\\?\UNC\wsl.localhost\Ubuntu\a.txt", Local),
        (
            r"\\server\share\a.txt",
            share(&["server", "share", "a.txt"]),
        ),
        ("//server/share/a.txt", share(&["server", "share", "a.txt"])),
        (
            r"/\server/share\a.txt",
            share(&["server", "share", "a.txt"]),
        ),
        (
            r"\\localhost\C$\a.txt",
            share(&["localhost", "C$", "a.txt"]),
        ),
        (
            r"\\?\UNC\server\share\a.txt",
            share(&["server", "share", "a.txt"]),
        ),
        (
            r"\\.\unc\server\share\a.txt",
            share(&["server", "share", "a.txt"]),
        ),
        (
            "//?//./UNC//server/share/a.txt",
            share(&["server", "share", "a.txt"]),
        ),
        (
            r"\\server\share\dir\..\..\..\a.txt",
            share(&["server", "share", "a.txt"]),
        ),
        (r"\\wsl.localhost\Ubuntu\..\..\server\share\a.txt", Local),
        (
            r"\\?\UNC\wsl$/server\share\a.txt",
            share(&["wsl$/server", "share", "a.txt"]),
        ),
        ("//?/C:/../UNC/server/share/a.txt", Device),
        (
            "//?/UNC/wsl.localhost/Ubuntu/../../server/share/a.txt",
            Device,
        ),
        (r"\\?\GLOBALROOT\Device\Mup\server\share\a.txt", Device),
        (r"\\.\pipe\name", Device),
    ] {
        assert_eq!(Place::of(path), expected, "{path}");
    }
}

// Covers: a file in a project that is itself on a share refused because it
// is written another way than the project, or one beside it let through.
// Owner: workspace paths (pure unit).
#[test]
fn is_within_share_compares_both_spellings() {
    let root = r"\\?\UNC\server\share\project";
    for (path, expected) in [
        (r"\\server\share\project", true),
        (r"\\SERVER\Share\project\src\a.txt", true),
        ("//?/UNC/server/share/project/a.txt", true),
        ("//?/UNC/server/share/project/src/../a.txt", true),
        (r"\\server\share\project\..\other\a.txt", false),
        (r"\\server\share\project2\a.txt", false),
        (r"\\server\share", false),
        (r"\\other\share\project\a.txt", false),
        (r"\\?\GLOBALROOT\a.txt", false),
    ] {
        assert_eq!(
            is_within_share(Path::new(path), Path::new(root)),
            expected,
            "{path}"
        );
    }
}
