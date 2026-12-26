use std::path::{Path, PathBuf};

use pretty_assertions::assert_eq;
use serde_json::json;

use super::{super::test_support::Fake, *};

/// A folder to lend, `shop`, with every way out of it, in a home of its own.
fn shop(dir: &Path) -> PathBuf {
    let root = canonicalize(dir).unwrap();
    let shop = root.join("shop");
    std::fs::create_dir_all(shop.join("src")).unwrap();
    std::fs::create_dir_all(shop.join("nested/.git")).unwrap();
    for (file, text) in [
        ("secret.txt", "needle"),
        ("shop/.gitignore", ".env\n"),
        ("shop/.env", "needle"),
        ("shop/nested/.git/config", "needle"),
        ("shop/src/notes.md", "a needle"),
    ] {
        std::fs::write(root.join(file), text).unwrap();
    }
    #[cfg(unix)]
    for (to, link) in [("secret.txt", "shop/file"), ("", "shop/out")] {
        std::os::unix::fs::symlink(root.join(to), root.join(link)).unwrap();
    }
    shop
}

// Covers: a linked machine's bot that reads outside the folder it names, or
// learns from an answer what is there
// Owner: the read tools as a linked machine has them run
#[tokio::test]
async fn a_linked_bot_reads_the_folder_and_nothing_else() {
    let (fake, dir) = (Fake::start().await, tempfile::tempdir().unwrap());
    let (bots, shop) = (fake.bots(), shop(dir.path()));
    let read = |folder: &Path, tool, path: Option<&str>, arguments: Value, link| {
        let (bots, path) = (bots.clone(), path.map(str::to_owned));
        let Value::Object(arguments) = arguments else {
            unreachable!()
        };
        let params = BotLinkedReadParams::new(folder.into(), path, tool, arguments, 1 << 20);
        async move { bots.read_lent(params, link, 1 << 20).await }
    };
    let find = json!({ "pattern": "needle", "include_hidden": true });
    let found = read(&shop, BotReadTool::Grep, None, find, Workspaces::Any).await;
    let Answer::Read { content } = found else {
        panic!("{found:?}")
    };
    assert!(content.contains("src/notes.md") && content.contains("a needle"));
    let outside = dir.path().to_str().unwrap();
    for kept in [".env", ".git", "secret", outside] {
        assert!(!content.contains(kept), "{kept}: {content}");
    }

    let file = BotReadTool::ReadFile;
    let absolute = shop.join("src/notes.md");
    let mut paths = vec![
        "../secret.txt",
        "src/../../secret.txt",
        "src/../src/notes.md",
        r"..\secret.txt",
        absolute.to_str().unwrap(),
        r"\\localhost\C$",
        "C:/secret.txt",
        ".env",
        "nested/.git/config",
        "missing",
    ];
    #[cfg(unix)]
    paths.extend(["file", "out/secret.txt", "out/missing"]);
    for path in paths {
        let answer = read(&shop, file, Some(path), json!({}), Workspaces::Any).await;
        assert_eq!(answer, Answer::Nothing, "{path}");
    }

    let elsewhere = Workspaces::Only(vec![dir.path().join("other")]);
    for (case, folder, tool, arguments, link, expected) in [
        (
            "a pattern that climbs",
            &shop,
            BotReadTool::Glob,
            json!({ "pattern": "../*" }),
            Workspaces::Any,
            Answer::Nothing,
        ),
        (
            "a filter from the root",
            &shop,
            BotReadTool::Grep,
            json!({ "pattern": "a", "glob": "/etc/*" }),
            Workspaces::Any,
            Answer::Nothing,
        ),
        (
            "a second path",
            &shop,
            BotReadTool::Glob,
            json!({ "pattern": "*", "path": "/" }),
            Workspaces::Any,
            Answer::BadArguments,
        ),
        (
            "a pattern that is none",
            &shop,
            BotReadTool::Grep,
            json!({ "pattern": "(" }),
            Workspaces::Any,
            Answer::BadArguments,
        ),
        (
            "a folder the link lost",
            &shop,
            BotReadTool::Glob,
            json!({ "pattern": "*" }),
            elsewhere,
            Answer::NotAllowed,
        ),
        (
            "Rho's own folder",
            &bots.0.rho_home,
            BotReadTool::Glob,
            json!({ "pattern": "*" }),
            Workspaces::Any,
            Answer::NotAllowed,
        ),
    ] {
        let answer = read(folder, tool, None, arguments, link).await;
        assert_eq!(answer, expected, "{case}");
    }
    #[cfg(unix)]
    {
        std::fs::rename(&shop, dir.path().join("moved")).unwrap();
        std::os::unix::fs::symlink(dir.path(), &shop).unwrap();
        let answer = read(&shop, file, Some("secret.txt"), json!({}), Workspaces::Any).await;
        assert_eq!(answer, Answer::NotAllowed, "a folder that is a link by now");
    }
}

// Covers: a machine limited to some folders that learns whether another
// exists, or is lent one
// Owner: which folders are lent
#[tokio::test]
async fn a_limited_link_learns_nothing_of_other_folders() {
    let (fake, dir) = (Fake::start().await, tempfile::tempdir().unwrap());
    let (bots, shop) = (fake.bots(), shop(dir.path()));
    let link = Workspaces::Only(vec![shop.clone()]);
    let root = shop.parent().unwrap();
    for (asked, expected) in [
        (shop.join("src"), Ok(shop.join("src"))),
        (shop.join("missing"), Err(NotLent::NotReadable)),
        (shop.join("src/notes.md"), Err(NotLent::NotReadable)),
        (root.join("missing"), Err(NotLent::OutsideLink)),
        (root.to_path_buf(), Err(NotLent::OutsideLink)),
        (shop.join("../missing"), Err(NotLent::NotReadable)),
        (shop.join("../shop"), Err(NotLent::NotReadable)),
        (PathBuf::from("shop"), Err(NotLent::NotReadable)),
    ] {
        let lent = bots.lend(&asked, &link).map(|lent| lent.path);
        assert_eq!(lent, expected, "{}", asked.display());
    }
}
