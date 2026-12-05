use pretty_assertions::assert_eq;

use super::{check_push_key, PushContent, PushKeyError};

fn content() -> PushContent {
    PushContent::new("sess-1", 7, "Fix the flaky test", "Run `cargo test`?")
        .with_choices(vec!["Allow once".to_owned(), "Deny".to_owned()])
}

// Covers: a push key is accepted exactly when it is 32 bytes of unpadded
// base64url, the form a device registers.
// Owner: push payload (pure).
#[test]
fn a_push_key_is_32_bytes_of_unpadded_base64url() {
    let good = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    assert_eq!(
        [
            check_push_key(good),
            check_push_key(&format!("{good}=")),
            check_push_key(&good[..42]),
            check_push_key("+/+/AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"),
        ],
        [
            Ok(()),
            Err(PushKeyError),
            Err(PushKeyError),
            Err(PushKeyError)
        ]
    );
}

// Covers: content too large for a notification is cut, question first and
// then the title, never below their floors, never the session, request or
// choices, and gives up rather than exceed the bound; content that fits is
// left whole.
// Owner: push payload (pure).
#[test]
fn content_is_cut_question_first_to_fit() {
    let long = |n: usize| "é".repeat(n);
    let base = PushContent::new("sess-1", 7, long(300), long(3000))
        .with_choices(vec!["Allow once".to_owned(), "Deny".to_owned()]);
    let fitted = base
        .clone()
        .fit(2000)
        .expect("fits once the question is cut");
    assert!(serde_json::to_vec(&fitted).unwrap().len() <= 2000);
    assert_eq!(fitted.title, long(300));
    assert!(fitted.question.ends_with('…') && fitted.question.chars().count() > 40);

    let both = base.clone().fit(400).expect("fits once both are cut");
    assert!(serde_json::to_vec(&both).unwrap().len() <= 400);
    assert_eq!(both.question.chars().count(), super::MIN_QUESTION_CHARS);
    assert!(both.title.ends_with('…'));
    assert_eq!(
        (both.session.as_str(), both.request, both.choices.as_deref()),
        ("sess-1", 7, base.choices.as_deref())
    );

    assert_eq!(base.fit(100), None);
    assert_eq!(content().fit(4096), Some(content()));
}

// Covers: logging content never writes its title or question.
// Owner: push payload (pure).
#[test]
fn debug_leaves_the_text_out() {
    let debug = format!("{:?}", content());
    assert!(
        !debug.contains("flaky") && !debug.contains("cargo"),
        "{debug}"
    );
}

#[cfg(feature = "push-seal")]
mod sealed {
    use pretty_assertions::assert_eq;

    use super::content;
    use crate::{
        open_push, push_payload::seal::seal_push_deterministic, seal_push, PushContent,
        PushOpenError, PushSealError, SealedPush,
    };

    /// The device's X25519 key pair of RFC 9180's A.2.1 vector (skRm,
    /// pkRm), as unpadded base64url.
    const DEVICE_PRIVATE: &str = "gFeZHu-PHxrxj0qUkdFqHOMz9pXU24442nWXXER44Ps";
    const DEVICE_PUBLIC: &str = "QxDul9iMwfCIpVdsd6sM9cOseX89lROcbIS1QpxZZio";

    /// The sender's ephemeral key material, RFC 9180 A.2.1's ikmE.
    const IKM_E: &str = "kJqbNdPcRxOl5ypNonS1XT04IaN-XQmedKZH21g6kEs";

    // Covers: the published test vector: sealing the fixed content to the
    // fixed device key with the fixed ephemeral key gives the bytes
    // `docs/push.md` lists, which open back to the content. The iOS side
    // checks its opener against the same bytes.
    // Owner: push payload seal.
    #[test]
    fn the_published_vector_seals_and_opens() {
        use base64::Engine as _;
        let ikm = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(IKM_E)
            .unwrap();
        let sealed = seal_push_deterministic(DEVICE_PUBLIC, &content(), &ikm);
        let expected = SealedPush::new(VECTOR_ENC, VECTOR_CT);
        assert_eq!(
            serde_json::to_string(&content()).unwrap(),
            r#"{"v":1,"session":"sess-1","request":7,"title":"Fix the flaky test","question":"Run `cargo test`?","choices":["Allow once","Deny"]}"#
        );
        assert_eq!(sealed, expected);
        assert_eq!(open_push(DEVICE_PRIVATE, &sealed), Ok(content()));
    }

    /// The vector's `enc`: RFC 9180 A.2.1's pkEm, as ikmE derives it.
    const VECTOR_ENC: &str = "GvoI097AR6ZDiFFj8RgEdvp921TGqAKeoz-VeWvyrEo";
    /// The vector's `ct`, checked against an independent RFC 9180 opener.
    const VECTOR_CT: &str = "PqB1s_g5sVMKu7wj7HfXeLKKxpNqyfka1VljHmLY5lgmnXg8z5FcLo_WKffGYqO-RVRlGf4bPY9P1oBhlhG9AfQt00T6ODwv_irQ41t5OFwOoELnhdg2KxOFORt3CYxtg6wHkzuHrB0sMB0ux5LMzjg6FGiZ0yJ7tblq-ZWYR0y5cMPGwTXEqBfrgsToXy2BPtA";

    // Covers: a random seal opens only with the device's key, and refuses
    // an altered ciphertext, another key, a bad key and content of an
    // unknown version.
    // Owner: push payload seal.
    #[test]
    fn a_seal_opens_only_with_the_devices_key() {
        let sealed = seal_push(DEVICE_PUBLIC, &content()).unwrap();
        assert_eq!(open_push(DEVICE_PRIVATE, &sealed), Ok(content()));
        let mut altered = sealed.clone();
        altered.ct.replace_range(
            0..1,
            if altered.ct.starts_with('A') {
                "B"
            } else {
                "A"
            },
        );
        let other_private = "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE";
        let mut later = content();
        later.v = 2;
        let later = seal_push(DEVICE_PUBLIC, &later).unwrap();
        assert_eq!(
            [
                open_push(DEVICE_PRIVATE, &altered).err(),
                open_push(other_private, &sealed).err(),
                open_push("short", &sealed).err(),
                open_push(DEVICE_PRIVATE, &SealedPush::new("!", "!")).err(),
                open_push(DEVICE_PRIVATE, &later).err(),
            ],
            [
                Some(PushOpenError::Unauthentic),
                Some(PushOpenError::Unauthentic),
                Some(PushOpenError::Key),
                Some(PushOpenError::Malformed),
                Some(PushOpenError::Content),
            ]
        );
        assert_eq!(
            seal_push("short", &PushContent::new("s", 1, "t", "q")),
            Err(PushSealError::Key)
        );
    }
}
