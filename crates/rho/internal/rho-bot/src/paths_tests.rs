use pretty_assertions::assert_eq;

use super::*;

// Covers: after Rho 4.0 moved the first bot, its saved sessions open as
// ordinary ones, without the bot's limits, or as another bot's.
// Owner: pure unit
#[cfg(unix)]
#[test]
fn the_first_bot_is_known_where_rho_4_moved_it() {
    let temp = tempfile::tempdir().unwrap();
    let home = canonicalize(temp.path()).unwrap();
    let moved = home.join("bots/0c1f8a52-8f0e-4c55-9a53-1f1f4a3c2b10");
    let other = home.join("bots/7d0e4b1e-20a5-4c5b-8c39-64a1f5a2d3c4");
    std::fs::create_dir_all(moved.join("42")).unwrap();
    std::os::unix::fs::symlink(&moved, home.join("bot")).unwrap();

    let first = |place| Some((BotRoot::Legacy, place));
    assert_eq!(BotRoot::Legacy.folder(&home), moved);
    assert_eq!(bot_address(&moved, &home), first(BotPlace::Chat));
    assert_eq!(
        bot_address(&moved.join("42"), &home),
        first(BotPlace::Channel(42))
    );
    assert!(matches!(
        bot_address(&other, &home),
        Some((BotRoot::Named(_), BotPlace::Chat))
    ));
}
