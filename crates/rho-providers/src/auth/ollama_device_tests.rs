use super::*;
use tempfile::tempdir;

#[test]
fn loads_ollama_generated_pem_wrapped_at_64_columns() {
    let private_key = PrivateKey::random(&mut OsRng, Algorithm::Ed25519).unwrap();
    let pem = private_key.to_openssh(LineEnding::LF).unwrap();
    let payload = pem
        .lines()
        .filter(|line| !line.starts_with("-----"))
        .collect::<String>();
    let mut ollama_pem = format!("{OPENSSH_PEM_BEGIN}\n");
    for chunk in payload.as_bytes().chunks(64) {
        ollama_pem.push_str(std::str::from_utf8(chunk).unwrap());
        ollama_pem.push('\n');
    }
    ollama_pem.push_str(OPENSSH_PEM_END);

    let key = OllamaDeviceKey::from_openssh_private_key(&ollama_pem).unwrap();
    assert_eq!(
        private_key.public_key().to_openssh().unwrap(),
        key.public_key_openssh()
    );
    key.sign_authorization("POST,/api/me?ts=1700000000")
        .unwrap();
}

// Covers: the error of a damaged key names its file and holds nothing of the
// key, whether its base64 (`J` is 74) or what that encodes is damaged.
// Owner: `OllamaDeviceKey::load_from_dir`.
#[test]
fn a_damaged_key_is_said_without_quoting_it() {
    // The format's magic, then a cipher name of six bytes.
    let contents = general_purpose::STANDARD.encode(b"openssh-key-v1\0\0\0\0\x06sEcret");
    for (payload, stored) in [("QUJ=", "74"), (contents.as_str(), "sEcret")] {
        let pem = format!("{OPENSSH_PEM_BEGIN}\n{payload}\n{OPENSSH_PEM_END}");
        let dir = tempdir().unwrap();
        let path = dir.path().join(DEFAULT_PRIVATE_KEY_NAME);
        fs::write(&path, pem).unwrap();
        let Err(error) = OllamaDeviceKey::load_from_dir(dir.path()) else {
            panic!("a damaged key loaded");
        };
        let path = path.display().to_string();
        assert!(error.to_string().contains(&path), "{error}");
        // The folder's random name could hold `stored` by chance.
        let said = error.to_string().replace(&path, "");
        assert!(!said.contains(stored), "{said}");
    }
}

#[test]
fn load_or_create_does_not_truncate_existing_private_key() {
    let dir = tempdir().unwrap();
    let first = OllamaDeviceKey::load_or_create(dir.path()).unwrap();
    let private_path = dir.path().join(DEFAULT_PRIVATE_KEY_NAME);
    let before = std::fs::read_to_string(&private_path).unwrap();
    let second = OllamaDeviceKey::load_or_create(dir.path()).unwrap();
    let after = std::fs::read_to_string(&private_path).unwrap();
    assert_eq!(first.public_key_openssh(), second.public_key_openssh());
    assert_eq!(before, after);
}

#[test]
fn create_new_reports_already_exists_without_truncating() {
    let dir = tempdir().unwrap();
    let first = create_key_pair(dir.path()).unwrap();
    let before = std::fs::read_to_string(dir.path().join(DEFAULT_PRIVATE_KEY_NAME)).unwrap();
    let err = create_key_pair(dir.path()).unwrap_err();
    assert!(matches!(err, OllamaDeviceError::AlreadyExists));
    let after = std::fs::read_to_string(dir.path().join(DEFAULT_PRIVATE_KEY_NAME)).unwrap();
    assert_eq!(before, after);
    let loaded = OllamaDeviceKey::load_from_dir(dir.path()).unwrap();
    assert_eq!(first.public_key_openssh(), loaded.public_key_openssh());
}

#[test]
fn signs_authorization_in_ollama_format() {
    let key = generate_key().unwrap();
    let authorization = key
        .sign_authorization("POST,/api/me?ts=1700000000")
        .unwrap();
    let (pubkey, signature) = authorization.split_once(':').unwrap();
    assert!(!pubkey.is_empty());
    assert!(!signature.is_empty());
    // Standard base64 payload and signature blobs.
    general_purpose::STANDARD.decode(pubkey).unwrap();
    let sig = general_purpose::STANDARD.decode(signature).unwrap();
    assert_eq!(sig.len(), 64);
}

#[test]
fn authorize_request_adds_ts_and_raw_authorization() {
    let key = generate_key().unwrap();
    let url = url::Url::parse("https://ollama.com/v1/chat/completions").unwrap();
    let (signed_url, authorization) = key.authorize_request("POST", url).unwrap();
    assert!(signed_url.query().unwrap().contains("ts="));
    assert!(authorization.contains(':'));
    assert!(!authorization.starts_with("Bearer "));
}
