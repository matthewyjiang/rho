//! The files that the `Image`s of drawn surfaces name: read as a reply's
//! pictures are, while the `Image` is drawn. What is closed is in no tree, so
//! it reads nothing, and closing something lets go of its pictures.

use std::path::{Path, PathBuf};

use ratatui_image::picker::Picker;
use rho_sdk::ToolCallId;

use super::tree::SurfaceTree;
use crate::tui::{
    feed_image::FeedImage,
    markdown_image::{
        finished_image_read, resolve_markdown_image_path, spawn_image_read, ImageRead,
        MAX_CONCURRENT_IMAGE_READS, MAX_MARKDOWN_IMAGE_CACHE_BYTES,
    },
};

/// An `Image` that a surface draws now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Wanted {
    pub(super) surface: String,
    /// The call it is drawn under. Another call may have written the file
    /// anew, so the picture is read again.
    pub(super) call: ToolCallId,
    pub(super) url: String,
    /// The file `url` names.
    pub(super) path: PathBuf,
}

/// What a surface draws of an `Image` that names a file.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Picture {
    Reading,
    Ready(FeedImage),
    /// Others before it take all of [`MAX_MARKDOWN_IMAGE_CACHE_BYTES`].
    NoRoom,
}

/// A surface's pictures by the address its `Image`s give.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ShownPictures {
    /// Pixels of one cell: width, then height.
    pub(super) cell: (u16, u16),
    pub(super) pictures: Vec<(String, Picture)>,
}

impl ShownPictures {
    pub(super) fn get(&self, url: &str) -> Option<&Picture> {
        self.pictures
            .iter()
            .find_map(|(shown, picture)| (shown == url).then_some(picture))
    }
}

#[derive(Default)]
pub(super) struct SurfacePictures(Vec<OpenPicture>);

struct OpenPicture {
    wanted: Wanted,
    read: Read,
    /// The last picture read, drawn on while the file is read again.
    image: Option<FeedImage>,
}

enum Read {
    Waiting,
    Running(ImageRead),
    Done,
    NoRoom,
}

impl Drop for OpenPicture {
    fn drop(&mut self) {
        if let Read::Running(read) = &self.read {
            read.abort();
        }
    }
}

impl SurfacePictures {
    /// Keeps the pictures of `wanted`, the newest surface's first, and notes
    /// which files to read.
    pub(super) fn keep(&mut self, wanted: Vec<Wanted>) {
        let mut before = std::mem::take(&mut self.0);
        for wanted in wanted {
            let known = before.iter().position(|open| {
                open.wanted.surface == wanted.surface && open.wanted.url == wanted.url
            });
            let mut image = None;
            if let Some(known) = known {
                let mut known = before.swap_remove(known);
                if known.wanted == wanted {
                    self.0.push(known);
                    continue;
                }
                image = known.image.take();
            }
            self.0.push(OpenPicture {
                read: Read::Waiting,
                wanted,
                image,
            });
        }
        if !before.is_empty() {
            for open in &mut self.0 {
                if matches!(open.read, Read::NoRoom) {
                    open.read = Read::Waiting;
                }
            }
        }
    }

    pub(super) fn has_pending(&self) -> bool {
        self.0
            .iter()
            .any(|open| matches!(open.read, Read::Waiting | Read::Running(_)))
    }

    /// Takes in finished reads and starts waiting ones, and says whether a
    /// surface now draws something else.
    pub(super) fn poll(&mut self, picker: &Picker) -> bool {
        let mut running = 0;
        let mut changed = false;
        for open in &mut self.0 {
            let Read::Running(read) = &mut open.read else {
                continue;
            };
            let Some(decoded) = finished_image_read(read) else {
                running += 1;
                continue;
            };
            open.read = Read::Done;
            // An unchanged file keeps what the terminal already has of it.
            if let (Some(image), Some(decoded)) = (&open.image, &decoded) {
                if image.shows(decoded) {
                    continue;
                }
            }
            open.image = decoded.map(|image| image.to_feed_image(picker));
            changed = true;
        }
        changed |= self.fit(MAX_MARKDOWN_IMAGE_CACHE_BYTES);
        for open in &mut self.0 {
            if running == MAX_CONCURRENT_IMAGE_READS {
                break;
            }
            if matches!(open.read, Read::Waiting) {
                open.read = Read::Running(spawn_image_read(open.wanted.path.clone()));
                running += 1;
            }
        }
        changed
    }

    /// Lets go of the last pictures that don't fit in `most` bytes, and says
    /// whether there were any.
    fn fit(&mut self, most: usize) -> bool {
        let mut held = 0;
        let mut let_go = false;
        for open in &mut self.0 {
            let bytes = open.image.as_ref().map_or(0, FeedImage::estimated_bytes);
            if held + bytes > most {
                open.image = None;
                open.read = Read::NoRoom;
                let_go = true;
            } else {
                held += bytes;
            }
        }
        let_go
    }

    /// What `surface` draws, or `None` when it names no file that can be read.
    pub(super) fn shown(&self, surface: &str, picker: &Picker) -> Option<Box<ShownPictures>> {
        let pictures: Vec<_> = self
            .0
            .iter()
            .filter(|open| open.wanted.surface == surface)
            .filter_map(|open| {
                let picture = match (&open.image, &open.read) {
                    (Some(image), _) => Picture::Ready(image.clone()),
                    (None, Read::Waiting | Read::Running(_)) => Picture::Reading,
                    (None, Read::NoRoom) => Picture::NoRoom,
                    (None, Read::Done) => return None,
                };
                Some((open.wanted.url.clone(), picture))
            })
            .collect();
        let font = picker.font_size();
        (!pictures.is_empty()).then(|| {
            Box::new(ShownPictures {
                cell: (font.width, font.height),
                pictures,
            })
        })
    }
}

/// The file `url` names. Unlike a reply's address, it may also hold the
/// picture itself, which is no file.
fn file(url: &str, cwd: &Path) -> Option<PathBuf> {
    if url.starts_with("data:") {
        return None;
    }
    resolve_markdown_image_path(url, cwd)
}

/// The pictures of files that `tree` draws, once each.
pub(super) fn wanted(
    surface: &str,
    call: &ToolCallId,
    tree: &SurfaceTree,
    cwd: &Path,
) -> Vec<Wanted> {
    let mut urls = Vec::new();
    tree.root.picture_urls(&mut urls);
    let mut wanted: Vec<Wanted> = Vec::with_capacity(urls.len());
    for url in urls {
        if wanted.iter().any(|other| other.url == url) {
            continue;
        }
        if let Some(path) = file(url, cwd) {
            wanted.push(Wanted {
                surface: surface.to_owned(),
                call: call.clone(),
                url: url.to_owned(),
                path,
            });
        }
    }
    wanted
}

#[cfg(test)]
#[path = "pictures_tests.rs"]
mod tests;
