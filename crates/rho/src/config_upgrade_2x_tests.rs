use std::path::Path;

use pretty_assertions::assert_eq;
use rho_providers::credentials::{CredentialStoreBackend, WebSearchCredential};

use super::{upgrade_2x, Upgraded};
use crate::{
    config::{Config, StreamingMode},
    keybindings::{EditingMode, Keybindings},
    permission::PermissionMode,
    settled_file::clock,
    tui::TuiSettings,
};

/// A `config.toml` as rho 2.x saved it: every group, every key.
const SAVED_BY_2X: &str = r#"[model]
provider = "openai"
model = "gpt-5.5"
auth = "api-key"
reasoning = "medium"
fast_mode = false
favorite_models = []

[display]
show_reasoning_output = false
zen_mode = true
output_streaming = "paragraph"
theme = "nord"
max_tool_output_lines = 25
prompt_history_limit = 500
cache_miss_notices = true
show_header_hints = false
notifications = false

[output]
max_output_bytes = 51200

[compaction]
auto_compact = true
compact_threshold_percent = 80
compact_target_percent = 40

[web_search]
mode = "auto"
backend = "openai"

[behavior]
check_for_updates = false
enable_subagents = true
agent_concurrency = 10
advisor_mode = false
workspace_rewind = true
keep_cache_warm = false
edit_tool = "auto"
permission_mode = "plan"
credential_store = "file"
rtk = true
inline_shell = "bash"

[keybindings]
editing_mode = "vim"
search_prompt_history = "ctrl+r"
search_transcript = "ctrl+f"
open_editor = "ctrl+g"
jump_to_bottom = "ctrl+end"
toggle_tool_output = "ctrl+o"
cycle_streaming_mode = "alt+s"
cycle_permission_mode = "alt+m"
insert_newline = "ctrl+j"
queue_prompt = "alt+q"
paste_image = "ctrl+v"
edit_pending_input = "alt+up"
manage_pending_input = "alt+p"
cycle_pinned_model = "ctrl+p"
cycle_pinned_model_back = "ctrl+shift+p"
undo = "ctrl+u"
redo = "ctrl+shift+z"

[prompt_templates]
"#;

fn write(dir: &Path, relative: &str, text: &str) {
    let path = dir.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn read(dir: &Path, relative: &str) -> Option<String> {
    std::fs::read_to_string(dir.join(relative)).ok()
}

/// Upgrades the home at `dir`, failing the test if it holds secrets.
fn upgrade(dir: &Path) -> Option<Upgraded> {
    upgrade_2x(&dir.join("config.toml"), dir, |_, _| {
        panic!("this home holds no plaintext key")
    })
    .unwrap()
}

// Covers: a home rho 2.x saved loads on 3.0, with the display, update-check
// and keybinding values it held read from their 3.0 files, the original
// kept, and nothing left for a second start to do.
// Owner: config upgrade
#[test]
fn a_home_saved_by_2x_loads_with_its_settings() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "config.toml", SAVED_BY_2X);

    let upgraded = upgrade(dir.path()).expect("the file holds 2.x keys");

    let mut keybindings = toml::from_str::<Keybindings>(
        "queue_prompt = \"alt+q\"\nmanage_pending_input = \"alt+p\"\nundo = \"ctrl+u\"\n",
    )
    .unwrap();
    keybindings.editing_mode = EditingMode::Vim;
    let config = Config::load(Some(dir.path().join("config.toml"))).unwrap();
    assert_eq!(
        (
            TuiSettings::load(dir.path()).unwrap(),
            config.permission_mode,
            config.credential_store,
            std::fs::read_to_string(&upgraded.backup).unwrap(),
            upgraded.backup,
        ),
        (
            TuiSettings {
                zen_mode: true,
                show_reasoning_output: false,
                output_streaming: StreamingMode::Paragraph,
                show_header_hints: false,
                notifications: false,
                // 2.x had none.
                window_title: true,
                cache_miss_notices: true,
                max_tool_output_lines: 25,
                prompt_history_limit: 500,
                check_for_updates: false,
                theme: "nord".into(),
                keybindings,
                minimal_mode: false,
                icons: crate::config::IconMode::Auto,
            },
            PermissionMode::Plan,
            Some(CredentialStoreBackend::File),
            SAVED_BY_2X.to_owned(),
            dir.path().join("config.toml.2x.bak"),
        )
    );

    let after_first = read(dir.path(), "config.toml");
    assert_eq!(
        (upgrade(dir.path()), read(dir.path(), "config.toml")),
        (None, after_first)
    );
}

