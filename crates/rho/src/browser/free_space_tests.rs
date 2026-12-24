use super::*;
use pretty_assertions::assert_eq;

// Covers: where files are kept in memory, the memory left counts when it is
// less than the file system's own limit leaves, so downloads cannot use it
// up; a file system without a size, which says 0 bytes are free, does not
// refuse every download; and one whose memory cannot be read goes by space.
// Owner: browser downloads
#[test]
fn the_scarcer_of_space_and_memory_counts() {
    let meminfo = "MemTotal:       2000 kB\nMemFree:         100 kB\nMemAvailable:    300 kB\n";
    let memory = Free {
        bytes: 300 * 1024,
        of: Resource::Memory,
    };
    let space = |bytes| Free {
        bytes,
        of: Resource::FileSystem,
    };
    for (free, meminfo, expected) in [
        (Some(1 << 30), Some(meminfo), Some(memory)),
        (Some(1024), Some(meminfo), Some(space(1024))),
        (None, Some(meminfo), Some(memory)),
        (Some(1024), None, Some(space(1024))),
        (Some(1024), Some("MemTotal: 2000 kB\n"), Some(space(1024))),
        (None, None, None),
    ] {
        assert_eq!(least(free, meminfo), expected, "{free:?} {meminfo:?}");
    }
}
