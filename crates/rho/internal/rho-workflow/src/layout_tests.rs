use std::path::Path;

use super::frozen_path;

// Covers: changing path bytes would invalidate saved plans and runs.
// Owner: workflow storage format.
#[test]
fn frozen_paths_keep_their_saved_spelling() {
    #[cfg(not(windows))]
    let cases = [
        ("/work/project", "/work/project"),
        (r"/work/a\b", r"/work/a\b"),
    ];
    #[cfg(windows)]
    let cases = [
        (r"C:\work", "C:/work"),
        (r"\\?\C:\work", "//?/C:/work"),
        (r"\\server\share\work", "//server/share/work"),
        (r"\\?\UNC\server\share\work", "//?/UNC/server/share/work"),
    ];
    for (native, stored) in cases {
        assert_eq!(frozen_path(Path::new(native)), stored);
    }
}
