use super::*;
use tempfile::TempDir;

// Covers: a suggested name cannot escape the batch or steal another file's slot.
// Owner: daemon destination selection, before any files are opened.
#[test]
fn upload_names_are_portable_and_unique() {
    let dir = TempDir::new().unwrap();
    let long = "ü".repeat(128);
    let names = [
        "Küste.pdf",
        "KU\u{308}STE.pdf",
        "KÜSTE.pdf",
        "00000004.pdf",
        "../away",
        "a/b",
        "a\\b",
        ".",
        "..",
        "",
        ".hidden",
        "note.",
        " space",
        "space ",
        "a:b",
        "bad\nname",
        "cOn.txt",
        "aUx",
        "LpT¹.log",
        "COM2",
        "nul.zip",
        &long,
        "straße.pdf",
        "STRAẞE.pdf",
    ];
    let entries: Vec<_> = names
        .iter()
        .map(|name| {
            let mut file = NamedUploadFile::new(0);
            file.name = Some((*name).into());
            file.extension = Some("pdf".into());
            file
        })
        .collect();
    let (result, _) = receipt(dir.path(), &entries).unwrap();
    for (index, file) in result.files.iter().enumerate() {
        let expected = if index == 0 || names[index] == "straße.pdf" {
            names[index].to_owned()
        } else {
            format!("{index:08x}.pdf")
        };
        assert_eq!(Path::new(file.path.as_str()), dir.path().join(expected));
    }
}

// Covers: exclusive creation discovers an alias not predicted by the manifest.
// Owner: daemon staging and the receipt returned to the caller.
#[test]
fn an_existing_file_is_never_replaced() {
    let home = TempDir::new().unwrap();
    let root = rho_other_agents::paths::canonicalize(home.path()).unwrap();
    let dir = rho_sessions::session::uploads::Dir::home(&root)
        .unwrap()
        .create("batch")
        .unwrap();
    let target = root.join("batch");
    let mut slot = link(&target, "alias.pdf", 0).unwrap();
    let fallback = link(&target, "00000001.pdf", 0).unwrap();
    drop(dir.file("alias.pdf").unwrap());
    drop(create(&dir, &mut slot, Some(&fallback)).unwrap());
    assert_eq!(slot.uri, fallback.uri);
    assert!(target.join("alias.pdf").is_file());
    assert!(target.join("00000001.pdf").is_file());
}
