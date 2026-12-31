//! A P-256 key in the shape of Apple's `.p8` files, made for these tests
//! with `openssl ecparam -name prime256v1 -genkey | openssl pkcs8 -topk8
//! -nocrypt`. It signs nothing outside them.

pub(super) const TEST_KEY_PEM: &str = "-----BEGIN PRIVATE KEY-----
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgGy8N8oPYOAPl2DSL
JSjIMNCZSB2LUW/TTl3UcfAJY7ihRANCAAR0i0WJ8MPUJ/Lm1mZtTVD/8FxHZTj0
+xbmUklmcKwMFJbd4LiFNfmKmWYgXhX/tCSsTnHbqQ/MAF4AbsUUJCRd
-----END PRIVATE KEY-----
";

pub(super) const TEST_KEY_ID: &str = "ABC123DEFG";
pub(super) const TEST_TEAM_ID: &str = "TEAM456HIJ";
