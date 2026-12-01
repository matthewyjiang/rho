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
real pipes. The tests that drive a real browser are ignored by default:

```bash
RHO_BROWSER_EXECUTABLE=/path/to/chrome-headless-shell \
  cargo test -p rho-browser --test live_browser -- --ignored
```
