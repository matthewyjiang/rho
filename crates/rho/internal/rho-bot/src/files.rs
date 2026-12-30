//! What a turn is shown of the files people attached: the images, made small
//! enough to stay in a conversation that goes on, or why one isn't there.

use std::{collections::HashMap, io::Cursor};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use image::{
    codecs::jpeg::JpegEncoder, error::LimitError, imageops, metadata::Orientation, DynamicImage,
    ImageDecoder as _, ImageError, ImageReader, Rgba, RgbaImage,
};
use rho_protocol::ContentBlock;
use rho_tools::{supported_image_mime_type, MAX_IMAGE_FILE_BYTES};

use rho_gateways::discord::{api::Api, wire::Attachment};

/// The most images one turn downloads.
//
// As many as Discord takes on one message, so those with an @ all fit. The
// first turn in a channel may read 1,000 messages, each with as many.
const MOST: usize = 10;

/// The longest side of an image as the model gets it, and the quality of its
/// JPEG.
//
// Measured with random letters: a 2,560 x 1,440 screenshot of 14-pixel text was
// read without a mistake, and at the 1,024 x 768 of `read_file` it wasn't. A
// phone's screenshot full of text takes 375 KB, and a photo 470 KB, 2.9 MB as
// PNG.
const SIDE: u32 = 1_568;
const QUALITY: u8 = 85;

/// The most an image may take once decoded, as for `read_file`. A phone's
/// photo of 24 megapixels takes 73 MB.
const MOST_DECODED: u64 = 80 * 1024 * 1024;

/// The most bytes of one JPEG.
//
// Rho's clients get a turn's images on one line, which holds 16 MiB
// (`MAX_LINE_BYTES`): ten of these take 14 MB there. The most detailed
// photo measured took 718 KB.
const MOST_SENT: usize = 1024 * 1024;

/// The files of the messages one turn reads.
pub(super) struct Files<'a> {
    pub(super) api: &'a Api,
    /// What was said of each image, by attachment.
    said: HashMap<String, String>,
    shown: Vec<ContentBlock>,
}

impl<'a> Files<'a> {
    pub(super) fn new(api: &'a Api) -> Self {
        Self {
            api,
            said: HashMap::new(),
            shown: Vec::new(),
        }
    }

    /// Shows the image `attachment` to the model, once. Says where it is, or
    /// why it isn't.
    pub(super) async fn show(&mut self, attachment: &Attachment) -> String {
        if let Some(said) = self.said.get(&attachment.id) {
            return said.clone();
        }
        let image = match self.said.len() {
            MOST.. => Err(format!("the limit is {MOST} images in one turn")),
            _ => download(self.api, attachment).await,
        };
        let said = match image {
            Ok(image) => {
                self.shown.push(image);
                format!("shown below, number {}", self.shown.len())
            }
            Err(why) => format!("not shown to you: {why}"),
        };
        self.said.insert(attachment.id.clone(), said.clone());
        said
    }

    /// The images shown, in the order of their numbers.
    pub(super) fn into_shown(self) -> Vec<ContentBlock> {
        self.shown
    }
}

async fn download(api: &Api, attachment: &Attachment) -> Result<ContentBlock, String> {
    if attachment.size > MAX_IMAGE_FILE_BYTES {
        return Err(format!(
            "it has {} bytes, and the limit is {MAX_IMAGE_FILE_BYTES}",
            attachment.size
        ));
    }
    let bytes = api.download(attachment, MAX_IMAGE_FILE_BYTES as usize);
    let bytes = bytes.await.ok_or("it could not be downloaded")?;
    if supported_image_mime_type(&bytes).is_none() {
        return Err("it is not a PNG, JPEG, GIF or WebP".to_owned());
    }
    let small = tokio::task::spawn_blocking(move || small_jpeg(&bytes)).await;
    let jpeg = match small {
        Ok(Ok(jpeg)) => jpeg,
        Ok(Err(ImageError::Limits(_))) => {
            return Err(format!(
                "it has too many pixels: decoded, the limit is {MOST_DECODED} bytes"
            ))
        }
        Ok(Err(_)) | Err(_) => return Err("it is damaged".to_owned()),
    };
    if jpeg.len() > MOST_SENT {
        return Err(format!(
            "it has too much detail: made smaller, the limit is {MOST_SENT} bytes"
        ));
    }
    Ok(ContentBlock::Image {
        data: STANDARD.encode(jpeg),
        mime_type: "image/jpeg".to_owned(),
    })
}

fn small_jpeg(bytes: &[u8]) -> image::ImageResult<Vec<u8>> {
    let reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut decoder = reader.into_decoder()?;
    if decoder.total_bytes() > MOST_DECODED {
        let kind = image::error::LimitErrorKind::InsufficientMemory;
        return Err(ImageError::Limits(LimitError::from_kind(kind)));
    }
    // A phone's photo can lie on its side, which only its metadata says.
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut image = DynamicImage::from_decoder(decoder)?;
    if image.width().max(image.height()) > SIDE {
        image = image.thumbnail(SIDE, SIDE);
    }
    image.apply_orientation(orientation);
    // A JPEG has no transparency, and would show what is under it as black.
    let mut page = RgbaImage::from_pixel(image.width(), image.height(), Rgba([255; 4]));
    imageops::overlay(&mut page, &image, 0, 0);
    let page = DynamicImage::ImageRgba8(page).into_rgb8();
    let mut jpeg = Cursor::new(Vec::new());
    page.write_with_encoder(JpegEncoder::new_with_quality(&mut jpeg, QUALITY))?;
    Ok(jpeg.into_inner())
}
