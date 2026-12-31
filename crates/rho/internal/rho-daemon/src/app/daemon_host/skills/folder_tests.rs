use std::path::PathBuf;

use pretty_assertions::assert_eq;

use super::mount_points;

// Covers: a mount below a skill's folder is found whatever its path holds, so
// a delete never enters it.
// Owner: skill files.
#[test]
fn mount_points_are_read_with_their_escapes() {
    let mountinfo = b"\
36 35 98:0 / / rw,noatime master:1 - ext4 /dev/root rw\n\
40 36 98:0 /src /home/a\\040b/c\\134d rw shared:2 - ext4 /dev/root rw\n";
    assert_eq!(
        mount_points(mountinfo),
        [PathBuf::from("/"), PathBuf::from("/home/a b/c\\d")]
    );
}