// Covers: a value the 3.0 files already hold is not overwritten by the 2.x
// one and is reported under the 2.x key the user wrote, unless both agree;
// a file the upgrade rewrites is copied first, and an older backup is never
// replaced.
// Owner: config upgrade
#[test]
fn values_in_the_3_0_files_win_and_rewritten_files_are_backed_up() {
    let dir = tempfile::tempdir().unwrap();
    let config = "[display]\ntheme = \"nord\"\nzen_mode = false\nshow_header_hints = false\n\n[keybindings]\nundo = \"ctrl+u\"\nredo = \"ctrl+y\"\n";
    write(dir.path(), "config.toml", config);
    write(dir.path(), "config.toml.2x.bak", "an earlier backup\n");
    // `redo` is as an interrupted upgrade left it: already the 2.x value.
    write(
        dir.path(),
        "tui.toml",
        "theme = \"dracula\"\n\n[keybindings]\nundo = \"ctrl+x\"\nredo = \"ctrl+y\"\n",
    );
    write(dir.path(), "clients/tui.toml", "# mine\nzen_mode = true\n");

    let upgraded = upgrade(dir.path()).expect("the file holds 2.x keys");

    assert_eq!(
        (
            upgraded.already_set,
            upgraded.backup,
            read(dir.path(), "config.toml.2x.bak.1"),
            read(dir.path(), "config.toml.2x.bak"),
            read(dir.path(), "tui.toml"),
            read(dir.path(), "tui.toml.2x.bak"),
            read(dir.path(), "clients/tui.toml"),
            read(dir.path(), "clients/tui.toml.2x.bak"),
        ),
        (
            vec![
                "display.zen_mode".to_owned(),
                "display.theme".to_owned(),
                "keybindings.undo".to_owned(),
            ],
            dir.path().join("config.toml.2x.bak.1"),
            Some(config.to_owned()),
            Some("an earlier backup\n".to_owned()),
            Some(
                "theme = \"dracula\"\n\n[keybindings]\nundo = \"ctrl+x\"\nredo = \"ctrl+y\"\n"
                    .to_owned()
            ),
            None,
            Some("# mine\nzen_mode = true\nshow_header_hints = false\n".to_owned()),
            Some("# mine\nzen_mode = true\n".to_owned()),
        )
    );
}

// Covers: plaintext web-search keys go to the store the file selects and
// leave the 3.0 file whatever the store answers: a refusal is reported and
// does not stop the upgrade, and a key the store kept over the 2.x one is
// reported as ignored, not as moved.
// Owner: config upgrade
#[test]
fn web_search_keys_leave_the_file_whatever_the_store_answers() {
    type Answer = fn() -> anyhow::Result<Vec<WebSearchCredential>>;
    let cases: [(&str, Answer, Option<&str>, &[&str]); 2] = [
        (
            "refused",
            || anyhow::bail!("store is locked"),
            Some("store is locked"),
            &[],
        ),
        (
            "another key stored",
            || Ok(vec![WebSearchCredential::Exa]),
            None,
            &["web_search_exa_api_key"],
        ),
    ];
    for (name, answer, secrets_error, already_set) in cases {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            "config.toml",
            "web_search_exa_api_key = \"exa-key\"\n\n[behavior]\ncredential_store = \"file\"\n",
        );

        let mut asked = None;
        let upgraded = upgrade_2x(
            &dir.path().join("config.toml"),
            dir.path(),
            |backend, keys| {
                asked = Some((backend, keys.to_vec()));
                answer()
            },
        )
        .unwrap()
        .expect("the file holds 2.x keys");

        assert_eq!(
            (
                asked,
                upgraded.secrets_error.as_deref(),
                upgraded.already_set,
                read(dir.path(), "config.toml"),
            ),
            (
                Some((
                    Some(CredentialStoreBackend::File),
                    vec![(WebSearchCredential::Exa, "exa-key".to_owned())],
                )),
                secrets_error,
                already_set.iter().map(|key| (*key).to_owned()).collect(),
                Some("\n[behavior]\ncredential_store = \"file\"\n".to_owned()),
            ),
            "{name}"
        );
    }
}

