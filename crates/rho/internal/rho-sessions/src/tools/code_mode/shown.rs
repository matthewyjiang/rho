//! What a script's nested calls show besides text, which `codemode` passes
//! on as its own: clients find surfaces, browser tabs and MCP assets by
//! media type, not by tool name, and the model sees images wherever they
//! come from.
//!
//! Clients get every surface, as each reaches one of `codemode`'s progress
//! reports, and the session saves them with the script's result, up to
//! [`MAX_SURFACE_BYTES`].

use rho_sdk::{
    model::ImageContent,
    tool::{ToolAsset, ToolError, ToolErrorKind, ToolMetadata},
};

use crate::session::tree::ShownSurface;

/// The most surface messages, in bytes of JSON, a script's `ui` calls may
/// show before the next one is refused. A tripwire: a script's 64 calls each
/// showing a whole board of ten items take about 1.1 MB.
pub(super) const MAX_SURFACE_BYTES: usize = 4 * 1024 * 1024;

/// The parts of a call's presentation clients show: its assets and notices.
#[derive(Clone, Default)]
struct Presentation {
    assets: Vec<ToolAsset>,
    notices: Vec<String>,
}

impl Presentation {
    fn of(metadata: &ToolMetadata) -> Self {
        Self {
            assets: metadata.assets().to_vec(),
            notices: metadata.presentation_notices().to_vec(),
        }
    }

    fn is_empty(&self) -> bool {
        self.assets.is_empty() && self.notices.is_empty()
    }
}

/// What a script's nested calls showed so far: the presentation of the call
/// that showed one last, since clients read one presentation at a time (the
/// first tab and its element), and every call's images, in the order the
/// calls returned them. Surfaces are apart, in [`ShownSurfaces`].
#[derive(Default)]
pub(super) struct Shown {
    latest: Presentation,
    images: Vec<ImageContent>,
}

impl Shown {
    /// Takes in a nested call's progress or output presentation; one that
    /// shows nothing leaves the last one in place.
    pub(super) fn present(&mut self, metadata: &ToolMetadata) {
        let presentation = Presentation::of(metadata);
        if !presentation.is_empty() {
            self.latest = presentation;
        }
    }

    pub(super) fn add_images(&mut self, images: &[ImageContent]) {
        self.images.extend_from_slice(images);
    }

    /// The presentation to show on `codemode`'s progress or output.
    pub(super) fn metadata(&self) -> ToolMetadata {
        let Presentation { assets, notices } = self.latest.clone();
        let metadata = assets
            .into_iter()
            .fold(ToolMetadata::new(), ToolMetadata::asset);
        notices
            .into_iter()
            .fold(metadata, ToolMetadata::presentation_notice)
    }

    pub(super) fn into_images(self) -> Vec<ImageContent> {
        self.images
    }
}

/// The surfaces a script's `ui` calls showed.
#[derive(Default)]
pub(super) struct ShownSurfaces {
    /// The calls that showed one, each with its surface.
    calls: Vec<(String, String)>,
    /// How many bytes their messages take.
    bytes: usize,
}

impl ShownSurfaces {
    pub(super) fn present(&mut self, shown: &ShownSurface) {
        // A call that waited reports its surface again as it returns.
        if self.calls.iter().all(|(call, _)| *call != shown.call) {
            self.bytes += rho_tools::json_len(&shown.messages).unwrap_or_default();
            self.calls.push((shown.call.clone(), shown.surface.clone()));
        }
    }

    /// Why the script may show no more surfaces, once it may not.
    pub(super) fn refused(&self) -> Option<String> {
        (self.bytes >= MAX_SURFACE_BYTES).then(|| {
            format!(
                "this script's surfaces take {} bytes; the limit is {MAX_SURFACE_BYTES} for one \
                 script. Show more from another script",
                self.bytes
            )
        })
    }

    /// How the script's call ends once it is cancelled. The user saw the
    /// surfaces the script showed, so then it fails with a result that says
    /// so, as a `ui` call that waited does: an interrupted call reads as one
    /// that never ran, and the session saves nothing it showed.
    pub(super) fn cancelled(&self) -> ToolError {
        let mut surfaces: Vec<&str> = Vec::new();
        for (_, surface) in &self.calls {
            if !surfaces.contains(&surface.as_str()) {
                surfaces.push(surface);
            }
        }
        if surfaces.is_empty() {
            return ToolError::cancelled();
        }
        ToolError::new(
            ToolErrorKind::Execution,
            format!(
                "script failed: the turn was cancelled after the script showed surface `{}`",
                surfaces.join("`, `")
            ),
        )
    }
}
