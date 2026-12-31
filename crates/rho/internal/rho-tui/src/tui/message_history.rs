use super::Entry;

impl super::App {
    pub(super) fn set_history_entries(&mut self, entries: Vec<Entry>) {
        self.retire_scrollback_document();
        self.hold_history_anchor();
        self.history.set_entries(entries);
        self.history.images_mut().clear();
    }
}
