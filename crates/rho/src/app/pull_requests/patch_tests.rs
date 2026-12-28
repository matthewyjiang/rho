use pretty_assertions::assert_eq;

use super::*;

/// The files of a patch as git and GitHub write it, each whole, with what
/// it is named and counted as.
fn files() -> [(&'static [u8], LeftOutFile); 6] {
    let file = |path: &str, additions, deletions| {
        LeftOutFile::new(path, additions, deletions, LeftOutWhy::Limit)
    };
    [
        (
            // Text that isn't UTF-8, and changed lines that read as headers
            // once their sign is taken for one.
            b"diff --git a/src/a b.rs b/src/a b.rs\nindex 1..2 100644\n--- a/src/a b.rs\t\n+++ b/src/a b.rs\t\n@@ -1,3 +1,3 @@\n--- a/one\n+++ b/\xff\n+rename to nowhere\n diff --git a/x b/x\n+diff --git a/x b/x\n",
            file("src/a b.rs", 3, 1),
        ),
        (
            b"diff --git \"a/caf\\303\\251 \\\"q\\\"\\t.md\" \"b/caf\\303\\251 \\\"q\\\"\\t.md\"\nold mode 100644\nnew mode 100755\n",
            file("caf\u{e9} \"q\"\t.md", 0, 0),
        ),
        (
            b"diff --git a/old b/new name\nsimilarity index 90%\nrename from old\nrename to new name\n--- a/old\n+++ b/new name\t\n@@ -1 +1 @@\n-a\n\\ No newline at end of file\n+b\n",
            file("new name", 1, 1),
        ),
        (
            b"diff --git a/\xe9 \"b/\\351 2\"\nsimilarity index 100%\ncopy from x\ncopy to \"\\351 2\"\n",
            file("\u{fffd} 2", 0, 0),
        ),
        (
            // A file that became a link.
            b"diff --git a/link b/link\ndeleted file mode 100644\n--- a/link\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-a\n-b\ndiff --git a/link b/link\nnew file mode 120000\n--- /dev/null\n+++ b/link\n@@ -0,0 +1 @@\n+to\n\\ No newline at end of file\n",
            file("link", 1, 2),
        ),
        (
            b"diff --git a/i.png b/i.png\nindex 1..2 100644\nBinary files a/i.png and b/i.png differ\n",
            file("i.png", 0, 0),
        ),
    ]
}

// Covers: however the reads cut it, a patch keeps the leading whole files
// that fit in the limit, byte for byte, and names each of the rest with its
// path and counts: a limit that is a file's end keeps that file, one byte
// less doesn't, and a small file after one that didn't fit stays out.
// Owner: pull request patches
#[test]
fn a_patch_keeps_whole_files_and_names_the_rest() {
    let files = files();
    let patch: Vec<u8> = files.iter().flat_map(|(text, _)| text.to_vec()).collect();
    let mut end = 0;
    let mut limits = vec![(0, 0)];
    for (at, (text, _)) in files.iter().enumerate() {
        limits.push((end + text.len() - 1, at));
        end += text.len();
        limits.push((end, at + 1));
    }
    for (limit, kept) in limits {
        for piece in [1, 7, patch.len()] {
            let mut cutter = Cutter::new(limit as u64);
            for bytes in patch.chunks(piece) {
                cutter.push(bytes);
            }
            let expected = Cut {
                patch: files[..kept]
                    .iter()
                    .flat_map(|(text, _)| text.to_vec())
                    .collect(),
                seen: files.len() as u64,
                left_out: files[kept..].iter().map(|(_, file)| file.clone()).collect(),
                over: kept < files.len(),
            };
            assert_eq!(cutter.end(), expected, "limit {limit}, {piece} at a time");
        }
    }
}
