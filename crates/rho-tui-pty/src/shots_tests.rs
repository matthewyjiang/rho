use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::*;

// Covers: a phase that looks different in one binary only must not rename the
// pictures after it, or before and after no longer pair up.
// Owner: pty shots
#[test]
fn a_skipped_frame_keeps_the_names_of_later_ones() {
    let names = |frames: [&str; 4]| {
        let dir = TempDir::new().unwrap();
        let mut shots = Shots::new(dir.path());
        for (phase, frame) in ["spawn", "startup", "open/menu", "close"]
            .into_iter()
            .zip(frames)
        {
            let mut screen = ScreenModel::new(2, 10);
            screen.process(frame.as_bytes());
            shots.take(phase, &screen);
        }
        shots
            .written
            .unwrap()
            .into_iter()
            .map(|path| path.file_name().unwrap().to_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };

    assert_eq!(
        names(["", "a", "a", "b"]),
        ["01-startup.svg", "03-close.svg"]
    );
    assert_eq!(
        names(["", "a", "menu", "b"]),
        ["01-startup.svg", "02-open_menu.svg", "03-close.svg"]
    );
}
