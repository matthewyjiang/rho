---
title: Browser
---

Parent: [Tools and workspace](/tools-workspace).

The browser tools let the agent load web pages in a headless browser, read
them, look at them, and act on them: click, type and fill in forms. Use them
when a page needs a real browser: it renders with JavaScript, it is a local
dev server, or the agent needs to see the layout. For a plain article or
document, `fetch_content` is cheaper.

Only sessions the daemon runs have the tools. Delegated agents, workflow
agents, `rho run` and read-only sessions do not. A build without the default
`browser` Cargo feature has none of them.

## Tools

The model calls the browser tools through [`codemode`](/tools-workspace/codemode),
and the system prompt names them in one line, so a session that never browses
pays for that line, not twenty-four schemas. A screenshot a script takes reaches
the model with the `codemode` result.

| Tool | Role |
| --- | --- |
| `navigate` | Load an `http` or `https` URL, or go `back`, `forward` or `reload`. Opens a tab when none is open. |
| `read_page` | The page's accessibility tree as text, each element tagged with a reference such as `[ref_2]` |
| `find` | Up to 20 elements matching a plain description, such as "search field", in `read_page`'s format |
| `get_page_text` | The page's visible text: its main or article element's, else the whole page's |
| `screenshot` | An image of the viewport |
| `zoom` | A cropped, upscaled image of a region of the viewport. A frame that Chrome runs in a process of its own comes out blurry |
| `scroll` | Scroll at a viewport position, by 1 to 10 wheel notches of 100 px |
| `scroll_to` | Scroll a referenced element into view |
| `left_click`, `right_click`, `middle_click`, `double_click`, `triple_click` | Click a referenced element or a viewport coordinate, optionally holding keys such as `shift` |
| `hover` | Move the pointer over a referenced element or a viewport coordinate |
| `type` | Type text at the focus |
| `key` | Press a key (`Enter`), a chord (select all with `meta+a` on macOS or `ctrl+a` elsewhere) or a sequence (`Backspace Backspace`), up to 100 times |
| `form_input` | Set a text field, checkbox, radio button or select directly |
| `wait` | Wait up to 30 seconds, such as for a page to update |
| `new_tab`, `list_tabs`, `switch_tab`, `close_tab` | Manage the session's tabs |
| `read_console` | What the tab logged since it opened: messages, uncaught exceptions and the browser's own errors |
| `read_network` | The requests the tab made since it opened, or one of them in full |
| `javascript_exec` | Run JavaScript in the page and return its last expression's value. [Opt-in](#opt-in-tools) |
| `file_upload` | Set a file input's files from the upload directory. [Opt-in](#opt-in-tools) |

The tools take an optional `tab_id`, such as `tab-2`, and use the current tab
without one.

A tab a page opens, such as from a link with `target="_blank"`, a middle
click or `window.open`, becomes one of the session's tabs. The reply to the
call that opened it, or the next `list_tabs`, names it, and the current tab
stays current until the agent switches. A tab that closes itself, as a
sign-in popup does when it finishes, leaves the session's tabs the same way,
and frees its place; if it was current, the last tab opened becomes current.

Chrome shows a page in a process of its own, which can die, for lack of memory
or by a crash. The tab stays, with nothing in it. A call under way then ends at
once, and so does each later one that needs the page: it says which tab it was
and what Chrome reports, such as `killed`, which is all that is known of the
reason. `list_tabs` marks the tab. `read_console` and `read_network` still have
what came before, and `navigate` brings the tab back.

## Reading a page

`read_page` is the usual way in. With no `filter` it lists the elements in the
viewport; `interactive` keeps only controls, and `all` adds elements outside
the viewport. `depth` (default 15) and `ref` narrow it to part of the tree.
References stay valid until the page navigates, or for an element in a frame,
until that frame does; a stale one fails with a note to read the page again.

