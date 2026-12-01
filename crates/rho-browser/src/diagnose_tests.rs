use super::linux::missing_libraries;
use pretty_assertions::assert_eq;

// Covers: the libraries a browser lacks are read from ldd's report, and
// nothing else is mistaken for one.
// Owner: diagnose
#[test]
fn reads_missing_libraries_from_ldd() {
    let ldd = "\tlinux-vdso.so.1 (0x00007ffd1c3f2000)\n\
               \tlibnss3.so => not found\n\
               \tlibdl.so.2 => /lib/x86_64-linux-gnu/libdl.so.2 (0x00007f2a1c000000)\n\
               \tlibgbm.so.1 => not found\n\
               \t/lib64/ld-linux-x86-64.so.2 (0x00007f2a1c400000)\n";
    assert_eq!(missing_libraries(ldd), ["libnss3.so", "libgbm.so.1"]);
}
