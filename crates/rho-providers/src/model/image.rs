pub use crate::provider_backend::ImageContent;

/// The image's type and size, as its label shows it. The size comes from
/// the padded base64's length, so a label never decodes the image, which a
/// queued prompt's label does on every paint.
pub fn image_summary(image: &ImageContent) -> String {
    let padding = image
        .data
        .bytes()
        .rev()
        .take_while(|&byte| byte == b'=')
        .count();
    let bytes = (image.data.len() / 4 * 3).saturating_sub(padding.min(2));
    format!("{} {}", image.mime_type, format_bytes(bytes))
}

fn format_bytes(bytes: usize) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}
