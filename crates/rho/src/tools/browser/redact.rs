//! Hides credentials in what `read_console` and `read_network` print.
//!
//! It knows a secret by the name it is given (`password`, `api_key`), by
//! where it stands (`Authorization`, a URL's user name and password) and by
//! its form (a JWT, `ghp_…`). A secret in prose, or under a name that says
//! nothing, is not recognized. Redact before cutting: a cut token may no
//! longer look like one. Redacting twice changes nothing more.

use regex::{Captures, Regex};
use std::borrow::Cow;
use std::sync::LazyLock;

/// What stands in for `secret`: that there was one, and roughly how long.
fn mask(secret: &str) -> String {
    let length = match secret.chars().count() {
        0..16 => "under 16",
        16..64 => "16 to 63",
        _ => "64 or more",
    };
    format!("{MASK}: {length} characters]")
}

const MASK: &str = "[redacted";

/// How long the mask is that `text` begins with, if it does.
fn mask_length(text: &str) -> Option<usize> {
    const LONGEST: usize = "[redacted: 64 or more characters]".len();
    let end = text.bytes().take(LONGEST).position(|byte| byte == b']')?;
    text.starts_with(MASK).then_some(end + 1)
}

/// The value of header `name`, showing an authorization's scheme and
/// cookies' names.
pub(super) fn header(name: &str, value: &str) -> String {
    match name.to_ascii_lowercase().as_str() {
        "authorization" | "proxy-authorization" => authorization(value),
        "cookie" => cookies(value),
        "set-cookie" => value
            .split('\n')
            .map(set_cookie)
            .collect::<Vec<_>>()
            .join("\n"),
        _ if is_secret(name) => masked(value),
        _ => text(value),
    }
}

/// `value` masked, unless it is empty or masked already.
fn masked(value: &str) -> String {
    if value.is_empty() || value.starts_with(MASK) {
        value.to_owned()
    } else {
        mask(value)
    }
}

fn authorization(value: &str) -> String {
    match value.trim().split_once(' ') {
        Some((scheme, credentials)) if !value.starts_with(MASK) => {
            format!("{scheme} {}", masked(credentials.trim()))
        }
        _ => masked(value.trim()),
    }
}

fn cookies(value: &str) -> String {
    value
        .split(';')
        .map(|cookie| cookie_value(cookie.trim()))
        .collect::<Vec<_>>()
        .join("; ")
}

fn cookie_value(cookie: &str) -> String {
    match cookie.split_once('=') {
        Some((name, value)) => format!("{name}={}", masked(value)),
        // A cookie without a name is all value.
        None => masked(cookie),
    }
}

fn set_cookie(value: &str) -> String {
    match value.split_once(';') {
        Some((cookie, attributes)) => format!("{};{attributes}", cookie_value(cookie)),
        None => cookie_value(value),
    }
}

/// `text` with the secrets it holds masked, whatever it is: a URL, JSON, a
/// form, a multipart body, HTML, headers or a message with any of them in
/// it. JSON may be cut or invalid.
///
/// The text is a page's, which may shape it to keep rho busy, so the work
/// grows no faster than its length.
pub(super) fn text(text: &str) -> String {
    text_within(text, /*depth*/ 0)
}

/// How many times a value is decoded to look for a secret in it: a URL in a
/// URL in a URL takes two. One encoded more often is masked unread.
const DECODES: usize = 4;

/// [`text`], for a text that was decoded `depth` times.
fn text_within(text: &str, depth: usize) -> String {
    let text = PEM.replace_all(text, |found: &Captures| {
        format!("{}{}", &found["head"], masked(&found["key"]))
    });
    let text = MULTIPART.replace_all(&text, |found: &Captures| {
        if is_secret(&found["name"]) {
            format!(
                "{}{}{}",
                &found["head"],
                masked(&found["value"]),
                &found["end"]
            )
        } else {
            found[0].to_owned()
        }
    });
    let text = TAG.replace_all(&text, |found: &Captures| tag(&found[0]));
    let text = ELEMENT.replace_all(&text, named_value);
    let text = PAIR.replace_all(&text, named_value);
    let text = named_values(&text, depth);
    let text = USERINFO.replace_all(&text, |found: &Captures| {
        format!("{}{}@", &found["scheme"], masked(&found["user"]))
    });
    let text = SCHEME.replace_all(&text, |found: &Captures| {
        let credentials = &found["credentials"];
        // "Bearer authentication" is prose.
        if credentials.chars().all(|c| c.is_ascii_lowercase()) {
            found[0].to_owned()
        } else {
            format!("{} {}", &found["scheme"], mask(credentials))
        }
    });
    TOKEN
        .replace_all(&text, |found: &Captures| mask(&found[0]))
        .into_owned()
}

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a constant pattern")
}

