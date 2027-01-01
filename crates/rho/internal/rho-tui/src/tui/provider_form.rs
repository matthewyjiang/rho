//! The named default provider form. A layout places stable public controls;
//! it never receives an editor, a secret, or input events.
use rho_tui_parts::Field;

pub(super) struct ProviderForm {
    pub fields: Vec<Field<String>>,
}

impl ProviderForm {
    /// The default view keeps the daemon's field order. Another layout can
    /// reorder the same parts by ID without changing the host's bindings.
    pub fn new(fields: Vec<Field<String>>) -> Self {
        Self { fields }
    }
}
