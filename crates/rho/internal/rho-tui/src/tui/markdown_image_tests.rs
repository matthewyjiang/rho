use std::path::{Path, PathBuf};

use super::{
    collect_markdown_image_sources, markdown_image_suffix_may_have_changed,
    resolve_markdown_image_path, standalone_markdown_image, MarkdownImageSource,
};

fn image(alt: &str, path: &str) -> MarkdownImageSource {
    MarkdownImageSource {
        alt: alt.to_string(),
        path: path.to_string(),
    }
}

// Covers: only standalone image lines outside code fences become inline images
// Owner: tui markdown images
#[test]
fn collects_only_standalone_images_outside_code_fences() {
    for (case, text, expected) in [
        (
            "standalone kept, inline skipped",
            "before\n\n![diagram](docs/arch.png)\n\nsee ![icon](i.png) inline\n",
            vec![image("diagram", "docs/arch.png")],
        ),
        (
            "code fence skipped",
            "```\n![fake](nope.png)\n```\n\n![real](yes.png)\n",
            vec![image("real", "yes.png")],
        ),
        (
            "plain link",
            "[docs](https://example.com) and plain text",
            vec![],
        ),
        ("empty target", "![alt]()", vec![]),
    ] {
        assert_eq!(collect_markdown_image_sources(text), expected, "{case}");
    }
}

#[test]
fn standalone_requires_only_whitespace_around_the_image() {
    assert_eq!(
        standalone_markdown_image("  ![diagram](docs/arch.png)  "),
        Some(image("diagram", "docs/arch.png"))
    );
    assert_eq!(standalone_markdown_image("see ![icon](i.png)"), None);
    assert_eq!(standalone_markdown_image("[link](x.png)"), None);
    assert_eq!(
        standalone_markdown_image("![plot](plots/run_(1).png)"),
        Some(image("plot", "plots/run_(1).png"))
    );
}

// Covers: a picture is a file on this machine, named from the session's folder,
// the root or home. A path that names another computer isn't one, in any
// spelling Windows takes; a session's folder may still be on a share.
// Owner: tui markdown images
#[test]
fn resolves_paths_against_cwd_absolute_and_home() {
    let cwd = Path::new("/work/project");
    let share = Path::new("//server/share/project");
    let home = rho_other_agents::paths::home_dir().map(|home| home.join("pic.png"));

    for (written, cwd, expected) in [
        (
            "docs/pic.png",
            cwd,
            Some(PathBuf::from("/work/project/docs/pic.png")),
        ),
        ("docs/pic.png", share, Some(share.join("docs/pic.png"))),
        ("/abs/pic.png", cwd, Some(PathBuf::from("/abs/pic.png"))),
        ("~/pic.png", cwd, home),
        (r"\\server\share\pic.png", cwd, None),
        ("//server/share/pic.png", cwd, None),
        (r"/\server/share/pic.png", cwd, None),
        (r"\/server/share/pic.png", cwd, None),
        (r"\\?\UNC\server\share\pic.png", cwd, None),
        (r"\\.\UNC\server\share\pic.png", cwd, None),
        (r"\??\UNC\server\share\pic.png", cwd, None),
        ("/??/UNC/server/share/pic.png", cwd, None),
        ("~///server/share/pic.png", cwd, None),
        ("file://server/share/pic.png", cwd, None),
        ("file:////server/share/pic.png", cwd, None),
        ("file://localhost//server/share/pic.png", cwd, None),
        ("file:///%5Cserver/share/pic.png", cwd, None),
    ] {
        assert_eq!(
            resolve_markdown_image_path(written, cwd),
            expected,
            "{written} in {}",
            cwd.display()
        );
    }
}

// Covers: a streamed `)` can complete `![alt](path)` and must dirty image loads.
// Owner: markdown image suffix dirty policy
#[test]
fn suffix_change_detects_a_completed_image_target() {
    assert!(markdown_image_suffix_may_have_changed(
        "![plot](docs/chart.png)",
        ".png)"
    ));
    assert!(markdown_image_suffix_may_have_changed(
        "see below\n![plot](docs/chart.png)",
        "(docs/chart.png)"
    ));
    assert!(!markdown_image_suffix_may_have_changed(
        "plain prose continues here",
        " continues here"
    ));
    assert!(!markdown_image_suffix_may_have_changed(
        "![plot](docs/chart.png)\nmore prose",
        "\nmore prose"
    ));
}

#[cfg(unix)]
#[tokio::test]
async fn rejects_a_fifo_before_opening_it() {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    let workspace = tempfile::tempdir().unwrap();
    let fifo = workspace.path().join("image.pipe");
    let fifo_path = CString::new(fifo.as_os_str().as_bytes()).unwrap();
    let result = unsafe { libc::mkfifo(fifo_path.as_ptr(), 0o600) };
    assert_eq!(result, 0);

    let read = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        super::read_image_bytes(&fifo),
    )
    .await
    .expect("opening a writerless FIFO blocks; the check must reject it first");
    assert!(read.is_none());
}