/// A private key, to its end, or to the end of the text if that was cut.
static PEM: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?s)(?P<head>-----BEGIN [A-Z ]*PRIVATE KEY(?: BLOCK)?-----)(?P<key>.*?(?:-----END [A-Z ]*PRIVATE KEY(?: BLOCK)?-----|\z))",
    )
});

/// A field of a multipart form.
static MULTIPART: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r#"(?is)(?P<head>form-data;\s*name="(?P<name>[^"\r\n]*)"[^\r\n]*(?:\r?\n[^\r\n]+)*\r?\n\r?\n)(?P<value>.*?)(?P<end>\r?\n--|\z)"#,
    )
});

/// An HTML tag that carries a value under a name.
static TAG: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)<(?:input|meta)\b[^>]*"));
static TAG_NAME: LazyLock<Regex> =
    LazyLock::new(|| regex(r#"(?i)\b(?:name|id|type|property)\s*=\s*["']?([^"'\s>]+)"#));
static TAG_VALUE: LazyLock<Regex> = LazyLock::new(|| {
    regex(r#"(?i)(?P<head>\b(?:value|content)\s*=\s*)(?P<value>"[^"]*"?|'[^']*'?|[^\s"'>]+)"#)
});

fn tag(tag: &str) -> String {
    let secret = TAG_NAME
        .captures_iter(tag)
        .any(|found| is_secret(&found[1]));
    if !secret {
        return tag.to_owned();
    }
    TAG_VALUE
        .replace_all(tag, |found: &Captures| {
            let value = found["value"].trim_matches(['"', '\'']);
            format!("{}\"{}\"", &found["head"], masked(value))
        })
        .into_owned()
}

/// An XML element and its text.
static ELEMENT: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?P<head><(?P<name>[\w:.-]{1,100})(?:\s[^<>]*)?>)(?P<value>[^<]+)"));

/// JSON that gives a field's name and value apart.
static PAIR: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r#"(?i)(?P<head>\\*"(?:name|key|field|header)\\*"\s*:\s*\\*"(?P<name>[^"\\]{1,100})\\*"\s*,\s*\\*"value\\*"\s*:\s*\\*")(?P<value>(?:[^"\\]|\\.)*)"#,
    )
});

/// What was `found`, with its `value` masked if its `name` says it holds a
/// secret.
fn named_value(found: &Captures) -> String {
    if is_secret(&found["name"]) {
        format!("{}{}", &found["head"], masked(&found["value"]))
    } else {
        found[0].to_owned()
    }
}

/// A URL's user name and password.
static USERINFO: LazyLock<Regex> = LazyLock::new(|| {
    regex(r#"(?P<scheme>\b[A-Za-z][A-Za-z0-9+.-]*://)(?P<user>[^/\s"'<>?#@\\]+)@"#)
});

/// Credentials after their scheme.
static SCHEME: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"\b(?P<scheme>(?i:bearer|basic))\s+(?P<credentials>[A-Za-z0-9._~+/=-]{6,})")
});

/// Tokens known by their form.
static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        // A JWT, or what is left of one.
        r"\beyJ[A-Za-z0-9_-]{8,}(?:\.[A-Za-z0-9_-]*){0,4}",
        // OpenAI, Anthropic, Stripe, and Stripe's webhooks.
        r"|\b(?:sk|rk|pk)[-_](?:[A-Za-z0-9]+[-_])*[A-Za-z0-9_-]{16,}|\bwhsec_[A-Za-z0-9]{8,}",
        // GitHub, GitLab, npm, PyPI, Hugging Face, Slack, SendGrid.
        r"|\bgh[a-z]_[A-Za-z0-9]{8,}|\bgithub_pat_[A-Za-z0-9_]{8,}|\bglpat-[A-Za-z0-9_-]{8,}",
        r"|\bnpm_[A-Za-z0-9]{16,}|\bpypi-[A-Za-z0-9_-]{16,}|\bhf_[A-Za-z0-9]{16,}",
        r"|\bxox[a-z]-[A-Za-z0-9-]{8,}|\bSG\.[A-Za-z0-9_-]{16,}(?:\.[A-Za-z0-9_-]*)?",
        // AWS, Google.
        r"|\b(?:AKIA|ASIA)[A-Z0-9]{12,}|\bAIza[A-Za-z0-9_-]{16,}|\bya29\.[A-Za-z0-9_-]{8,}",
    ))
});

