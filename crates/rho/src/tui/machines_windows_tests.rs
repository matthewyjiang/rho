use std::path::PathBuf;

use pretty_assertions::assert_eq;

use super::folders;

// Covers: on Windows, a machine is let into exactly the folders typed: a
// `\` separates folders in and out of quotes, and a line that isn't only
// full paths is refused whole, not cut to a folder that holds the one meant.
// Owner: the Machines page's input.
#[test]
fn typed_folders_are_those_folders_or_refused() {
    for (text, typed) in [
        (r"C:\Users\me\proj", vec![r"C:\Users\me\proj"]),
        (r"C:/Users/me/proj", vec![r"C:\Users\me\proj"]),
        (r#""C:\lab runs""#, vec![r"C:\lab runs"]),
        (r"'C:\lab runs'", vec![r"C:\lab runs"]),
        (r#""C:\lab runs\""#, vec![r"C:\lab runs"]),
        (r#"C:\proj "D:\lab runs""#, vec![r"C:\proj", r"D:\lab runs"]),
    ] {
        let typed: Vec<_> = typed.into_iter().map(PathBuf::from).collect();
        assert_eq!(folders(text), Ok(typed), "{text}");
    }
    for refused in [
        r"C:\lab runs",
        r"C:\lab\ runs",
        r#""C:\lab runs"#,
        r"C:lab",
        r"\lab",
        r"lab\runs",
    ] {
        assert!(folders(refused).is_err(), "{refused}");
    }
}
