use std::{fs, path::Path};

use pretty_assertions::assert_eq;
use ratatui_image::picker::Picker;
use rho_a2ui::{Catalog, Express};

use super::*;
use crate::tui::surface::{store::SurfaceStore, tree::Control};

fn write_picture(path: &Path, color: [u8; 3]) {
    image::RgbImage::from_pixel(4, 4, image::Rgb(color))
        .save(path)
        .unwrap();
}

/// Reads until nothing is left to read, and says whether anything changed.
async fn read_all(pictures: &mut SurfacePictures, picker: &Picker) -> bool {
    let mut changed = false;
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        while pictures.has_pending() {
            changed |= pictures.poll(picker);
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the reads finish");
    changed
}

// Covers: a closed item's picture must not be read; an open one must be read
// once for each call, shown until its new version is there, and dropped when
// its file is gone or its item closes.
// Owner: which files a surface reads. A PTY scenario sees no reads.
#[tokio::test]
async fn a_picture_is_read_while_its_item_is_open() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("shot.png");
    let picker = Picker::halfblocks();
    let notation =
        Express::with_default(Catalog::basic().clone(), vec![Catalog::rho().clone()]).unwrap();
    let board = notation
        .compile(
            r#"root = Collapsible("Merge?", Image("shot.png", description="The board"), actions=[Image("other.png")])"#,
            "s",
        )
        .unwrap();
    let mut store = SurfaceStore::default();
    let first = ToolCallId::from_string("first").unwrap();
    store.apply(&first, "s", &board);
    let mut pictures = SurfacePictures::default();
    let keep = |pictures: &mut SurfacePictures, store: &SurfaceStore, call: &str| {
        let call = ToolCallId::from_string(call).unwrap();
        let tree = store.tree("s").unwrap();
        pictures.keep(wanted("s", &call, &tree, folder.path()));
    };
    let shown = |pictures: &SurfacePictures| {
        let shown = pictures.shown("s", &picker)?;
        shown.get("shot.png").cloned()
    };
    write_picture(&file, [255, 0, 0]);

    keep(&mut pictures, &store, "first");
    assert!(!pictures.has_pending(), "a closed item reads nothing");

    let section = store.stop("s", 0).unwrap();
    assert_eq!(section.control, Control::Collapsible { open: false });
    store.open_section("s", &section.target, true);
    keep(&mut pictures, &store, "first");
    assert_eq!(shown(&pictures), Some(Picture::Reading));
    assert!(read_all(&mut pictures, &picker).await);
    let red = shown(&pictures);
    assert!(matches!(red, Some(Picture::Ready(_))));

    keep(&mut pictures, &store, "first");
    assert!(!pictures.has_pending(), "the same call reads it once");

    keep(&mut pictures, &store, "same file");
    assert!(!read_all(&mut pictures, &picker).await);
    assert_eq!(shown(&pictures), red);

    write_picture(&file, [0, 0, 255]);
    keep(&mut pictures, &store, "new file");
    assert_eq!(shown(&pictures), red, "the old one stays meanwhile");
    assert!(read_all(&mut pictures, &picker).await);
    let blue = shown(&pictures);
    assert!(matches!(blue, Some(Picture::Ready(_))) && blue != red);

    fs::remove_file(&file).unwrap();
    keep(&mut pictures, &store, "no file");
    assert!(read_all(&mut pictures, &picker).await);
    assert_eq!(shown(&pictures), None);

    write_picture(&file, [255, 0, 0]);
    store.open_section("s", &section.target, false);
    keep(&mut pictures, &store, "no file");
    store.open_section("s", &section.target, true);
    keep(&mut pictures, &store, "no file");
    assert!(pictures.has_pending(), "opening it again tries again");
}

// Covers: a long list keeps its rows beside the tree, and their pictures must
// still be read.
// Owner: which files a surface reads
#[test]
fn pictures_in_the_rows_of_a_long_list_are_read() {
    let names: Vec<String> = (0..20).map(|at| format!("{at}.png")).collect();
    let rows: Vec<String> = names
        .iter()
        .map(|name| format!("Image(\"{name}\")"))
        .collect();
    let list = format!("root = List([{}])", rows.join(", "));
    let notation =
        Express::with_default(Catalog::basic().clone(), vec![Catalog::rho().clone()]).unwrap();
    let call = ToolCallId::from_string("call").unwrap();
    let mut store = SurfaceStore::default();
    store.apply(&call, "s", &notation.compile(&list, "s").unwrap());
    let tree = store.tree("s").unwrap();
    assert_eq!(tree.lists.len(), 1, "the list has a search");

    let wanted = wanted("s", &call, &tree, Path::new("/work"));
    let urls: Vec<String> = wanted.into_iter().map(|wanted| wanted.url).collect();
    assert_eq!(urls, names);
}

// Covers: past the limit the newest surface keeps its picture, and the other
// is read again once there is room.
// Owner: which files a surface reads
#[tokio::test]
async fn the_newest_picture_is_kept_when_two_do_not_fit() {
    let folder = tempfile::tempdir().unwrap();
    let picker = Picker::halfblocks();
    let wanted = |surface: &str| {
        let path = folder.path().join(surface);
        Wanted {
            surface: surface.into(),
            call: ToolCallId::from_string("call").unwrap(),
            url: surface.into(),
            path,
        }
    };
    let names = ["new.png", "old.png"];
    for name in names {
        write_picture(&folder.path().join(name), [255, 0, 0]);
    }
    let mut pictures = SurfacePictures::default();
    pictures.keep(names.map(wanted).into());
    assert!(read_all(&mut pictures, &picker).await);
    let shown = |pictures: &SurfacePictures, name: &str| {
        let shown = pictures.shown(name, &picker).unwrap();
        shown.get(name).cloned().unwrap()
    };
    let Picture::Ready(image) = shown(&pictures, "new.png") else {
        panic!("the picture was read");
    };

    assert!(pictures.fit(image.estimated_bytes()));
    assert_eq!(shown(&pictures, "new.png"), Picture::Ready(image));
    assert_eq!(shown(&pictures, "old.png"), Picture::NoRoom);

    pictures.keep(names.map(wanted).into());
    assert!(!pictures.has_pending(), "there is no more room than before");

    pictures.keep(vec![wanted("old.png")]);
    assert!(pictures.has_pending());
}

// Covers: an address on the web, on another computer or with the picture in
// it must not be looked for on this machine.
// Owner: which files a surface reads
#[test]
fn only_a_file_here_is_read() {
    for url in [
        "https://example.org/a.png",
        "//server/share/a.png",
        "data:image/png;base64,AAAA",
    ] {
        assert_eq!(file(url, Path::new("/work")), None);
    }
}
