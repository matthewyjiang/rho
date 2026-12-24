//! A browser for tests: a bash script that answers rho over the real CDP
//! pipe, so a test runs the manager, the service and their timers without
//! Chrome. Its frames come on demand: a screencast draws one as it starts,
//! then one for each ack rho sends, three in all: then its page is at rest.

use std::path::{Path, PathBuf};

/// What the browser does once told to close.
#[derive(Clone, Copy, Debug)]
pub(crate) enum OnClose {
    /// Exits cleanly, as Chrome does.
    Exit,
    /// Never answers, so it stays closing until rho kills it.
    Hang,
}

/// Writes the browser into `dir`, answering its path.
pub(crate) fn install(dir: &Path, on_close: OnClose) -> PathBuf {
    let on_close = match on_close {
        OnClose::Exit => "exit",
        OnClose::Hang => "hang",
    };
    let executable = dir.join("fake-browser");
    let script = SCRIPT.replace("ON_CLOSE", on_close);
    crate::executable::write_program(&executable, &script);
    executable
}

/// Each answer has every field the calls rho makes here read. A call's id
/// is its first `"id":`, the key rho writes first. Every attach gets a
/// session of its own, and so does a new tab, as with auto-attach; closing the one tab, `tab`, detaches them all.
///
/// A frame is a JPEG of nothing but the segment that states its size: the
/// viewport the tab was last told to render at, scaled down to fit what the
/// screencast asked for, as Chrome scales it.
const SCRIPT: &str = r##"#!/bin/bash
sessions=0
number() { number=${call#*\"$1\":}; number=${number%%[,\}]*}; }
send() { printf '%s\0' "$1" >&4; }
draw() {
  ((frames++ < 3)) || return
  local size wide=$width high=$height
  ((wide > max_wide)) && high=$((high * max_wide / wide)) wide=$max_wide
  ((high > max_high)) && wide=$((wide * max_high / high)) high=$max_high
  printf -v size '\\x%02x' $((high >> 8)) $((high & 255)) $((wide >> 8)) $((wide & 255))
  send '{"method":"Page.screencastFrame","sessionId":"'"$session"'","params":{"sessionId":1,"data":"'"$(printf "\xff\xd8\xff\xc0\x00\x08\x08$size\x00" | base64)"'","metadata":{"deviceWidth":'"$width"',"deviceHeight":'"$height"',"timestamp":1}}}'
}
while IFS= read -r -d '' call <&3; do
  number id; id=$number
  session=${call##*\"sessionId\":\"}; session=${session%%\"*}
  case $call in
    *'"Browser.close"'*) [ ON_CLOSE = hang ] && continue ;;
    *'"Target.attachToTarget"'*)
      sessions=$((sessions + 1))
      send '{"method":"Target.attachedToTarget","params":{"sessionId":"session-'$sessions'"}}' ;;
    *'"Emulation.setDeviceMetricsOverride"'*)
      number width; width=$number; number height; height=$number ;;
    *'"Page.startScreencast"'*)
      number maxWidth; max_wide=$number; number maxHeight; max_high=$number; frames=0 ;;
  esac
  send '{"id":'$id',"result":{"protocolVersion":"1.3","product":"fake","userAgent":"fake","browserContextId":"context","targetId":"tab","sessionId":"session-'$sessions'","frameTree":{"frame":{"id":"frame","loaderId":"loader","url":"about:blank"}}}}'
  case $call in
    *'"Browser.close"'*) exit 0 ;;
    *'"Target.createTarget"'*)
      sessions=$((sessions + 1))
      send '{"method":"Target.attachedToTarget","params":{"sessionId":"session-'$sessions'","targetInfo":{"targetId":"tab","type":"page","title":"","url":"about:blank"},"waitingForDebugger":true}}' ;;
    *'"Page.startScreencast"'* | *'"Page.screencastFrameAck"'*) draw ;;
    *'"Target.closeTarget"'*)
      for ((n = 1; n <= sessions; n++)); do
        send '{"method":"Target.detachedFromTarget","params":{"sessionId":"session-'$n'"}}'
      done ;;
  esac
done
"##;
