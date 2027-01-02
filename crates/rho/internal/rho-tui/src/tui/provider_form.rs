//! The replaceable provider form shared by first run and `/login`. This view
//! sees only stable field IDs and public labels, never editor state or events.
use super::display_width;

#[derive(Clone)]
pub(super) struct ProviderForm {
    pub fields: Vec<String>,
    pub label_width: usize,
}

/// Resolve once when opening a form. The host binds controls, keyboard order
/// and pointer targets to this same arrangement, even after a resize.
pub(super) fn provider_form<'a>(fields: impl Iterator<Item = (&'a str, &'a str)>) -> ProviderForm {
    let mut label_width = 0;
    let fields = fields
        .map(|(id, label)| {
            label_width = label_width.max(display_width(label));
            id.to_owned()
        })
        .collect();
    ProviderForm {
        fields,
        label_width: label_width.max(display_width("API format")) + 2,
    }
}
