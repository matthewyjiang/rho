use super::one_of;

// Covers: another account or channel changed than the one named, when names
// repeat or look like an id
// Owner: pure unit
#[test]
fn a_name_that_is_not_one_id_or_one_name_is_refused() {
    let all: Vec<_> = [("1", "john"), ("2", "sam"), ("3", "sam"), ("4", "1")]
        .map(|(id, name)| (id.to_owned(), name.to_owned()))
        .into();
    for (named, found) in [
        ("john", Some("1")),
        ("@john", Some("1")),
        ("#john", Some("1")),
        ("3", Some("3")),
        ("1", Some("1")),
        ("sam", None),
        ("jo", None),
        ("", None),
    ] {
        let one = one_of(&all, named, |(id, name)| (id, name)).ok();
        assert_eq!(one.map(|(id, _)| id.as_str()), found, "{named}");
    }
}
