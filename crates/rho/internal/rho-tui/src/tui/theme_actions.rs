use super::{client_settings, theme::Theme, theme_picker, App, ComposerMode, UiPicker};

impl App {
    pub(super) fn open_theme_picker(&mut self) -> anyhow::Result<()> {
        self.open_theme_picker_with(|app, picker| {
            app.input_ui.set_composer(ComposerMode::Picker(picker));
        })
    }

    pub(super) fn open_theme_picker_from_config(&mut self) -> anyhow::Result<()> {
        self.open_theme_picker_with(|app, picker| {
            app.open_child_picker(picker);
        })
    }

    fn open_theme_picker_with(
        &mut self,
        attach: impl FnOnce(&mut Self, UiPicker),
    ) -> anyhow::Result<()> {
        let picker = theme_picker::theme_picker(&self.info.services.settings.theme);
        if let Some(item) = picker.selected_item() {
            Theme::preview(&item.value);
        }
        attach(self, picker);
        self.set_status("preview themes · Enter applies");
        Ok(())
    }

    /// Preview the highlighted theme row after selection changes (not during draw).
    /// Uses schemes retained in the picker catalog when the picker was opened.
    pub(super) fn preview_selected_theme_if_active(&mut self) {
        let ComposerMode::Picker(picker) = self.input_ui.composer() else {
            return;
        };
        if !picker.is_theme() {
            return;
        }
        let Some(item) = picker.selected_item() else {
            return;
        };
        if Theme::active_id() != item.value {
            Theme::preview(&item.value);
        }
    }

    /// Leave the theme picker without applying: restore committed colors.
    pub(super) fn cancel_theme_preview(&self) {
        Theme::cancel_preview();
        Theme::clear_picker_catalog();
    }

    /// Applies the picked theme; `false` for one whose file does not load,
    /// which leaves the picker open on why.
    pub(super) fn apply_theme(&mut self, id: &str) -> bool {
        if Theme::problem(id).is_some() {
            return false;
        }
        self.info.services.settings.theme = id.to_string();
        Theme::apply_committed(id);
        Theme::clear_picker_catalog();
        true
    }

    /// Saves the theme in force to `~/.rho/tui.toml`. One that cannot be
    /// saved stays for this run.
    pub(super) fn save_theme(&mut self) {
        let id = self.info.services.settings.theme.clone();
        let saved = rho_other_agents::paths::rho_dir()
            .and_then(|rho_dir| client_settings::save_theme(&rho_dir, &id));
        match saved {
            Ok(()) => {
                let label = theme_picker::label_for_theme_id(&id);
                self.set_status(format!("theme: {label}"));
            }
            Err(error) => {
                self.set_status("theme applies to this run only");
                self.show_settings_error(format!(
                    "could not save the theme, so it lasts for this run: {error:#}"
                ));
            }
        }
    }
}