// Covers: only 2.x keys are rewritten. A key neither version knows is left
// for loading to refuse, in a 3.0 file and in a 2.x one alike.
// Owner: config upgrade
#[test]
fn unknown_keys_still_fail_the_load() {
    for (name, config, upgrades) in [
        ("3.0 file", "[behavior]\npermision_mode = \"plan\"\n", false),
        (
            "2.x file",
            "[display]\nzen_mode = true\n\n[behavior]\npermision_mode = \"plan\"\n",
            true,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "config.toml", config);
        assert_eq!(upgrade(dir.path()).is_some(), upgrades, "{name}");
        let path = dir.path().join("config.toml");
        let line = std::fs::read_to_string(&path)
            .unwrap()
            .lines()
            .position(|line| line.starts_with("permision_mode"))
            .unwrap()
            + 1;
        let error = Config::load(Some(path)).unwrap_err();
        assert_eq!(
            error.root_cause().to_string(),
            format!("unknown key `behavior.permision_mode` (line {line}, column 1)"),
            "{name}"
        );
    }
}

// Covers: a 2.x file caught cut off in a save is upgraded once whole, rather
// than saved without its last settings, and a file with nothing to upgrade
// holds up no command, whatever is saving it.
// Owner: 2.x config upgrade.
#[test]
fn a_config_being_saved_is_upgraded_whole_and_only_when_from_2x() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("config.toml");
    let (cut, _) = SAVED_BY_2X.split_once("[behavior]").unwrap();
    std::fs::write(&path, cut).unwrap();
    let (saving, mut finished) = (path.clone(), false);
    clock::on_pause(move |_| {
        if !std::mem::replace(&mut finished, true) {
            std::fs::write(&saving, SAVED_BY_2X).unwrap();
        }
    });
    assert!(upgrade(home.path()).is_some());
    clock::on_pause(|_| panic!("rho wrote the file itself, or nothing is to upgrade"));
    assert_eq!(
        Config::load(Some(path.clone())).unwrap().permission_mode,
        PermissionMode::Plan
    );

    std::fs::write(&path, "[web_search]\nmode = \"off\"\n").unwrap();
    assert!(upgrade(home.path()).is_none());
    // Cut inside a character.
    std::fs::write(&path, b"# caf\xc3").unwrap();
    assert!(upgrade(home.path()).is_none());
}

// Covers: an edit saved while the upgrade runs is not replaced by it.
// Owner: config upgrade
#[test]
fn an_edit_saved_during_the_upgrade_stays() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "config.toml",
        "web_search_exa_api_key = \"exa-key\"\n",
    );
    let edited = "web_search_exa_api_key = \"my-key\"\n";

    let upgraded = upgrade_2x(&dir.path().join("config.toml"), dir.path(), |_, _| {
        write(dir.path(), "config.toml", edited);
        Ok(Vec::new())
    });

    assert_eq!(
        (
            upgraded.is_err(),
            read(dir.path(), "config.toml").as_deref()
        ),
        (true, Some(edited))
    );
}

// Covers: two rho processes that upgrade the same file at once both start.
// Owner: config upgrade
#[test]
fn an_upgrade_finished_by_another_rho_is_as_good() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    write(
        dir.path(),
        "config.toml",
        "web_search_exa_api_key = \"exa-key\"\n",
    );

    let upgraded = upgrade_2x(&path, dir.path(), |_, _| {
        upgrade_2x(&path, dir.path(), |_, _| Ok(Vec::new())).unwrap();
        Ok(Vec::new())
    });

    assert!(upgraded.unwrap().is_some());
}

/// A home whose `config.toml` holds `text` and links into a folder that
/// lets nobody write.
#[cfg(unix)]
struct Linked {
    home: tempfile::TempDir,
    store: tempfile::TempDir,
}

#[cfg(unix)]
impl Linked {
    fn holding(text: &str) -> Self {
        let linked = Self {
            home: tempfile::tempdir().unwrap(),
            store: tempfile::tempdir().unwrap(),
        };
        write(linked.store.path(), "config.toml", text);
        let target = linked.store.path().join("config.toml");
        std::os::unix::fs::symlink(target, linked.config()).unwrap();
        linked.set_mode(0o555);
        linked
    }

