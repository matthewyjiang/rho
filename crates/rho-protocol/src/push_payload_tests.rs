use pretty_assertions::assert_eq;

use super::{
    check_push_key, check_push_token, PushContent, PushKeyError, PushTokenError, SurfacePushContent,
};

/// The fingerprint of the vector's ask, `Run cargo test` in `/repo`, as the
/// daemon makes it.
const FINGERPRINT: &str = "EcYTbjOkUQSGXUGCQXDDTg";

fn fingerprint() -> super::AskFingerprint {
    super::AskFingerprint::new(FINGERPRINT)
}

fn content() -> PushContent {
    PushContent::new(
        crate::SessionId::new("sess-1"),
        crate::InputRequestId(7),
        fingerprint(),
        "Fix the flaky test",
        "Run `cargo test`?",
    )
    .with_choices(vec!["Allow once".to_owned(), "Deny".to_owned()])
}

fn surface_content() -> SurfacePushContent {
    SurfacePushContent::new(
        crate::SessionId::new("sess-1"),
        "Fix the flaky test",
        "Which store?",
    )
}

// Covers: each content's JSON, which devices in the field read and no
// schema check guards, so a change to the shared code or a new field must
// not alter what an earlier app opens; and version 2 names no request.
// Owner: push payload (pure).
#[test]
fn each_contents_json_is_what_devices_read() {
    let request = r#"{"v":1,"session":"sess-1","request":7,"fingerprint":"EcYTbjOkUQSGXUGCQXDDTg","title":"Fix the flaky test","question":"Run `cargo test`?","choices":["Allow once","Deny"]}"#;
    let surface =
        r#"{"v":2,"session":"sess-1","title":"Fix the flaky test","question":"Which store?"}"#;
    assert_eq!(serde_json::to_string(&content()).unwrap(), request);
    assert_eq!(serde_json::to_string(&surface_content()).unwrap(), surface);
    assert_eq!(
        serde_json::from_str::<PushContent>(request).unwrap(),
        content()
    );
    assert_eq!(
        serde_json::from_str::<SurfacePushContent>(surface).unwrap(),
        surface_content()
    );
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

// Covers: a push token is accepted exactly when it is 1 to 512 ASCII
// letters, digits, `-` or `_`, so it can't change a sender's URL path.
// Owner: push payload (pure).
#[test]
fn a_push_token_is_1_to_512_url_path_safe_bytes() {
    let longest = "a".repeat(512);
    assert_eq!(
        [
            check_push_token("0f3A-b_9"),
            check_push_token(&longest),
            check_push_token(""),
            check_push_token(&format!("{longest}a")),
            check_push_token("ab/../cd"),
            check_push_token("ab%2F"),
            check_push_token("ab cd"),
            check_push_token("é"),
        ],
        [
            Ok(()),
            Ok(()),
            Err(PushTokenError),
            Err(PushTokenError),
            Err(PushTokenError),
            Err(PushTokenError),
            Err(PushTokenError),
            Err(PushTokenError),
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
    let base = PushContent::new(
        crate::SessionId::new("sess-1"),
        crate::InputRequestId(7),
        fingerprint(),
        long(300),
        long(3000),
    )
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
        (
            both.session.as_str(),
            both.request.0,
            both.fingerprint.as_str(),
            both.choices.as_deref()
        ),
        ("sess-1", 7, FINGERPRINT, base.choices.as_deref())
    );

    assert_eq!(base.fit(100), None);
    assert_eq!(content().fit(4096), Some(content()));
}

// Covers: logging content never writes its title or question.
// Owner: push payload (pure).
#[test]
fn debug_leaves_the_text_out() {
    let debug = format!("{:?} {:?}", content(), surface_content());
    assert!(
        !debug.contains("flaky") && !debug.contains("cargo") && !debug.contains("store"),
        "{debug}"
    );
}

#[cfg(feature = "push-seal")]
mod sealed {
    use pretty_assertions::assert_eq;

    use super::{content, surface_content};
    use crate::{
        open_push, open_surface_push, push_payload::seal::seal_with_rng, seal_push,
        seal_surface_push, PushContent, PushOpenError, PushSealError, SealedPush,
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
        let sealed = seal_with_rng(DEVICE_PUBLIC, &content(), &mut FixedRng::new(&ikm)).unwrap();
        let expected = SealedPush::new(VECTOR_ENC, VECTOR_CT);
        assert_eq!(sealed, expected);
        assert_eq!(open_push(DEVICE_PRIVATE, &sealed), Ok(content()));
    }

    /// The vector's `enc`: RFC 9180 A.2.1's pkEm, as ikmE derives it.
    const VECTOR_ENC: &str = "GvoI097AR6ZDiFFj8RgEdvp921TGqAKeoz-VeWvyrEo";
    /// The vector's `ct`, checked against an independent RFC 9180 opener.
    const VECTOR_CT: &str = "PqB1s_g5sVMKu7wj7HfXeLKKxpNqyfka1VljHmLY5lgmnXg8z5FcPI_MIveWKPORQlhnV7Q7frB31YFX3TCJIcdXqiHIHAEYzhfYr1VhbmcPogel3JsCJQSFORZhXYo-wOtc0CeNtgprbx1l6dX-1j06DWrMnxNr-bUo3pGEWQHEeas71uUZGWv8sbWEHfuZvw_YSpiLRz3_rnIBr8yrn36HSaR28vYBRCDcuEGEFMmEQ_D1iHRqCp4";

    // Covers: a random seal opens only with the device's key, and refuses
    // an altered ciphertext, another key, a bad key and content of another
    // version, so neither kind of content is ever read as the other.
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
        let surface = seal_surface_push(DEVICE_PUBLIC, &surface_content()).unwrap();
        assert_eq!(
            open_surface_push(DEVICE_PRIVATE, &surface),
            Ok(surface_content())
        );
        assert_eq!(
            [
                open_push(DEVICE_PRIVATE, &altered).err(),
                open_push(other_private, &sealed).err(),
                open_push("short", &sealed).err(),
                open_push(DEVICE_PRIVATE, &SealedPush::new("!", "!")).err(),
                open_push(DEVICE_PRIVATE, &surface).err(),
                open_surface_push(DEVICE_PRIVATE, &sealed).err(),
            ],
            [
                Some(PushOpenError::Unauthentic),
                Some(PushOpenError::Unauthentic),
                Some(PushOpenError::Key),
                Some(PushOpenError::Malformed),
                Some(PushOpenError::Content),
                Some(PushOpenError::Content),
            ]
        );
        assert_eq!(
            seal_push(
                "short",
                &PushContent::new(
                    crate::SessionId::new("s"),
                    crate::InputRequestId(1),
                    crate::AskFingerprint::new("f"),
                    "t",
                    "q"
                )
            ),
            Err(PushSealError::Key)
        );
    }

    /// Hands out `bytes`, then zeros: the one draw HPKE makes for its
    /// ephemeral key, RFC 9180's `ikmE`, fixed, so the sealed bytes are.
    struct FixedRng {
        bytes: Vec<u8>,
        at: usize,
    }

    impl FixedRng {
        fn new(bytes: &[u8]) -> Self {
            Self {
                bytes: bytes.to_vec(),
                at: 0,
            }
        }
    }

    impl rand_core::TryRng for FixedRng {
        type Error = std::convert::Infallible;

        fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
            let mut bytes = [0; 4];
            self.try_fill_bytes(&mut bytes)?;
            Ok(u32::from_le_bytes(bytes))
        }

        fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
            let mut bytes = [0; 8];
            self.try_fill_bytes(&mut bytes)?;
            Ok(u64::from_le_bytes(bytes))
        }

        fn try_fill_bytes(&mut self, dst: &mut [u8]) -> Result<(), Self::Error> {
            for byte in dst {
                *byte = self.bytes.get(self.at).copied().unwrap_or(0);
                self.at += 1;
            }
            Ok(())
        }
    }

    impl rand_core::TryCryptoRng for FixedRng {}
}