Output is capped at 50,000 bytes, or at the session's
[`max_output_bytes`](/configuration#tool-output-limit) when that is lower, and says when it was
cut. Screenshots are 1280×800 JPEGs.

Page content reaches the model framed as information from the page's origin,
not as instructions. Text hidden with `display: none`, `visibility: hidden` or
`aria-hidden` is left out. Page titles in tab lists are cut at 300
characters.

What a frame in the page shows, such as a payment form, is nested under the
frame's line, which names the frame's origin (scheme, host and port) when it
isn't the page's:

```text
Iframe "Card details" from "https://pay.example" [ref_12]
  textbox "Card number" [ref_13]
```

- **Sandboxed.** A frame that the page denies an origin of its own shows the one
  of its address, followed by `sandboxed`.
- **Left out.** Only the line shows for a frame a person couldn't see: hidden,
  transparent, under 10 pixels wide or high, or off the page's top or left. A read
  of the viewport also leaves out frames outside it. Reading such a frame by its
  reference says that it has nothing to show. A frame that something else covers
  still shows. One marked `aria-hidden` doesn't even show its line, like any
  such element.
- **Limits.** One frame, with the frames in it, adds at most 5,000 bytes, and all
  frames together 20,000, so that none crowds out the page. The reply says where
  something was cut. A read that starts at the frame's reference, or at one inside
  it, has only the limit of the whole read.
- **Slow frames.** A frame that doesn't answer within 2 seconds is left out, and
  the rest of the page still shows. The reply names the first three such frames
  and counts the others.
- **Dead frames.** A frame that Chrome runs in a process of its own can die alone.
  The reply says so, and the rest of the page works on. An action in that frame
  fails until the page is loaded again.

`find` searches the same frames. Of equal matches the page's own come first, and
a match in a frame of another origin names it. `get_page_text` leaves frames out
and says how many: their raw text could pass for the page's.

## Console and network

`read_console` and `read_network` show what went wrong on a page. rho records
both for every tab from the moment it opens, so the errors of a page's load
are there, also for a tab a page opened. Cross-site frames and workers are
recorded with the tab. Both tools only read, so Plan mode allows them.

**`read_console`** lists entries oldest first, each with its time (UTC), level,
place and the document it belongs to:

- what scripts log, as text: an object shows as `[object Object]`;
- uncaught exceptions, with their message, line and column. For a script from
  another origin the browser says only `Script error.`, without a place;
- unhandled promise rejections, with the reason when it is a primitive or an
  error with a message, and no place;
- the browser's own errors, such as a failed load or a blocked script.

`level`, `text` and `after` narrow it. Each read ends with the number to pass
as `after` for only what is new.

Exceptions come without a stack. `stacks: true` adds the stacks for the
documents the tab shows now, but **a page can notice that**: the browser has to
turn on a debugging feature that sites check for to spot automated browsers.
rho turns it off again after the read, but the browser has by then built the
text of each error the page logged or threw, and a page that set a trap for
that knows it. Without `stacks`, rho found no way for a page to tell, in some
35 pages written to try.

**`read_network`** lists one line per request: its id, method, status or
failure, type, size, time and URL. `failed`, `type`, `text` and `after` narrow
it. With `request_id` it shows that request's headers and bodies, or a
WebSocket's messages. The browser keeps the bodies, not rho, and lets go of
them when the page or the frame that made the request navigates, or when newer
ones fill its buffer; the reply then says so. Binary bodies are described, not shown.

Not recorded: exceptions in a window that another page writes into with
`document.write`, unhandled rejections in workers, and what service workers and
shared workers do.

rho keeps the latest 256 KiB of a tab's console and 512 KiB of its requests,
with at most 16 KiB for one message, URL or header. Every read says how many
entries were dropped, what was cut, and by which limit.

While rho records requests, the browser keeps some memory for each one. So that
a page left open does not grow without limit, rho restarts the recording after
2,000 requests of one page, once none is under way, and after 4,000 in any case.
A cross-site frame or a worker counts on its own.
The page does not notice. Bodies from before a restart are gone, and a request
made at that very moment may be missing; the reply says so. A request whose end
rho may have missed, for this or another reason, shows `no end seen` and why.

### Hidden credentials

Both tools hide credentials and show `[redacted: 16 to 63 characters]` instead:

- `Authorization`, `Cookie`, `Set-Cookie` and API-key headers, keeping the
  scheme and cookie names;
- user names and passwords in URLs, and query or fragment values such as
  `token`, `code` and `signature`;
- fields named like a password, token or key in forms, multipart bodies, HTML
  inputs and JSON at any depth, also when the JSON is cut or invalid;
- tokens known by their form, such as JWTs, `sk-…`, `ghp_…` and private keys.

They cannot tell a secret in prose, in a URL's path, on the line after its
name, after `=>`, past a doubled quote in a quoted value (`'it''s …'`), or under
a name that says nothing or is spelled with escapes, such as `"x": "hunter2"`. Do not rely on them with accounts whose
data the model must not see.

## Acting on a page

A click on a reference scrolls the element into view and clicks the center
of its box. When another element covers that point, such as a cookie banner,
the click fails and says what covers it, rather than landing on the cover.
A hidden element cannot be clicked. A click by coordinate lands wherever it
is aimed.

`type` presses a key for each character a US keyboard types, Enter for a line
break and Tab for a tab, which moves the focus, and inserts other characters,
such as `é` or emoji, one at a time as an input method would. `key` takes key names such
as `Enter`, `Tab`, `Escape`, `Backspace`, `ArrowUp`, `PageDown` and `F5`, or
a single character, joined with `ctrl`, `alt`, `shift` or `meta` by `+`. A
chord with `ctrl`, `alt` or `meta` types nothing.

`form_input` sets a field the way typing or a click would, so the page's own
handlers see the change: a string or number for a text field, `true` or
`false` for a checkbox or radio button, and an option's value or visible text
for a select. It refuses a disabled or read-only field, a file input, a
disabled option, and a value the field does not take, and says why, leaving
the field as it was.

Each action returns once the page, and the frame that got it, has acted on it;
a frame that no longer shows is waited for up to 1 second. When it starts a
navigation, such as a click on a link or Enter in a form, it returns once the
next page loads, or can be read while it goes on
[loading](#the-browser), at most 30 seconds. A navigation the page starts later, from
a timer, is not waited for; use `wait` or read the page again.

### Frames

References to elements in frames work like those in the page, for clicks,
`hover`, `form_input`, `scroll_to` and `file_upload`. A click by coordinate and
what `type` and `key` send can go to a frame too, also one from another origin.

- **Permission.** When a frame of another origin gets the action, the policy is
  asked about that frame as well as about the page (see
  [Permissions](#permissions)). `scroll_to` asks about neither, and doesn't let
  `type` or `key` send keys to the frame.
- **Typing.** Keys go to whatever has the keyboard focus, and a frame can take
  the focus by script. So `type` and `key` send keys to a frame of another origin
  only if the agent's last action in the tab was in that frame, such as a click
  on its field or a `form_input`. Otherwise they stop, name the frame's origin and say to click the
  field first. The same holds after the frame or the tab navigated, or a person
  drove the browser. rho checks this before every key, so a frame that takes the
  focus in the middle of a text gets at most one character of it, and the typing
  stops. If the page takes the focus back before the next check, the typing goes
  on, and the frame can get another character the next time. The reply then says
  that the focus moved and to check the field, as some characters may be missing. A reply that typing
  stopped says how many characters were typed, never which.
- **When rho can't tell** which frame would get an action, because the page's
  frames are just changing, one doesn't answer, or a click is within a pixel of a
  frame's edge, it stops and says so.

A page can put a frame under the pointer, or move the focus, in the moment
between rho's check and the click or key.

## Opt-in tools

Two tools are offered only when `[browser]` in the
[configuration](/configuration#browser) turns them on. A session that
starts after the change gets them, and the running browser keeps going.

- **`javascript_exec`**, with `javascript_exec = true`. It runs the model's
  JavaScript in the page with the page's own privileges, so a script can
  read the page's cookies and storage and send requests as the page. It
  returns the value of the last expression as text: plain data as JSON, and
  an element or a function as the browser console describes it. A script,
  and a promise it returns, get 10 seconds; the page stops a script still
  running then, so a runaway loop cannot keep the tab busy. A script that
  throws fails with what it threw. A script that navigates returns once the
  next page is ready. If the tab goes to another page just as the script is
  sent, the call fails and says so, as the script may have run there.
- **`file_upload`**, with `upload_dir` set. It sets the files of an
  `<input type="file">` the model names by ref, from paths absolute or
  relative to `upload_dir`. A path that leads outside that directory, after
  following links, is refused, and so is a directory or more files than the
  input takes. Put in `upload_dir` only what the agent may send to a site.

Both are page actions, so each asks the permission policy, and Plan mode
refuses them.

## The browser

The daemon runs one browser, started on the first browser call and closed
once no session has used it for [`browser.unload_idle_after`](/configuration#browser)
(5 minutes by default). A client watching one of a session's tabs, such as
Rho UI's browser panel, counts as using it, so the browser stays open while
you watch. A person who has taken it over counts as using it too, and so does a
[download](#downloads) that is still running. Each session gets a browser context of its own, so
sessions share no cookies or storage with each other, and the browser's
profile is fresh and empty, so nothing is shared with your own browser.
Closing the session closes its tabs. Once no loaded session has a browser
context left, the browser closes right away.

When the browser closed since a session's last call, because it went idle or
crashed, the next call starts it again and tells the model that the session's
earlier tabs and references are gone.

You can take a session's browser over from a client such as Rho UI and drive
its tabs yourself: click, type, scroll, navigate, and open or close tabs. This
works in any session rho's own loop runs, also one whose agent's `tools:` leave
out the browser; its agent still can't browse. While
you drive it, the agent's browser calls wait. They go on once you hand the
browser back or your client disconnects, and the model is told that a person
drove the browser, so references from its earlier reads may be stale.

A mouse button or a key you still hold down then is released, before the agent's
next input or that of a person who takes over from you. rho cancels a drag and
drop, and releases the button outside the page, so that it clicks nothing. A page
that handles drags itself, such as a map or a slider, sees your drag end there.

What you drag out of a frame that runs in a process of its own, as each frame from
another site does, or into one, isn't dropped. An image you drag reaches the
page without its file.

When the page you drive crashed, its last picture stays, and a click, a key or
text is refused with "This page crashed. Reload to bring it back." The client's
Reload does; the F5 key does not reload a page here, crashed or not.

While you drive, the tabs render at the size of the view you watch them in,
when your client reports it, from 320 by 256 up to 4096 by 4096 CSS pixels,
and follow it as you resize it. Once you hand the browser back they return to the agent's 1280 by 800,
which the panel shows scaled to fit.

Each session may have 10 tabs open. A tab a page opens past that is closed,
and the reply says so.

A page that keeps loading, such as for a picture whose server never answers,
does not hold up the agent once its text is there: when it shows 1,000
characters outside links, menus, banners and frames and got no longer for 3
seconds, or when only pictures, media, fonts, stylesheets and beacons are
missing and its text got no longer for 5. The page goes on loading, and the
reply counts what is still missing and names up to two hosts it is from. Any
other load gives up after 30 seconds and stops, so the tab shows what had
loaded by then. Any other call to the browser gives up after 10 seconds.

A page may send the tab on by itself, as a sign-in does. When it is replaced
while it loads, the agent gets the page that replaced it. The same holds when
it has loaded and is already on its way to another address, or refreshes to one
within 5 seconds. A page that reloads itself, also with another query, is
returned as it is, and so is a slideshow once it comes round. The 30 seconds are
for all of these pages together. A next page that is still loading by then is
stopped: the tab stays on the one before, and the reply says where it was going.
A refresh that is still due goes ahead. When 20 pages in a row have sent the tab
on, rho stops it there, and the reply says that it kept moving.

Chrome does not say that a script will send the tab on later, so a page that has
loaded, shows fewer than 200 characters outside links, menus and banners, and
still waits for data is returned with a note that it may fill in or move on. A
page that offers something to click or fill in outside its menus gets the note
only if it also shows progress or an endless animation, so most finished forms
do not. A short message with no link or button may get it for nothing.

When a person drives, the wait ends at the first page that has loaded, and that
page then goes on by itself.

The tab answers dialogs a page opens: it dismisses `alert`, `confirm` and
`prompt`, and accepts a leave-page prompt, then tells the model what each
said.

## Downloads

What a page downloads is saved in `downloads` in the session's
[temp directory](/daemon), which only you can read. A click on a link that
downloads and `navigate` to a file's address both work. The reply says each
file's path, size and source. A file that takes longer than half a second is
reported as still downloading, and the replies to later browser calls, `wait`
included, say how far it is and where it was saved.

- **Names** come from the site, so rho makes them safe: no directories,
  control or invisible characters, leading dots or dashes, Windows device names,
  or characters a shell or Windows gives a meaning. A long name is cut and keeps
  its extension. When a name is taken, the new file gets a number, as in
  `report (1).pdf`. A download never replaces a file.
- **Limits:** a file may have 2 GiB, and `downloads` may hold 4 GiB with what is
  still downloading. A download that passes either is cancelled, and the reply
  names the limit. When several run at once, those that began first get the room.
  Delete files from `downloads` to make room. When 20 downloads wait to be
  reported, further ones are cancelled.
- **Free space:** downloads leave 512 MiB free on the file system `downloads` is
  on. One that wouldn't is cancelled, when its site states a size or while it
  runs, and the reply says how much is free and how much the file needs. Two may
  both start although only one fits: then one is cancelled on the way, in one
  session the one that began last, in different sessions either. rho then waits
  up to 3 seconds for its space to come back before it cancels another, unless
  less than half of the 512 MiB is left. On Linux, where that file system is in
  memory (tmpfs or ramfs), 512 MiB of the machine's available memory stay free
  too, and the reply says which of the two ran short. That doesn't count swap or
  the memory limit of a container rho runs in, and nothing stops other programs
  from using up what downloads left.
- **Long downloads:** a running download keeps the browser open, however long
  it takes and whether or not the agent makes more calls. One that gets no new
  bytes for 60 seconds is cancelled, and the reply says so. It doesn't keep the
  session loaded: a session no client follows
  [unloads](/daemon#unloading-idle-sessions) once idle, which cancels it. The
  agent can keep its turn going with `wait`, whose reply says when the file was
  saved. If the unload cut a download off, the next browser call after the
  session opens again says so, unless the daemon restarted in between: then it
  goes unreported.
- **Unfinished downloads** stay out of `downloads`. One is cancelled and deleted
  when it fails, when its tab is closed, and when the session closes or unloads.
  A frame that is gone from the page by then isn't counted as the tab's, so its
  download goes on within the limits and is reported. A download that a frame in
  the page starts, and that fails before the browser has made its file, goes
  unreported. What a crashed daemon left is deleted when the next one opens its
  first page; so is a file that Chrome on Windows still had open as its session
  closed.
- **Network:** downloads follow the same address rules as pages, described under
  [Permissions](#permissions), so none comes from a link-local or metadata
  address.

rho never opens or runs a downloaded file, and saves it without execute
permission. It doesn't check what is in it: treat it as you would any file from
the web. A page can start a download without being asked, and the agent can then
read the file, so its text is as untrusted as the page's.

Deleting the session deletes its downloads, except when `rho sessions rm` runs
with a `TMPDIR` that is neither the daemon's nor a session's, as in a Nix shell.
Otherwise they stay until the system clears its temp files: Linux and macOS do so
on a schedule or at a restart, and Windows only when you or Storage Sense clean
up.

## Permissions

`navigate` asks the session's permission policy for network access to the URL,
as `fetch_content` does. Every tool but `wait` declares network access. Each
page action (a click, `hover`, `type`, `key` or `form_input`) asks the policy
too, naming the page it acts on. When a [frame](#frames) of another origin gets
the action, the policy is asked a second time, naming that frame's address, and
both must be allowed. For an `about:srcdoc` frame, that is the address of the
frame around it, which wrote it. Any other frame without an `http` or `https`
address goes by its origin, so a `blob:` one by the site that made it, or, with
no origin either, by its scheme alone, such as `data:`. If the tab has moved to
another site than the one the policy was asked about, a page action stops. Plan
mode refuses page actions, since one can
submit a form, and still lets the agent load, read and look at pages. Only
`http` and `https` URLs load. A URL without a scheme is `https`, except
`localhost`, `*.localhost` and private network addresses, which are `http`.

Unlike `fetch_content`, the browser may load `localhost`, `*.localhost` and
private network addresses (10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16 and
IPv6 unique-local), so the agent can check a local dev server.

It never connects to link-local addresses (169.254.0.0/16 and `fe80::/10`)
or a cloud provider's metadata address (169.254.169.254, `fd00:ec2::254` and
100.100.100.200), where a cloud machine's credentials can be read. The one
exception is a host name sent to [your own proxy](#your-own-proxy) when it
is an `http://` or `socks5h://` proxy, which looks the name up itself, so
where it connects is up to it. Two checks hold this:

- **Every page and frame.** The browser checks each one before loading it,
  not just the URL the agent typed: a redirect, a history step, a link the
  page follows, a popup or a frame that leads there is refused too. A host
  name is looked up first, and refused if any of its addresses is. A refused
  page fails with `net::ERR_BLOCKED_BY_CLIENT`, and `navigate` says why, also
  when it was a page on the way that led there.
- **Every connection.** The browser makes all its connections, for pages,
  images, scripts, `fetch` and WebSockets alike, through a proxy inside rho,
  which listens on 127.0.0.1 at a new port each time the browser starts.
  Chrome hands it each host name instead of looking the name up itself, so
  rho's lookup is the only one and the address it checked is the one it
  connects to. A name whose DNS answer changes between lookups, as in a DNS
  rebinding attack, cannot slip a refused address past the check, except
  through a proxy of yours that looks names up itself. A refused
  connection fails with `net::ERR_SOCKS_CONNECTION_FAILED`, and `navigate`
  says why.

### Your own proxy

If your network reaches the web only through a proxy, the browser uses it as
rho's model requests do: `HTTPS_PROXY`, `HTTP_PROXY`, `ALL_PROXY` and
`NO_PROXY`, and on macOS and Windows the system's proxy settings. rho's proxy
connects through yours:

- **What it asks for.** An `http://` or `socks5h://` proxy is asked for the
  host name and looks it up itself, so rho refuses only the addresses the
  browser names directly. A `socks5://` proxy is asked for an address, which
  rho looks up and checks first, as curl does.
- **Which one.** The proxy sees only a host and a port, so port 80 uses
  `HTTP_PROXY`, port 443 uses `HTTPS_PROXY`, and any other port whichever of
  the two is set.
- **What skips it.** Loopback and `*.localhost` never go through your proxy,
  and hosts in `NO_PROXY` connect directly, after rho's check.
- **What it cannot do.** Every connection through an HTTP proxy is a
  `CONNECT`, including to plain `http` sites; a proxy that allows `CONNECT`
  only to port 443, as Squid does by default, refuses the rest. A proxy
  that asks for a password is not supported: NTLM and Negotiate are not, and
  credentials in the variable's URL are refused, as below. Proxy
  auto-config (PAC) files and the macOS list of proxy exceptions are not
  read.
- **What stops the browser.** A proxy with another scheme, such as
  `https://` or `socks4://`, or with a user name and password in its URL,
  stops the browser from starting, with an error that names it. rho's proxy
  takes connections from any account on the machine, as Chrome cannot sign
  in to it, so it never holds your credentials. `rho browser install` still
  downloads the browser first.

Installing the browser, choosing another one, and running it without the
sandbox: [Configuration](/configuration#browser).
