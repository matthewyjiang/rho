use super::Entry;

impl super::App {
    pub(super) fn set_history_entries(&mut self, entries: Vec<Entry>) {
        self.retire_scrollback_document();
        self.hold_history_anchor();
        self.chat.set_entries(entries);
        self.chat.images_mut().clear();
    }
}