/// A name with a value after it: `"name": …`, at any level of escaping, or
/// `name=…` or `name: …`.
static NAMED: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r#"(?P<quote>\\*["'])(?P<quoted>[\w.$\[\] -]{1,100})\\*["']\s*[:=]\s*|(?P<bare>[\w$%\[\]-]{1,100})\s*(?P<sign>[:=])\s*"#,
    )
});

/// Masks the values of the names in `text` that say they hold a secret.
fn named_values(text: &str, depth: usize) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    // `a=a=a=…` is a value in a value for each name, all with one end. Both
    // are kept so that each text is searched and decoded once.
    let mut run_end = 0;
    let mut decoded_to = 0;
    while let Some(found) = NAMED.captures_at(text, at) {
        let whole = found.get(0).expect("the match");
        let from = whole.end();
        out.push_str(&text[at..from]);
        at = from;
        let quoted = found.name("quoted");
        let (name, sign) = match (quoted, found.name("bare"), found.name("sign")) {
            (Some(name), _, _) => (name, ":"),
            (None, Some(name), Some(sign)) => (name, sign.as_str()),
            _ => continue,
        };
        let name_text = percent_decoded(name.as_str());
        let lower = name_text.to_ascii_lowercase();
        let is_header = matches!(
            lower.as_str(),
            "authorization" | "proxy-authorization" | "cookie" | "set-cookie"
        );
        let secret = is_secret(&name_text);
        if !is_header && !secret && sign != "=" {
            continue;
        }
        let value = value_at(text, from, sign, quoted.is_some(), &mut run_end);
        let shown = &text[value.clone()];
        let opening = &text[from..value.start];
        if is_header {
            let end = value_end_of_header(text, &value, quoted.is_some());
            out.push_str(opening);
            out.push_str(&header(&lower, &text[value.start..end]));
            at = end;
            continue;
        }
        // Names such as `code` are secrets in a query or form, and say what
        // went wrong anywhere else.
        let before = text[..name.start()].chars().next_back();
        let in_query = sign == "="
            && (matches!(before, None | Some('?' | '&' | '#' | '='))
                || text[value.end..].starts_with('&'));
        let secret = secret || (in_query && is_query_secret(&name_text));
        let hidden = (secret && !is_plain(&name_text, shown))
            || (sign == "=" && value.start >= decoded_to && {
                decoded_to = value.end;
                holds_secret(shown, depth)
            });
        if hidden {
            out.push_str(opening);
            out.push_str(&masked(shown));
            at = value.end;
        }
    }
    out.push_str(&text[at..]);
    out
}

/// Whether `value`, as a URL encodes it, holds a secret once decoded, as a
/// URL inside a URL may. `value` was itself decoded `depth` times.
fn holds_secret(value: &str, depth: usize) -> bool {
    if !value.contains('%') {
        return false;
    }
    let decoded = percent_decoded(value);
    decoded != value && (depth == DECODES || text_within(&decoded, depth + 1) != decoded)
}

fn percent_decoded(text: &str) -> Cow<'_, str> {
    percent_encoding::percent_decode_str(text).decode_utf8_lossy()
}

/// Whether `value` tells nothing even under a secret's name: no value at
/// all, or a count of tokens.
fn is_plain(name: &str, value: &str) -> bool {
    matches!(value, "" | "true" | "false" | "null" | "undefined")
        || (name.to_ascii_lowercase().ends_with("tokens")
            && value.chars().all(|c| c.is_ascii_digit()))
}

/// Where the value that begins at `from` stands, without its quotes.
/// `run_end` is where the last value after a `=` without quotes ended, so
/// that one inside it need not be searched again.
fn value_at(
    text: &str,
    from: usize,
    sign: &str,
    quoted_name: bool,
    run_end: &mut usize,
) -> std::ops::Range<usize> {
    let rest = &text[from..];
    if let Some(length) = mask_length(rest) {
        return from..from + length;
    }
    let slashes = rest.len() - rest.trim_start_matches('\\').len();
    match rest[slashes..].chars().next() {
        Some(quote @ ('"' | '\'')) => {
            let start = from + slashes + 1;
            start..closing_quote(text, start, quote, slashes)
        }
        Some('{' | '[') if quoted_name => from..closing_bracket(text, from),
        _ if sign == "=" => {
            if from >= *run_end {
                let ends = |c: char| c.is_whitespace() || "&\"'<>#\\".contains(c);
                *run_end = from + rest.find(ends).unwrap_or(rest.len());
            }
            from..*run_end
        }
        _ => {
            let ends = |c: char| c.is_whitespace() || "&\"'<>,;)}]\\".contains(c);
            from..from + rest.find(ends).unwrap_or(rest.len())
        }
    }
}

