use std::fs;

use pretty_assertions::assert_eq;
use rho_sdk::CancellationToken;
use tempfile::TempDir;

use super::*;
use crate::{
    app::row_locations,
    session::{search_refresh::up_to_date, Session},
};

// Covers: an excerpt that searches a long transcript from its start; one that
// is lost once a new header has moved the lines; and one of a message that was
// taken back. Owner: search index excerpts.
#[test]
fn a_match_is_read_from_its_own_line() {
    let (root, cwd) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let session = Session::create_in_root(root.path(), cwd.path()).unwrap();
    for text in ["first", &"filler ".repeat(50_000), "needle"] {
        session.append_message(&Message::user_text(text)).unwrap();
    }
    let path = session.path().to_owned();
    // Or its tree in memory is asked, not the file.
    drop(session);
    let (connection, _) = up_to_date(
        root.path(),
        /*reconcile*/ false,
        row_locations,
        &CancellationToken::new(),
    )
    .unwrap();
    let find = "select rowid from evidence where evidence match 'needle'";
    let rowid = connection.query_row(find, [], |row| row.get(0)).unwrap();

    let saved = fs::read(&path).unwrap();
    let find = |text: &[u8]| {
        let found = saved.windows(text.len()).position(|found| found == text);
        found.unwrap()
    };
    let line_before = |at: usize| {
        let end = saved[..at].iter().rposition(|&byte| byte == b'\n');
        end.unwrap() + 1
    };
    let (long, last) = (
        line_before(find(b"filler filler")),
        line_before(find(b"needle")),
    );
    // A search from the start would take the long line for the match's.
    let mut in_place = saved.clone();
    let id = last + r#"{"type":"node","id":""#.len();
    let id_end = saved[id..].iter().position(|&byte| byte == b'"').unwrap();
    let decoy = &saved[last..=id + id_end];
    in_place[long..long + decoy.len()].copy_from_slice(decoy);
    let header = saved.iter().position(|&byte| byte == b'\n').unwrap() + 1;
    let moved = [&saved[..header], &b"\n".repeat(300), &saved[header..]].concat();

    for (case, transcript, expected) in [
        ("in place", &in_place[..], &["needle"][..]),
        ("moved", &moved, &["needle"]),
        ("taken back", &saved[..last], &[]),
    ] {
        fs::write(&path, transcript).unwrap();
        let shown = matched(&connection, &path, [Some(rowid), None]).unwrap();
        let shown: Vec<_> = shown.iter().map(|message| &message.text).collect();
        assert_eq!(shown, expected, "{case}");
    }
}
