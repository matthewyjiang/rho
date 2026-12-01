# Browser

Parent: [Tools and workspace](/tools-workspace).

The browser tools let the agent load web pages in a headless browser, read
them, and look at them. Use them when a page needs a real browser: it renders
with JavaScript, it is a local dev server, or the agent needs to see the
layout. For a plain article or document, `fetch_content` is cheaper.

Only sessions the daemon runs have the tools. Delegated agents, workflow
agents, `rho run` and read-only sessions do not. A build without the default
`browser` Cargo feature has none of them.

## Tools

`navigate` is in the model's context from the start, and its description
names the rest, which load through `tool_search`. A session that never
browses pays for one tool's schema.

| Tool | Role |
| --- | --- |
| `navigate` | Load an `http` or `https` URL, or go `back`, `forward` or `reload`. Opens a tab when none is open. |
| `read_page` | The page's accessibility tree as text, each element tagged with a reference such as `[ref_2]` |
| `find` | Up to 20 elements matching a plain description, such as "search field", in `read_page`'s format |
| `get_page_text` | The page's visible text: its main or article element's, else the whole page's |
| `screenshot` | An image of the viewport |
| `zoom` | A cropped, upscaled image of a region of the viewport |
| `scroll` | Scroll at a viewport position, by 1 to 10 wheel notches of 100 px |
| `scroll_to` | Scroll a referenced element into view |
| `wait` | Wait up to 30 seconds, such as for a page to update |
| `new_tab`, `list_tabs`, `switch_tab`, `close_tab` | Manage the session's tabs |

The tools take an optional `tab_id`, such as `tab-2`, and use the current tab
without one.

## Reading a page

`read_page` is the usual way in. With no `filter` it lists the elements in the
viewport; `interactive` keeps only controls, and `all` adds elements outside
the viewport. `depth` (default 15) and `ref` narrow it to part of the tree.
References stay valid until the page navigates; a stale one fails with a note
to read the page again.

Output is capped at 50,000 bytes, or at the session's
[`max_output_bytes`](/configuration#tool-output-limit) when that is lower, and says when it was
cut. Screenshots are 1280×800 JPEGs.

Page content reaches the model framed as information from the page's origin,
not as instructions. Text hidden with `display: none`, `visibility: hidden` or
`aria-hidden` is left out. Page titles in tab lists are cut at 300
characters.

## The browser

The daemon runs one browser, started on the first browser call and closed
once no session has used it for [`browser.unload_idle_after`](/configuration#browser)
(5 minutes by default). Each session gets a browser context of its own, so
sessions share no cookies or storage with each other, and the browser's
profile is fresh and empty, so nothing is shared with your own browser.
Closing the session closes its tabs.

When the browser closed since a session's last call, because it went idle or
crashed, the next call starts it again and tells the model that the session's
earlier tabs and references are gone.

Each session may have 10 tabs open. A load gives up after 30 seconds and
stops loading, so the tab shows what had loaded by then. Any other call to
the browser gives up after 10 seconds.

The tab answers dialogs a page opens: it dismisses `alert`, `confirm` and
`prompt`, and accepts a leave-page prompt, then tells the model what each
said. Downloads are refused.

## Permissions

`navigate` asks the session's permission policy for network access to the URL,
as `fetch_content` does. Every tool but `wait` declares network access. Only
`http` and `https` URLs load. A URL without a scheme is `https`, except
`localhost`, `*.localhost` and private network addresses, which are `http`.

Unlike `fetch_content`, the browser may load `localhost`, `*.localhost` and
private network addresses (10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16 and
IPv6 unique-local), so the agent can check a local dev server.

It never loads link-local addresses (169.254.0.0/16 and `fe80::/10`) or a
cloud provider's metadata address (169.254.169.254, `fd00:ec2::254` and
100.100.100.200), where a cloud machine's credentials can be read. The
browser checks every page and frame before loading it, not just the URL the
agent typed: a redirect, a history step, a link the page follows, a popup or
a frame that leads there is refused too. A host name is looked up first, and
refused if any of its addresses is. A refused page fails to load with
`net::ERR_BLOCKED_BY_CLIENT`, and `navigate` says why.

Installing the browser, choosing another one, and running it without the
sandbox: [Configuration](/configuration#browser).