    fn config(&self) -> std::path::PathBuf {
        self.home.path().join("config.toml")
    }

    fn set_mode(&self, mode: u32) {
        use std::{fs::Permissions, os::unix::fs::PermissionsExt};

        std::fs::set_permissions(self.store.path(), Permissions::from_mode(mode)).unwrap();
    }
}

// Covers: a 2.x config that cannot be written does not stop rho: every start
// uses its settings, the permission mode first, and says in one line that
// they were not saved, without a note for the TUI. The file stays as it is
// until rho can write it, and the next save of a setting then saves the
// upgrade with it.
// Owner: config upgrade
#[cfg(unix)]
#[test]
fn a_config_that_cannot_be_written_is_upgraded_in_memory() {
    let original = format!("# kept in a read-only folder\n{SAVED_BY_2X}");
    let linked = Linked::holding(&original);
    let (home, path) = (linked.home.path(), linked.config());

    for _ in 0..2 {
        let upgraded = upgrade(home).expect("the file still holds 2.x keys");
        assert_eq!(upgraded.notice(&path).len(), 1);
    }
    let config = Config::load(Some(path.clone())).unwrap();
    let refused = Config::edit(&path, |config| config.rtk = false).is_err();
    let unchanged = Config::edit(&path, |_| ()).is_ok();
    linked.set_mode(0o755);
    assert_eq!(
        (config.permission_mode, refused, unchanged),
        (PermissionMode::Plan, true, true)
    );
    assert!(TuiSettings::load(home).unwrap().zen_mode);
    assert_eq!(crate::config::take_upgrade_note(home), None);
    assert_eq!(
        read(linked.store.path(), "config.toml").as_deref(),
        Some(original.as_str())
    );

    Config::edit(&path, |config| config.rtk = false).unwrap();
    assert!(upgrade(home).is_none());
    let config = Config::load(Some(path)).unwrap();
    assert_eq!(
        (config.permission_mode, config.rtk),
        (PermissionMode::Plan, false)
    );
    assert_eq!(
        read(home, "config.toml.2x.bak").as_deref(),
        Some(original.as_str())
    );
}

// Covers: a web-search key the credential store refuses is named at every
// start on such a config, since web search then goes without it.
// Owner: config upgrade
#[cfg(unix)]
#[test]
fn an_unsaved_upgrade_still_says_which_keys_were_not_stored() {
    let linked = Linked::holding("web_search_exa_api_key = \"exa-key\"\n# linked\n");
    let path = linked.config();
    let upgraded = upgrade_2x(&path, linked.home.path(), |_, _| {
        anyhow::bail!("no keyring here")
    });
    linked.set_mode(0o755);
    let notice = upgraded.unwrap().unwrap().notice(&path);
    assert_eq!(notice.len(), 2);
    assert!(notice[1].contains("web_search_exa_api_key"), "{notice:?}");
}

// Covers: without a backup of the 2.x file, or with a TUI file that cannot be
// written, rho does not go on in memory: a later save would replace the only
// copy of what those hold.
// Owner: config upgrade
#[cfg(unix)]
#[test]
fn an_upgrade_that_would_lose_settings_stops() {
    use std::{fs::Permissions, os::unix::fs::PermissionsExt};

    let no_backup = |home: &Path| std::fs::create_dir(home.join("config.toml.2x.bak")).unwrap();
    let no_tui_file = |home: &Path| {
        std::fs::create_dir(home.join("clients")).unwrap();
        std::fs::set_permissions(home.join("clients"), Permissions::from_mode(0o555)).unwrap();
    };
    for block in [&no_backup as &dyn Fn(&Path), &no_tui_file] {
        let linked = Linked::holding(SAVED_BY_2X);
        let home = linked.home.path();
        block(home);

        let upgraded = upgrade_2x(&linked.config(), home, |_, _| Ok(Vec::new()));

        linked.set_mode(0o755);
        assert_eq!(
            (upgraded.is_err(), read(home, "config.toml").as_deref()),
            (true, Some(SAVED_BY_2X))
        );
    }
}
