//! The named Rust layout shared by first run and `/login`. Resolve the order
//! once when a form opens. Its only inputs are IDs, never editor projections.

#[derive(Clone)]
pub(super) struct ProviderForm {
    pub fields: Vec<String>,
}

impl ProviderForm {
    /// Keep the daemon's order by default. A replacement can move parts by
    /// stable ID without changing tab order independently of presentation.
    pub fn default(fields: impl Iterator<Item = String>) -> Self {
        Self {
            fields: fields.collect(),
        }
    }
}
