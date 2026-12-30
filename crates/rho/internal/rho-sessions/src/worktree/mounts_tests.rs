use std::path::PathBuf;

use pretty_assertions::assert_eq;

use super::mount_points;

// Covers: a mount whose path has a space or a backslash, which the kernel
// escapes, is still found inside the folder that would be deleted.
// Owner: deleting a worktree (mounts inside it).
#[test]
fn mount_points_are_read_with_their_escapes_undone() {
    let mountinfo = br"22 1 0:20 / / rw,relatime shared:1 - ext4 /dev/sda1 rw
40 22 0:51 / /work\040tree/a\134b rw - fuse.sshfs host:/ rw
";

    assert_eq!(
        mount_points(mountinfo).collect::<Vec<_>>(),
        [PathBuf::from("/"), PathBuf::from(r"/work tree/a\b")]
    );
}
