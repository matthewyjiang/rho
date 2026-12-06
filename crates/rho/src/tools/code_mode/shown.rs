//! What a script's nested calls show besides text, which `codemode` passes
//! on as its own: clients find surfaces, browser tabs and MCP assets by
//! media type, not by tool name, and the model sees images wherever they
//! come from.

use rho_sdk::{
    model::ImageContent,
    tool::{ToolAsset, ToolMetadata},
};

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
/// that showed one last, since clients read one call's presentation (the
/// first surface, the first tab and its element), and every call's images,
/// in the order the calls returned them.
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
