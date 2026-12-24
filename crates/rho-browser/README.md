# rho-browser

The browser engine driver of [Rho](https://github.com/matthewyjiang/rho). It
launches [chrome-headless-shell](https://developer.chrome.com/blog/chrome-headless-shell)
and speaks the [Chrome DevTools Protocol](https://chromedevtools.github.io/devtools-protocol/)
(CDP) to it over `--remote-debugging-pipe`.

- **No debug port.** CDP runs over two anonymous pipes, so no other local
  process can attach to the browser.
- **The browser dies with its owner.** When the last `Connection` is dropped,
  or the owning process dies, the browser reads the end of its pipe and
  exits. Dropping a `Browser` kills it outright.
- **One pipe, many sessions.** `Connection` multiplexes overlapping calls and
  pairs each with its response by id. `Connection::attach` attaches to a target
  in flattened mode and returns a `PageSession`, whose calls and events are
  scoped to that target. When the browser detaches the session, its event
  stream ends and its waiting calls fail.
- **Bounded event queues.** Each subscriber queues up to `EVENT_BUFFER` events;
  one that falls further behind is cut off with `StreamEnd::Lagged`.
- **A typed subset.** `cdp` covers the commands and events Rho uses;
  `call_raw` sends anything else.

It knows nothing about agent tools, permissions or Rho sessions; the Rho
daemon builds those on top.

## Getting the browser

Each release pins one [Chrome for Testing](https://googlechromelabs.github.io/chrome-for-testing/)
build of chrome-headless-shell, with the sha256 and size of its archive for
each platform: Linux x64 and arm64, macOS arm64 and x64, and Windows x64.
`install::Install::ensure` downloads the archive for this platform, refuses it
as soon as it outgrows its pinned size or if its sha256 differs, unpacks it,
and moves it into place whole under `chrome-headless-shell/<version>/<platform>/`.
Builds of older pins are removed afterwards; newer ones stay, for a newer rho
sharing the same root. On another platform, pass a
system Chrome or Chromium to `LaunchOptions` instead.

When the browser will not start, `diagnose::diagnose` checks, on Linux, for
missing shared libraries and for a kernel that keeps Chrome's sandbox from
starting, as Ubuntu 24.04's does.

To move the pin, run `python3 scripts/pin_chrome_headless_shell.py <version>`
(or `--latest-stable`). It downloads each platform's archive once, checks that
it holds only regular files and the executable where rho looks for it, and
rewrites `src/install/pin.rs`.

## Sharing one browser

`manager::Manager` keeps one browser for many users, such as Rho's sessions:

- **Started on first use.** Nothing runs until `Manager::context` is first
  called. Callers that arrive together share one launch. With
  `Executable::Pinned`, a missing build is downloaded first.
- **A context per user.** Each user gets its own browser context: its own
  cookies, storage and cache. `Manager::release` disposes of it and closes its
  tabs.
- **A fresh profile per launch,** created under `ManagerOptions::profiles_dir`
  and removed when that browser closes.
- **Closed when idle.** The browser stays open while any `Context` is held, and
  closes once none has been for `ManagerOptions::unload_idle_after`. When every
  user's context has been released, it closes as soon as none is held.
- **Started again when lost.** After the browser closed while idle, or exited,
  the next call starts a new one. `Context::opened` returns `Opened::Replaced`
  for a user whose earlier context went with it, so the caller can say its
  tabs are gone.
- **Downloads on request.** `Manager::context` denies them.
  `Manager::context_saving` saves them to a directory of the user's under safe
  names, never over another file, and within limits on each file and on the
  directory (`downloads`). It reports each one, keeps the browser open while one
  runs, ends one that gets no new bytes for `STALL_LIMIT`, and deletes what did
  not finish.
- **Diagnosed when it won't start.** When the browser exits before it
  answers, the error carries the problems `diagnose::diagnose` found that
  could explain that exit. A browser that could not be run, or that hung,
  is not diagnosed, so its error lists no problems. The manager never
  retries without the sandbox.
- **Every load checked.** `ManagerOptions::navigation` decides, before the
  request is sent, whether each page and frame may load, in every tab
  (`guard`).
- **Every connection through the caller.** Each browser makes all its
  connections through a SOCKS5 server on 127.0.0.1, at a new port per
  launch, which opens each with `ManagerOptions::connect` (`proxy`). Chrome
  hands it host names, not addresses, so the caller does the only lookup.
  `proxy::upstream` connects through a proxy of the user's own, and
  `proxy::connect_first` races a host's addresses as RFC 8305 does.

## The pipe on each platform

| Platform | How the browser gets its ends |
| --- | --- |
| Linux, macOS | The browser reads CDP from fd 3 and writes to fd 4. They are moved there in the child just before `exec`. |
| Windows | The browser's ends are inheritable handles, named in `--remote-debugging-io-pipes=<read>,<write>`. |

Rho's own ends are never inheritable. On Windows, another child process that
spawns at the moment the browser does can inherit the browser's ends too, and
keep Rho's read end open after the browser exits. So the browser's exit, not
the end of the pipe, is what closes the connection: every waiting call then
fails with `CloseReason::Exited`. When the pipe ends first, the browser gets
5 s to exit on its own before it is killed.

## Example

```rust
use rho_browser::cdp::{page, target};
use rho_browser::{Browser, LaunchOptions};

async fn open_example(profile: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    let browser = Browser::launch(&LaunchOptions::new("chrome-headless-shell", profile)).await?;
    let connection = browser.connection();
    let tab = connection
        .call(&target::CreateTarget { url: "about:blank".to_owned(), browser_context_id: None })
        .await?;
    let page = connection.attach(&tab.target_id).await?;
    page.call(&page::Navigate { url: "https://example.com".to_owned() }).await?;
    browser.close().await;
    Ok(())
}
```

## Tests

`cargo test -p rho-browser` runs the connection against a fake browser on
real pipes, and installs archives built by the tests from a local HTTP
server. The tests that drive a real browser or download the pinned one are
ignored by default:

```bash
RHO_BROWSER_EXECUTABLE=/path/to/chrome-headless-shell \
  cargo test -p rho-browser --test live_browser -- --ignored
# Downloads about 130 MB.
cargo test -p rho-browser --test live_install -- --ignored
```
