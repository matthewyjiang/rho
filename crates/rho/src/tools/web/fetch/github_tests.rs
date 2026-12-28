use pretty_assertions::assert_eq;

use super::*;

/// What reading `path` from the clone at `clone` answers, or why it doesn't.
async fn read(clone: &Path, kind: GitHubKind, path: &str) -> Result<String, String> {
    let target = GitHubTarget {
        owner: "o".to_owned(),
        repo: "r".to_owned(),
        kind,
        ref_name: None,
        path: path.to_owned(),
    };
    let fetched = read_clone(&target, clone).await;
    fetched
        .map(|fetched| fetched.content)
        .map_err(|error| error.to_string())
}

// Covers: a file or folder outside a cloned repository read as one of its
// own, named by the URL or by a link in the repository, its README included;
// or one inside refused.
// Owner: fetch_content's reads of a clone.
#[tokio::test]
async fn a_clone_is_read_only_inside_its_folder() {
    use GitHubKind::{Blob, Root, Tree};
    let clone = tempfile::tempdir().unwrap();
    let clone = clone.path();
    let other = tempfile::tempdir().unwrap();
    let other = other.path().canonicalize().unwrap();
    std::fs::write(other.join("a.txt"), "elsewhere").unwrap();
    for dir in ["guide", "linked"] {
        std::fs::create_dir(clone.join(dir)).unwrap();
    }
    std::fs::write(clone.join("README.md"), "hello").unwrap();
    std::fs::write(clone.join("guide/a.txt"), "inside").unwrap();

    let outside = |path: &str| Err(format!("path '{path}' is outside the repository"));
    let listing = |entries: &str| Ok(format!("GitHub repository o/r\n\n{entries}"));
    // As a URL has it: `/tmp/x`, or `C:/tmp/x`.
    let elsewhere = other.to_str().unwrap().trim_start_matches(r"\\?\");
    let elsewhere = elsewhere.replace('\\', "/");
    let mut cases = vec![
        (Blob, "guide/a.txt".to_owned(), Ok("inside".to_owned())),
        (Tree, "guide".to_owned(), listing("a.txt")),
        (
            Blob,
            format!("{elsewhere}/a.txt"),
            outside(&format!("{elsewhere}/a.txt")),
        ),
        (Tree, elsewhere.clone(), outside(&elsewhere)),
    ];
    // Making a link takes a privilege on Windows.
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink("guide/a.txt", clone.join("within.txt")).unwrap();
        symlink(other.join("a.txt"), clone.join("out.txt")).unwrap();
        symlink(&other, clone.join("out")).unwrap();
        symlink(other.join("a.txt"), clone.join("linked/README.md")).unwrap();
        cases.extend([
            (Blob, "within.txt".to_owned(), Ok("inside".to_owned())),
            (Blob, "out.txt".to_owned(), outside("out.txt")),
            (
                Blob,
                "README.md/x".to_owned(),
                Err("could not read path 'README.md/x': not a directory".to_owned()),
            ),
            (Blob, "out/a.txt".to_owned(), outside("out/a.txt")),
            (Tree, "out".to_owned(), outside("out")),
            (
                Tree,
                "linked".to_owned(),
                listing("README.md\n\nREADME:\npath 'linked/README.md' is outside the repository"),
            ),
        ]);
    }
    #[cfg(windows)]
    {
        let (drive, rest) = elsewhere.split_once(':').unwrap();
        let share = format!("//localhost/{drive}${rest}/a.txt");
        cases.push((Blob, share.clone(), outside(&share)));
    }

    let mut read_as = Vec::new();
    for (kind, path, _) in &cases {
        read_as.push((*kind, path.clone(), read(clone, *kind, path).await));
    }
    assert_eq!(read_as, cases);

    let root = read(clone, Root, "").await.unwrap();
    assert!(root.ends_with("\n\nREADME:\nhello"), "{root}");
}