/// Where the string that begins at `start` ends: at a `quote` with as many
/// backslashes before it as its opening one, or at the end of a cut text.
fn closing_quote(text: &str, start: usize, quote: char, slashes: usize) -> usize {
    let mut run = 0;
    for (index, c) in text[start..].char_indices() {
        if c == '\\' {
            run += 1;
            continue;
        }
        // `\\"` at the top level is a backslash, then the end.
        if c == quote && (run <= slashes || (slashes == 0 && run % 2 == 0)) {
            return start + index - run.min(slashes);
        }
        run = 0;
    }
    text.len()
}

/// Where the object or array that begins at `from` ends, brackets in its
/// strings aside, or the end of a cut text.
fn closing_bracket(text: &str, from: usize) -> usize {
    let mut depth = 0_usize;
    let mut skip_to = from;
    let mut slashes = 0;
    for (index, c) in text[from..].char_indices() {
        let index = from + index;
        if index < skip_to {
            continue;
        }
        match c {
            '\\' => {
                slashes += 1;
                continue;
            }
            '"' => {
                let end = closing_quote(text, index + 1, '"', slashes);
                skip_to = (end + slashes + 1).min(text.len());
            }
            '{' | '[' => depth += 1,
            '}' | ']' => {
                depth -= 1;
                if depth == 0 {
                    return index + 1;
                }
            }
            _ => {}
        }
        slashes = 0;
    }
    text.len()
}

/// Where a header's value in running text ends: its line, or its string.
fn value_end_of_header(text: &str, value: &std::ops::Range<usize>, quoted_name: bool) -> usize {
    let opened = text[..value.start].ends_with(['"', '\'']);
    if opened {
        return value.end;
    }
    let rest = &text[value.start..];
    let ends = |c: char| matches!(c, '\r' | '\n' | '"' | '\'') || (quoted_name && c == ',');
    value.start + rest.find(ends).unwrap_or(rest.len())
}

/// Whether a field, parameter or header called `name` holds a secret.
fn is_secret(name: &str) -> bool {
    /// Parts of a name that make it a secret wherever they stand.
    const PARTS: [&str; 22] = [
        "password",
        "passwd",
        "passphrase",
        "passcode",
        "secret",
        "token",
        "apikey",
        "accesskey",
        "privatekey",
        "secretkey",
        "signingkey",
        "encryptionkey",
        "authkey",
        "credential",
        "authorization",
        "sessionid",
        "csrf",
        "xsrf",
        "jwt",
        "codeverifier",
        "assertion",
        "samlresponse",
    ];
    /// Words that do as a whole word: `author` is not `auth`.
    const WORDS: [&str; 14] = [
        "auth",
        "pass",
        "pwd",
        "pw",
        "sig",
        "signature",
        "sid",
        "otp",
        "totp",
        "pin",
        "cvv",
        "cvc",
        "ssn",
        "cookie",
    ];
    /// Last words that say the value is about a secret, not one.
    const ABOUT: [&str; 13] = [
        "type",
        "count",
        "length",
        "limit",
        "expiry",
        "expires",
        "expiration",
        "in",
        "at",
        "endpoint",
        "url",
        "uri",
        "usage",
    ];
    let words = words(name);
    if words
        .last()
        .is_some_and(|last| ABOUT.contains(&last.as_str()))
    {
        return false;
    }
    let joined = words.concat();
    PARTS.iter().any(|part| joined.contains(part))
        || words.iter().any(|word| WORDS.contains(&word.as_str()))
}

/// Names that hold a secret in a URL's query or a form.
fn is_query_secret(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "code" | "key" | "state" | "nonce" | "session" | "ticket" | "hash" | "hmac"
    )
}

/// `apiKey`, `api_key` and `API-Key` as `api`, `key`.
fn words(name: &str) -> Vec<String> {
    let mut words = vec![String::new()];
    let mut lower_before = false;
    for c in name.chars() {
        if !c.is_alphanumeric() || (c.is_uppercase() && lower_before) {
            words.push(String::new());
        }
        if c.is_alphanumeric() {
            words
                .last_mut()
                .expect("never empty")
                .extend(c.to_lowercase());
        }
        lower_before = c.is_lowercase() || c.is_ascii_digit();
    }
    words.retain(|word| !word.is_empty());
    words
}

#[cfg(test)]
#[path = "redact_tests.rs"]
mod tests;
