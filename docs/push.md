---
title: Push notifications
---

A device paired with a machine's [bridge](/bridge) can register for push notifications, so it hears when a session needs you while the app isn't open. The daemon sends nothing until push is set up on the machine and a device registers. Its hello names the `push` feature exactly while push is set up, so an app offers push, and registers, only then: a daemon from before push names `devices` but answers the push methods with `MethodNotFound`. This page is the contract between the daemon, which seals and sends, and the app, which opens and shows: the registration, the notification, and how its content is sealed.

## Registering a device

A device registers itself with `rho/device/push/register` ([protocol](/protocol#pairing-a-device)):

```json
{"token": "<APNs device token, hex>", "push_environment": "sandbox", "key": "<X25519 public key, unpadded base64url>"}
```

- **`token`** is the push service's token for the device: up to 512 ASCII letters, digits, `-` or `_`, as APNs's hex tokens are.
- **`push_environment`** is `sandbox` for development builds or `production` for TestFlight and the App Store; the daemon sends to Apple's matching endpoint.
- **`key`** is the device's own X25519 public key, 32 bytes. The device makes the key pair once and keeps the private key in its Keychain, in an access group its notification service extension shares. Every notification's content is sealed to this key.

The registration always belongs to **the caller's own device**: the one whose bridge token opened the connection. It names no device, and a connection that didn't come through the bridge, such as one over ssh, is refused with `NotABridgeDevice`. Like the bridge's [device marker](/bridge#which-device-is-this-device), this is trusted only as far as your own user on the machine.

- **Registering again replaces** the device's registration.
- **One push token, one device.** If another device's registration holds the same push token, as after the app is reinstalled and paired again, it moves to the registering device.
- **`rho/device/push/unregister`** removes the device's registration. **Revoking** the device ends it too, and so does rotating its token: a registration holds only while the device keeps the bridge token it registered with, and the daemon sends to none whose device no longer does. The next registration change deletes it from the store. Registrations are kept in the credential store apart from the bridge's tokens, so a bridge still running an earlier rho can't drop them.
- `rho/device/list` shows each device's `push` environment once it registered.

Nothing in a registration names who sends. Today the daemon sends with your own APNs key; a relay that holds the key could send instead, from the same registration.

## The notification

The daemon sends one notification per waiting spell of a session, when it needs a person: an approval, a plan approval, a question, or a secret. Apple, which carries it, sees the clear part only:

```json
{
  "aps": {
    "alert": {"title": "devbox", "body": "Needs you"},
    "mutable-content": 1,
    "category": "rho.approval",
    "thread-id": "<session id>"
  },
  "rho": {"enc": "<base64url>", "ct": "<base64url>"}
}
```

- **`alert`** is the machine's name and a generic "Needs you". It never holds a title, a prompt or a tool's arguments. A device that can't open the sealed part shows it as is.
- **`mutable-content: 1`** wakes the app's notification service extension, which opens `rho` and replaces the alert with the session's title and question.
- **`category`** names the kind of request, so iOS can offer the matching actions:

  | Category | Request | Actions |
  | --- | --- | --- |
  | `rho.approval` | A tool asks to use a capability | The sealed `choices`, such as Allow once and Deny |
  | `rho.plan` | Leaving plan mode | The sealed `choices` |
  | `rho.question` | Questions for you | None: open the app |
  | `rho.secret` | A secret an MCP server reads | None: open the app |

  Actions that answer from the lock screen are marked to need the device unlocked (`.authenticationRequired`), and answer with `rho/session/answer` through the bridge, with the `session` and `request` the sealed content names, and its `fingerprint` echoed. Request numbers start over when the daemon restarts or reloads a session, and a notification can sit on the lock screen through that, so the daemon refuses an answer whose `fingerprint` no longer matches what the request asks, rather than approve a different one; the app then opens instead. The app never computes a fingerprint: it echoes the one it got. (The answer's `fingerprint` and its check arrive with the follow-up to this format; until then, don't offer lock-screen actions.)
- **`thread-id`** groups a session's notifications. The session's id is opaque, but it is in the clear.
- **`rho`** is the sealed content, below.

## The sealed content

`rho` holds a [`PushContent`] sealed to the device's `key`:

```json
{"v": 1, "session": "sess-1", "request": 7, "fingerprint": "EcYTbjOkUQSGXUGCQXDDTg", "title": "Fix the flaky test", "question": "Run `cargo test`?", "choices": ["Allow once", "Deny"]}
```

| Field | |
| --- | --- |
| `v` | `1`. A device that reads another version shows the clear alert alone. |
| `session` | The session's id, which tapping opens and an answer names. |
| `request` | The open request's number, which an answer names. Numbers start over when the daemon restarts or reloads the session. |
| `fingerprint` | What the request asked, as an opaque 22-character token. An answer echoes it, and the daemon refuses one that no longer matches. Don't compute it. |
| `title` | The session's title, cut to fit. |
| `question` | What the request asks, cut to fit: the command a tool would run, the plan's summary, or the first question. |
| `choices` | The answers the notification offers, in order; absent when the request is answered in the app. |

Later versions may add fields; a device ignores ones it doesn't know.

**Sealing** is HPKE ([RFC 9180](https://www.rfc-editor.org/rfc/rfc9180)) in base mode with the suite DHKEM(X25519, HKDF-SHA256), HKDF-SHA256, ChaCha20-Poly1305 (KEM `0x0020`, KDF `0x0001`, AEAD `0x0003`), single-shot:

- **`info`** is the ASCII bytes `rho push v1`.
- **`aad`** is empty. The session and request are inside the sealed content rather than bound as `info` or `aad`, so the device needs nothing from the clear part to open it, and Apple never sees which request a notification is about.
- **The plaintext** is the content's JSON, UTF-8.
- **`enc`** is HPKE's encapsulated key (32 bytes) and **`ct`** the ciphertext with its 16-byte tag, each unpadded base64url.

On iOS 17 and later, CryptoKit opens it with `HPKE.Recipient(privateKey:ciphersuite: .Curve25519_SHA256_ChachaPoly, info:encapsulatedKey:)` and `open(_:authenticating:)` with empty `aad`. In Rust, `rho_protocol::open_push` does, with the `push-seal` feature.

### Fitting in 4 KB

APNs takes at most 4096 bytes per notification. The daemon cuts the content to fit before sealing it, never cutting `session`, `request`, `fingerprint` or `choices`:

1. **The question first**, down to 40 characters, ending in `…`.
2. **Then the title**, down to 20 characters.

The content's JSON gets at most 2800 bytes (`PUSH_CONTENT_MAX_BYTES`): sealing adds a 16-byte tag, base64url a third, and the clear part about 270 bytes with a machine name and session id of up to 64 each. If even the shortest content doesn't fit, the daemon sends the clear alert without `rho`.

## Test vector

A device's opener can check itself against this vector. Its keys are those of RFC 9180's test vector A.2.1, the same suite, so `enc` equals that vector's `pkEm`. An opener of RFC 9180 that isn't rho's opened it to the same plaintext.

| | |
| --- | --- |
| Device private key (`skRm`) | `gFeZHu-PHxrxj0qUkdFqHOMz9pXU24442nWXXER44Ps` |
| Device public key (`pkRm`), the registered `key` | `QxDul9iMwfCIpVdsd6sM9cOseX89lROcbIS1QpxZZio` |
| Sender's ephemeral key material (`ikmE`) | `kJqbNdPcRxOl5ypNonS1XT04IaN-XQmedKZH21g6kEs` |
| `info` | `rho push v1` |
| `aad` | empty |
| Plaintext | the bytes below, UTF-8, no trailing newline |
| `enc` | `GvoI097AR6ZDiFFj8RgEdvp921TGqAKeoz-VeWvyrEo` |
| `ct` | `PqB1s_g5sVMKu7wj7HfXeLKKxpNqyfka1VljHmLY5lgmnXg8z5FcPI_MIveWKPORQlhnV7Q7frB31YFX3TCJIcdXqiHIHAEYzhfYr1VhbmcPogel3JsCJQSFORZhXYo-wOtc0CeNtgprbx1l6dX-1j06DWrMnxNr-bUo3pGEWQHEeas71uUZGWv8sbWEHfuZvw_YSpiLRz3_rnIBr8yrn36HSaR28vYBRCDcuEGEFMmEQ_D1iHRqCp4` |

```json
{"v":1,"session":"sess-1","request":7,"fingerprint":"EcYTbjOkUQSGXUGCQXDDTg","title":"Fix the flaky test","question":"Run `cargo test`?","choices":["Allow once","Deny"]}
```

All keys and bytes are unpadded base64url. A real sender draws `ikmE` at random for every notification; only the vector fixes it.

[`PushContent`]: https://docs.rs/rho-protocol/latest/rho_protocol/struct.PushContent.html
