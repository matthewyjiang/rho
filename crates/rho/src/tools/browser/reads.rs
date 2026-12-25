//! The tools that read a page as text: `read_page`, `find` and
//! `get_page_text`.

use super::calls::Reply;
use super::documents::{count_frames, gather, Documents};
use super::refs::{Element, StaleRef};
use super::schema::FIND_LIMIT;
use super::snapshot::{self, Filter, Read};
use super::tabs::{answer, execution, OpenTab};
use super::text;
use rho_browser::CdpError;
use rho_sdk::tool::ToolError;

/// The visible text of the page's main content, or of the whole page.
const PAGE_TEXT: &str =
    "(document.querySelector('main, [role=\"main\"], article') ?? document.body)?.innerText ?? ''";

/// The accessibility tree of the page and its frames from `element`, or from
/// the top, cut at `limit` bytes.
pub(super) async fn read_page(
    open: &mut OpenTab,
    filter: Filter,
    depth: usize,
    element: Option<&str>,
    limit: usize,
) -> Result<Reply, ToolError> {
    let start = element
        .map(|name| Ok((name, open.refs.element(name)?.clone())))
        .transpose()
        .map_err(stale)?;
    let element_at = start.as_ref().map(|(_, element)| element);
    let documents = gather(open, filter, element_at).await?;
    let root = match &start {
        Some((name, element)) => root_of(open, &documents, name, element).await?,
        None => 0,
    };
    let read = Read {
        filter,
        depth,
        start: start.as_ref().map(|(_, element)| element.node),
    };
    let rendered = snapshot::render(&documents.all, root, &read, &mut open.refs)
        .ok_or_else(|| stale(StaleRef(element.unwrap_or_default().to_owned())))?;
    let mut notes = match filter {
        Filter::Visible | Filter::Interactive => {
            "[Viewport only; filter \"all\" reads the whole page.]\n".to_owned()
        }
        Filter::All => String::new(),
    };
    notes.push_str(&rendered.notes(depth));
    notes.push_str(&documents.missing.note());
    let mut body = rendered.text;
    if body.is_empty() {
        body.push_str(match (filter, &start) {
            (Filter::Interactive, _) => "No controls in the viewport.",
            (Filter::Visible | Filter::All, Some(_)) => snapshot::NOTHING_SHOWS,
            (Filter::Visible | Filter::All, None) => "No elements.",
        });
    }
    let from = match &documents.all[root].site {
        Some(site) => site.origin.clone(),
        None => documents.url.clone(),
    };
    Ok(Reply::text(text::fit_with_notes(
        text::framed(&from, body.trim_end()),
        &notes,
        limit,
        "Read less with a smaller depth, a ref, or filter \"interactive\".",
    )))
}

/// Which of `documents` has `element`, which `name` names.
async fn root_of(
    open: &OpenTab,
    documents: &Documents,
    name: &str,
    element: &Element,
) -> Result<usize, ToolError> {
    if let Some(why) = documents.unread.get(&element.document) {
        return Err(execution(format!(
            "The frame {name} is in could not be read: {why}."
        )));
    }
    let mut all = documents.all.iter();
    match all.position(|document| document.id == element.document) {
        Some(root) => Ok(root),
        None => {
            // Stale unless its frame is there, and only left out.
            open.node(name).await?;
            Err(execution(format!(
                "The frame {name} is in shows nothing in the viewport. scroll_to it, or read it with filter \"all\"; if that shows nothing either, the frame is hidden or did not answer."
            )))
        }
    }
}

/// The elements matching `query`, at most [`FIND_LIMIT`].
pub(super) async fn find(
    open: &mut OpenTab,
    query: &str,
    limit: usize,
) -> Result<Reply, ToolError> {
    let documents = gather(open, Filter::All, /*start*/ None).await?;
    let lines = snapshot::find(&documents.all, query, FIND_LIMIT, &mut open.refs);
    let body = if lines.is_empty() {
        format!("No elements match {query:?}.")
    } else {
        lines.join("\n")
    };
    let mut notes = snapshot::unread(&documents.all, &mut open.refs).note();
    notes.push_str(&documents.missing.note());
    let text = text::framed(&documents.url, &body);
    Ok(Reply::text(text::fit_with_notes(text, &notes, limit, "")))
}

/// The page's visible text, from its main content when it marks one. What
/// frames show is left out: raw text could pass for rho's own lines about
/// which site it is from.
pub(super) async fn page_text(open: &mut OpenTab, limit: usize) -> Result<Reply, ToolError> {
    let read = answer(async {
        let page = open.tab().page_frame().await?;
        // Sent in this order. The text fails once the tab shows another page.
        let (url, text) = tokio::join!(open.url(), page.evaluate(PAGE_TEXT));
        Ok::<_, CdpError>((url, text?))
    });
    let (url, value) = read
        .await
        .map_err(|error| execution(format!("the browser could not read the page: {error}")))?;
    let body = value.as_str().unwrap_or_default().trim();
    // The text stands without the count.
    let counted = count_frames(open).await;
    let mut note = match &counted {
        Err(_) => "[What frames show is left out; read_page reads it.]\n".to_owned(),
        Ok((0, _)) => String::new(),
        Ok((1, _)) => "[What 1 frame shows is left out; read_page reads it.]\n".to_owned(),
        Ok((count, _)) => {
            format!("[What {count} frames show is left out; read_page reads them.]\n")
        }
    };
    if let Ok((_, missing)) = counted {
        note.push_str(&missing.note());
    }
    Ok(Reply::text(text::fit_with_notes(
        text::framed(&url, body),
        &note,
        limit,
        "Use read_page with a ref to read one part.",
    )))
}

fn stale(error: StaleRef) -> ToolError {
    execution(error.to_string())
}
