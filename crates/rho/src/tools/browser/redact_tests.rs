use super::{header, text};
use pretty_assertions::assert_eq;

const SHORT: &str = "[redacted: under 16 characters]";
const MEDIUM: &str = "[redacted: 16 to 63 characters]";
const LONG: &str = "[redacted: 64 or more characters]";

/// Each case's input, and what it reads as with `S`, `M` and `L` between
/// `‹›` for a short, medium or long secret's mask. Redacting the result
/// again must change nothing, as long texts are redacted before they are
/// cut and again when shown.
#[track_caller]
fn check(cases: &[(&str, &str)]) {
    for (input, expected) in cases {
        let expected = expected
            .replace("‹S›", SHORT)
            .replace("‹M›", MEDIUM)
            .replace("‹L›", LONG);
        let redacted = text(input);
        assert_eq!(redacted, expected, "{input}");
        assert_eq!(text(&redacted), expected, "twice: {input}");
    }
}

// Covers: a credential a page sends, receives or logs reaches the model and
// the transcript, whichever of the shapes below it comes in, also when the
// text around it was cut or is not valid.
// Owner: browser capture redaction
#[test]
fn secrets_are_masked_in_every_shape() {
    check(&[
        // URLs.
        (
            "https://ann:hunter2@host/a?token=abc&page=2#access_token=def",
            "https://‹S›@host/a?token=‹S›&page=2#access_token=‹S›",
        ),
        (
            "/cb?code=4/0AX4XfWh&state=xyz&error=denied",
            "/cb?code=‹S›&state=‹S›&error=denied",
        ),
        (
            "https://s3/x?X-Amz-Signature=0123456789abcdef0123&X-Amz-Date=2026",
            "https://s3/x?X-Amz-Signature=‹M›&X-Amz-Date=2026",
        ),
        (
            "/go?next=https%3A%2F%2Fh%2F%3Ftoken%3Dabc&x=a%20b",
            "/go?next=‹M›&x=a%20b",
        ),
        ("/go?next=path=code%3D4abc", "/go?next=‹M›"),
        // Forms.
        (
            "user=ann&password=p%40ss&remember=1",
            "user=ann&password=‹S›&remember=1",
        ),
        (
            "--b\r\nContent-Disposition: form-data; name=\"token\"\r\n\r\nab\r\ncd\r\n--b\r\nContent-Disposition: form-data; name=\"note\"\r\n\r\nhi\r\n--b--",
            "--b\r\nContent-Disposition: form-data; name=\"token\"\r\n\r\n‹S›\r\n--b\r\nContent-Disposition: form-data; name=\"note\"\r\n\r\nhi\r\n--b--",
        ),
        // JSON at any depth, cut, invalid, or inside a string.
        (
            r#"{"a":[{"apiKey":"k\"1","n":1}],"pin": 1234}"#,
            r#"{"a":[{"apiKey":"‹S›","n":1}],"pin": ‹S›}"#,
        ),
        (
            r#"{"credentials":{"user":"}","keys":["a"]},"ok":true}"#,
            r#"{"credentials":‹M›,"ok":true}"#,
        ),
        (r#"{"user":"ann","password":"hunt"#, r#"{"user":"ann","password":"‹S›"#),
        (r#"5" wide "token":"abc", }"#, r#"5" wide "token":"‹S›", }"#),
        (
            r#"{"body":"{\"password\":\"hunter2\",\"n\":1}"}"#,
            r#"{"body":"{\"password\":\"‹S›\",\"n\":1}"}"#,
        ),
        (
            r#"[{"name":"password","value":"hunter2"},{"name":"city","value":"Paris"}]"#,
            r#"[{"name":"password","value":"‹S›"},{"name":"city","value":"Paris"}]"#,
        ),
        // XML.
        (
            "<a:Password Type=\"x\">hunter2</a:Password><city>Paris</city>",
            "<a:Password Type=\"x\">‹S›</a:Password><city>Paris</city>",
        ),
        // Headers and prose in messages.
        (
            "sent Authorization: Bearer abc.def-123 to /x",
            "sent Authorization: Bearer ‹M›",
        ),
        ("retry with bearer AbC123xyz!", "retry with bearer ‹S›!"),
        ("Cookie: sid=1; theme=dark", "Cookie: sid=‹S›; theme=‹S›"),
        ("{ password: 'hunter2', id: 3 }", "{ password: '‹S›', id: 3 }"),
        // HTML.
        (
            r#"<input type="hidden" name="csrf_token" value="abc">"#,
            r#"<input type="hidden" name="csrf_token" value="‹S›">"#,
        ),
        // Tokens known by their form, wherever they stand.
        ("got eyJhbGciOiJI.eyJzdWIiOiIx.c2ln!", "got ‹M›!"),
        ("key ghp_0123456789abcdefghij0123", "key ‹M›"),
        ("using sk-ant-api03-0123456789abcdef", "using ‹M›"),
        ("AKIAIOSFODNN7EXAMPLE", "‹M›"),
        (
            "-----BEGIN RSA PRIVATE KEY-----\nMIIEpAIBAAKCAQEA0123456789012345678901234567890123456789012345678901234567",
            "-----BEGIN RSA PRIVATE KEY-----‹L›",
        ),
    ]);
}

// Covers: redaction eats what an agent needs to diagnose a page: error
// codes, places in scripts, token counts and ordinary words.
// Owner: browser capture redaction
#[test]
fn what_is_no_secret_stays() {
    let kept = [
        "Uncaught SyntaxError: Unexpected token '<', \"<!DOCTYPE \"... is not valid JSON",
        "TypeError: x is not a function at https://h/auth.js:12:5",
        r#"{"code":"ERR_AUTH","key":"value","state":"open","author":"ann"}"#,
        r#"{"token_type":"bearer","expires_in":3600,"max_tokens":4096,"password":null}"#,
        "Basic authentication failed with code=500",
        "https://h/search?q=tokens&page=2",
        r#"<input type="text" name="city" value="Paris">"#,
        "ws://127.0.0.1:8080/ws at 12:30:01",
    ];
    check(&kept.map(|text| (text, text)));
}

// Covers: a page keeping rho busy without end, with a short text whose names
// and encodings nest, or a long one that nests names or brackets.
// Owner: browser capture redaction
#[test]
fn nested_names_and_encodings_take_no_more_work_than_their_length() {
    let encoded = format!("{}%2525252541", "a=".repeat(50));
    check(&[(&encoded, "a=‹L›")]);
    let names = format!("{}%41", "a=".repeat(100_000));
    let brackets = r#"{"a":"#.repeat(100_000);
    let masks = "a=[redacted ".repeat(100_000);
    for long in [names, brackets, masks] {
        assert!(text(&long) == long);
    }
}

// Covers: a header's credential shown, or its scheme and cookie names, which
// tell what was sent, lost.
// Owner: browser capture redaction
#[test]
fn headers_keep_schemes_and_cookie_names() {
    let cases = [
        ("Authorization", "Basic YW5uOnB3", format!("Basic {SHORT}")),
        ("proxy-authorization", "opaque", SHORT.to_owned()),
        (
            "cookie",
            "sid=1; theme=dark",
            format!("sid={SHORT}; theme={SHORT}"),
        ),
        (
            "Set-Cookie",
            "sid=1; Path=/; HttpOnly\nb=2",
            format!("sid={SHORT}; Path=/; HttpOnly\nb={SHORT}"),
        ),
        ("X-Api-Key", "abc", SHORT.to_owned()),
        ("X-Auth", "abc", SHORT.to_owned()),
        ("Location", "/cb?token=abc", format!("/cb?token={SHORT}")),
        ("Content-Type", "text/html", "text/html".to_owned()),
    ];
    for (name, value, expected) in cases {
        assert_eq!(header(name, value), expected, "{name}");
    }
}
