use super::{numbered, safe_name, NAME_LIMIT};
use pretty_assertions::assert_eq;

// Covers: a name a site chooses cannot leave the directory, hide itself or
// its real extension, name a Windows device or an alternate stream, run
// something when a shell reads it, or be too long to save; what is harmless
// in it, spaces and other scripts included, stays.
// Owner: browser download names
#[test]
fn a_sites_name_becomes_a_plain_file_name() {
    let cases = [
        ("report (final).pdf", "report (final).pdf"),
        ("résumé 履歴.tar.gz", "résumé 履歴.tar.gz"),
        ("../../.ssh/authorized_keys", "authorized_keys"),
        ("C:\\Windows\\evil.dll", "evil.dll"),
        ("..", "download"),
        ("", "download"),
        ("\u{202e}\u{200b}", "download"),
        (".bashrc", "bashrc"),
        (" . .profile", "profile"),
        ("-rf", "rf"),
        ("invoice\u{202e}fdp.exe", "invoicefdp.exe"),
        ("a\nb\u{0}\u{1b}[2Jc.txt", "ab[2Jc.txt"),
        ("notes.txt:hidden.exe", "notes.txt_hidden.exe"),
        ("setup.exe. . ", "setup.exe"),
        ("CON", "_CON"),
        ("con .txt", "_con .txt"),
        ("lpt¹.log", "_lpt¹.log"),
        ("console.log", "console.log"),
        (
            "a\u{201d} (calc) \u{2019}%PATH%.txt",
            "a_ (calc) __PATH_.txt",
        ),
        ("$(id)`id`\";id&'.sh", "_(id)_id___id__.sh"),
    ];
    let named: Vec<_> = cases
        .iter()
        .map(|(suggested, _)| (*suggested, safe_name(suggested)))
        .collect();
    let expected: Vec<_> = cases
        .iter()
        .map(|(suggested, name)| (*suggested, (*name).to_owned()))
        .collect();
    assert_eq!(named, expected);
}

// Covers: a long name is cut within the limit at a character, keeping an
// extension but not a "extension" that is most of the name, and a number
// goes before the extension.
// Owner: browser download names
#[test]
fn a_long_name_keeps_its_extension() {
    let long = safe_name(&format!("{}.pdf", "é".repeat(200)));
    let device = safe_name(&format!("CON{}x.txt", " ".repeat(200)));
    let all_extension = safe_name(&format!("a.{}", "x".repeat(400)));
    assert_eq!(
        (
            long.len() <= NAME_LIMIT,
            long.ends_with("é.pdf"),
            all_extension.len(),
            device,
            numbered("a.tar.gz", 2),
            numbered("Makefile", 1),
        ),
        (
            true,
            true,
            NAME_LIMIT,
            "_CON.txt".to_owned(),
            "a.tar (2).gz".to_owned(),
            "Makefile (1)".to_owned(),
        )
    );
}
