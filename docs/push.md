---
title: Push notifications
---

A device paired with a machine's [bridge](/bridge) can register for push notifications, so it hears when a session needs you while the app isn't open. The daemon sends nothing until push is set up on the machine and a device registers. Its hello names the `push` feature exactly while push is set up, so an app offers push, and registers, only then: a daemon from before push names `devices` but answers the push methods with `MethodNotFound`. This page is the contract between the daemon, which seals and sends, and the app, which opens and shows: the registration, the notification, and how its content is sealed.

## Setting up push

Push sends with your own APNs signing key. Make one on Apple's developer site under **Certificates, Identifiers & Profiles → Keys**, with the Apple Push Notifications service enabled, and download its `.p8` file. Then, on the machine:

```bash
rho daemon push setup --key ~/Downloads/AuthKey_ABC123DEFG.p8 \
  --key-id ABC123DEFG --team-id TEAM456HIJ --topic com.matthewyjiang.rho
```

- **`--key`** is the `.p8` file. Setup checks that it signs before saving anything.
- **`--key-id`** and **`--team-id`** are the key's and your team's 10-character ids, as Apple shows them.
- **`--topic`** is the app's bundle id. It has no default; rho's iOS app is `com.matthewyjiang.rho`.

Setup saves all of it as one entry in rho's [credential store](/authentication-and-models#where-credentials-live), never in `config.toml`. A running daemon takes it at once: setup tells it to read the store again, so no turn is interrupted. Apps see push turn on from their next connection. With no daemon running, the next one starts with it.

```bash
rho daemon push test          # a test notification to every registered device
rho daemon push test phone    # to one device, by its name
rho daemon push remove        # delete the key and stop sending
```

`push test` sends straight from the command, with the same sealing and delivery the daemon uses, and says what APNs answered for each device. `push remove` deletes the key from the credential store and turns push off in a running daemon the same way; a notification still waiting out its grace period is then not sent either.

All three use the daemon's credential store, the one its config selects, even when your shell sets `RHO_CREDENTIAL_STORE` to another, as a daemon doesn't take that variable from the shell that starts it.

### Keeping the key safe

- **An APNs key is team-scoped.** Apple's keys can push to every app of your team, in every environment, unless you limit them. Prefer a key scoped to one environment, or to this app's topic, when Apple's developer site offers it, so a leaked key can do less.
- **It lives in your credential store.** With the OS store (Keychain, Secret Service), it's encrypted at rest. The `file` store keeps it in `credentials/secrets.json` under your rho home, private to your user but **not encrypted at rest**. Anyone who can read your files can read the key.
- **Only your own daemon sends.** With push off, the daemon opens no connection to Apple and does no work per request.

## When the daemon sends

A session's **waiting spell** starts when it opens a request a person must answer, while none was open, the same moment the `input_requested` [hook](/hooks) fires. It ends once every such request is answered or withdrawn. The daemon sends at most one notification per spell, to every registered device. A question the daemon gave the session that started the asking one, which may answer it, starts no spell.

A spell also ends when its notification tells no one: you answered its request before the notification went, or it reached no device, as when the daemon can't read the registered devices, none is registered, or every one failed after the retries. The oldest other request that waits for you and has had no notification then starts a new spell, with a grace period and one notification of its own; if there is none, the next one to open does. What the machine's bot asks can wait for days, so it and a turn's requests each have a spell of their own, and neither holds back the other's notification. A notification that reached no device isn't sent again while its request waits for you. A session sends one notification about its requests at a time.

The notification waits out a **grace period** first and goes only if the request that started the spell is still open, so one you answer at your desk doesn't buzz your phone. The period is the `push.grace_secs` setting, 10 seconds by default; a change applies from the next spell.

**Delivery** is HTTP/2 to Apple's endpoint for the device's environment, with an ES256 provider token signed by your key and renewed every 40 minutes. A `429` or `5xx`, or no answer, is retried 5 times with a doubling gap from 1 second; anything else is not. When APNs answers `410 Unregistered` or `400 BadDeviceToken`, the device's token is dead and its registration is dropped; the app registers again when it next runs. The daemon logs failures by device name, never with a token or the payload.

### What waits on a surface

