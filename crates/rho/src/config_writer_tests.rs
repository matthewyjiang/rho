use super::*;

#[test]
fn repeated_atomic_updates_replace_existing_contents() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("result.json");

    write_bytes_atomically(&path, br#"{"n":1}"#).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), r#"{"n":1}"#);

    write_bytes_atomically(&path, br#"{"n":2}"#).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), r#"{"n":2}"#);

    write_bytes_atomically(&path, br#"{"n":3,"ok":true}"#).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), r#"{"n":3,"ok":true}"#);
}

// Covers: a file that replaces one with an access control list keeps the
// list, whose mask the mode's group bits show: copied alone, they would let
// the whole group read what only one user might.
// Owner: config writer on Linux.
#[cfg(target_os = "linux")]
#[test]
fn a_replaced_file_keeps_its_access_control_list() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("shared.txt");
    fs::write(&path, "old").unwrap();
    const ANYONE: u32 = u32::MAX;
    // The owner reads and writes, user 1 reads, and the group does nothing.
    let entries = [
        (0x01_u16, 6_u16, ANYONE),
        (0x02, 4, 1),
        (0x04, 0, ANYONE),
        (0x10, 4, ANYONE),
        (0x20, 0, ANYONE),
    ];
    let mut list = 2_u32.to_le_bytes().to_vec();
    for (tag, may, id) in entries {
        list.extend(tag.to_le_bytes());
        list.extend(may.to_le_bytes());
        list.extend(id.to_le_bytes());
    }
    let original = File::open(&path).unwrap();
    match access::acl::set(&original, &list) {
        // The filesystem of the temp folder keeps no lists.
        Err(error) if error.raw_os_error() == Some(libc::EOPNOTSUPP) => return,
        set => set.unwrap(),
    }

    StagedFile::beside(
        &path,
        b"new",
        StagedAccess::Like(&original),
        WriteDurability::Durable,
    )
    .unwrap()
    .replace(&path)
    .unwrap();

    let replaced = File::open(&path).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "new");
    assert_eq!(access::acl::get(&replaced).unwrap(), Some(list));
}