An agent can also leave something on a [surface](/tools-workspace#surfaces) that waits for you, and end its turn. The daemon sends one notification for that too, after the same grace period, and only if something that began to wait within it still does.

Any agent can mark as much as it likes, so these hold it back:

- **One for everything new.** What begins to wait during the grace period joins the same notification, which names the first and says how many more there are.
- **Then none until you come back** to the session: you open it, prompt or steer it, answer a request, or act on a surface. Having the session on screen as its turn ends doesn't count: the daemon ignores a `rho/session/seen` that comes within about 5 seconds of the session's job changing `state` for this. It learns that you opened the session only from a client that says so each time ([seen sessions](/protocol#seen-sessions)).
- **One that reaches no device doesn't count.** When the daemon can't read the registered devices, none is registered, or every one failed after the retries, the next thing that begins to wait sends a notification again. The lost one isn't sent again. What begins to wait while a notification is still being sent goes in one of its own, after a grace period, if that one fails or you came back to the session first.
- **Only for something new.** A surface written again, a part that comes back under its id, a reload and a restart send nothing. The daemon remembers the last 256 parts of each session.
- **Not for a session you put away:** one you snoozed, or marked done with nothing happening in it since.

If the daemon stops during the grace period, the next one waits a whole one again and then sends. If it stops while sending, that notification counts as one that reached no device. What begins to wait while push is off is never sent later.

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

The daemon sends one notification per waiting spell of a session, when it needs a person: an approval, a plan approval, a question, or a secret. It sends another kind for [what waits on a surface](#what-waits-on-a-surface). Apple, which carries it, sees the clear part only:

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
  | `rho.plan` | Leaving plan mode | None: open the app, where the person picks the permission mode to carry the plan out in |
  | `rho.question` | Questions for you | None: open the app |
  | `rho.secret` | A secret an MCP server reads | None: open the app |
  | `rho.surface` | None: something waits on a surface | None: open the app |

  Actions that answer from the lock screen are marked to need the device unlocked (`.authenticationRequired`), and answer with `rho/session/answer` through the bridge, with the `session` and `request` the sealed content names, and its `fingerprint` echoed. A notification can sit on the lock screen while its request closes and the daemon reloads the session or restarts. A daemon that names the `unique_input_ids` feature never gives a request's number to another request of the session, so such an answer gets `InputNotOpen` rather than approve a different request, and the app opens instead. A daemon that names the `answer_fingerprints` feature also refuses an answer whose `fingerprint` isn't what the open request asks, with `FingerprintMismatch`, and leaves that request open; the app opens instead then too ([answering from a notification](/protocol#answering-from-a-notification)). The app never computes a fingerprint: it echoes the one it got. An earlier daemon ignores `fingerprint`, so the app answers from the lock screen only on a connection whose hello names `answer_fingerprints`, and otherwise opens.
- **`thread-id`** groups a session's notifications: the session's id, or its SHA-256 when over 64 bytes. It's opaque, but it is in the clear.
- **`rho`** is the sealed content, below.

The request carries these headers:

| Header | Value | Why |
| --- | --- | --- |
| `apns-push-type` | `alert` | A notification the person sees. |
| `apns-topic` | the setup's `--topic` | The app it's for. |
| `apns-collapse-id` | the session's id (its SHA-256 when over 64 bytes) | A newer notification about a session's requests replaces an older one. One about its surfaces, and one about what the machine's bot asks, has an id of its own, so it replaces only its own kind, never a request you can still answer. |
| `apns-expiration` | now + 1 hour | Apple keeps trying a device it can't reach for an hour. Past that, "needs you" is likely stale: you've answered elsewhere or the turn moved on. |
| `apns-priority` | `10` | Delivered at once. |

## The sealed content

`rho` holds a [`PushContent`] sealed to the device's `key`:

```json
{"v": 1, "session": "sess-1", "request": 7, "fingerprint": "EcYTbjOkUQSGXUGCQXDDTg", "title": "Fix the flaky test", "question": "Run `cargo test`?", "choices": ["Allow once", "Deny"]}
```

| Field | |
| --- | --- |
| `v` | `1`. A device that reads another version shows the clear alert alone. |
| `session` | The session's id, which tapping opens and an answer names. |
| `request` | The open request's number, which an answer names. A daemon with the `unique_input_ids` feature never gives it to another of the session's requests; an earlier one starts the numbers over when it restarts or reloads the session. |
| `fingerprint` | What the request asked, as an opaque 22-character token. An answer echoes it, and a daemon with the `answer_fingerprints` feature refuses one that no longer matches with `FingerprintMismatch`. Don't compute it. |
| `title` | The session's title, cut to fit. |
| `question` | What the request asks, cut to fit: the command a tool would run, followed by the reason in parentheses if it has one and then the text it sends to a session, the plan's summary, or the first question. A reason can end with text an agent wrote, such as the prompt of a trigger with a check, in quotes. |
| `choices` | The answers the notification offers, in order: a tool approval's Allow once and Deny. Absent for any other request, which is answered in the app. |

Later versions may add fields; a device ignores ones it doesn't know.

A `rho.surface` notification holds a [`SurfacePushContent`] instead, version 2, sealed the same way:

```json
{"v": 2, "session": "sess-1", "title": "Release 3.32", "question": "Where should secrets be stored? (and 2 more)"}
```

It names no request, so there is nothing to answer from the lock screen. An app that reads only version 1 shows the clear alert. Read `v` first: it says which of the two the rest is. In Rust, `rho_protocol::open_surface_push` opens it.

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

The content's JSON gets at most 2800 bytes (`PUSH_CONTENT_MAX_BYTES`): sealing adds a 16-byte tag, base64url a third, and the clear part about 270 bytes with a machine name of up to 64 bytes and a session id the daemon hashes when it's longer. If even the shortest content doesn't fit, or the whole notification would still pass 4096 bytes, as with a very long machine name, the daemon sends the clear alert without `rho`.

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
[`SurfacePushContent`]: https://docs.rs/rho-protocol/latest/rho_protocol/struct.SurfacePushContent.html
