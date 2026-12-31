use std::{borrow::Cow, ops::Range, sync::OnceLock};

use katex::{KatexContext, OutputFormat, Settings, StrictMode, StrictSetting};
use pulldown_cmark::{html, CowStr, Event, Options, Parser, Tag, TagEnd};

/// Remove actual Markdown images and their reference definitions together.
/// The parser leaves image syntax inside code untouched.
pub(super) fn without_images(text: Cow<'_, str>) -> Cow<'_, str> {
    if !text.contains("![") {
        return text;
    }
    let mut parser = Parser::new_ext(&text, DIALECT).into_offset_iter();
    let mut ranges = Vec::new();
    let mut definitions = Vec::new();
    let mut linked = std::collections::HashSet::new();
    while let Some((event, range)) = parser.next() {
        let (id, image) = match event {
            Event::Start(Tag::Image { id, .. }) => {
                ranges.push(range);
                (id, true)
            }
            Event::Start(Tag::Link { id, .. }) => (id, false),
            _ => continue,
        };
        if let Some(def) = parser.reference_definitions().get(&id) {
            if image {
                definitions.push(def.span.clone());
            } else {
                linked.insert(def.span.start);
            }
        }
    }
    ranges.extend(
        definitions
            .into_iter()
            .filter(|def| !linked.contains(&def.start)),
    );
    if ranges.is_empty() {
        return text;
    }
    ranges.sort_unstable_by_key(|range| range.start);
    let mut remaining = String::new();
    let mut offset = 0;
    for range in ranges {
        if offset < range.start {
            remaining.push_str(&text[offset..range.start]);
        }
        offset = offset.max(range.end);
    }
    remaining.push_str(&text[offset..]);
    Cow::Owned(remaining)
}

const DIALECT: Options = Options::ENABLE_TABLES
    .union(Options::ENABLE_STRIKETHROUGH)
    .union(Options::ENABLE_TASKLISTS)
    .union(Options::ENABLE_MATH);

pub(super) fn write_html(out: &mut impl std::io::Write, text: &str) -> std::io::Result<()> {
    // A zero-byte write lets a cancellable sink stop preparation without
    // flushing a partial chunk or changing the rendered bytes.
    let prepared = prepare_math(text, || out.write(&[]).map(drop))?;
    let context = math_context();
    let mut settings = Settings {
        output: OutputFormat::Mathml,
        // The default, `Warn`, prints to stderr, which `/export` shares with
        // the TUI's screen.
        strict: StrictSetting::Mode(StrictMode::Ignore),
        ..Settings::default()
    };
    let parser = Parser::new_ext(&prepared.source, DIALECT)
        .into_offset_iter()
        .map(|(event, range)| {
            if let Ok(index) = prepared
                .math
                .binary_search_by_key(&range.start, |math| math.placeholder_range.start)
            {
                let math = &prepared.math[index];
                return math_event(context, &mut settings, &math.tex, math.display, math.syntax);
            }

            match event {
                Event::Html(raw) | Event::InlineHtml(raw) => Event::Text(raw),
                Event::Start(Tag::Link {
                    dest_url,
                    link_type,
                    ..
                }) => {
                    if matches!(
                        link_type,
                        pulldown_cmark::LinkType::Autolink | pulldown_cmark::LinkType::Email
                    ) {
                        Event::Text("".into())
                    } else {
                        Event::Text(format!("{dest_url} · ").into())
                    }
                }
                Event::End(TagEnd::Link) | Event::End(TagEnd::Image) => Event::Text("".into()),
                Event::Start(Tag::Image { dest_url, .. }) => {
                    let path = if dest_url.starts_with("data:") {
                        "embedded image"
                    } else {
                        &dest_url
                    };
                    Event::Text(format!("Image: {path} ").into())
                }
                Event::InlineMath(tex) if is_ambiguous_inline_math(&prepared.source, range.end) => {
                    Event::Text(CowStr::Boxed(format!("${tex}$").into_boxed_str()))
                }
                Event::InlineMath(tex) => math_event(
                    context,
                    &mut settings,
                    &tex,
                    MathDisplay::Inline,
                    MathSyntax::Dollar,
                ),
                // Valid display math is extracted before Markdown parsing so
                // block markers inside it cannot become lists or headings.
                Event::DisplayMath(tex) => math_event(
                    context,
                    &mut settings,
                    &tex,
                    MathDisplay::Block,
                    MathSyntax::Dollar,
                ),
                event => event,
            }
        });
    html::write_html_io(out, parser)
}

fn math_context() -> &'static KatexContext {
    static CONTEXT: OnceLock<KatexContext> = OnceLock::new();
    CONTEXT.get_or_init(KatexContext::default)
}

struct PreparedMarkdown {
    source: String,
    math: Vec<ExtractedMath>,
}

struct ExtractedMath {
    placeholder_range: Range<usize>,
    tex: String,
    display: MathDisplay,
    syntax: MathSyntax,
}

// Check the sink once per buffer of input, not per character.
const SCAN_INTERVAL: usize = 8 * 1024;

fn prepare_math(
    text: &str,
    mut checkpoint: impl FnMut() -> std::io::Result<()>,
) -> std::io::Result<PreparedMarkdown> {
    checkpoint()?;
    let protected = protected_markdown_ranges(text);
    checkpoint()?;
    // An unsuccessful search rules out the same closer up to the next
    // protected range. Don't rescan that suffix for every unmatched opener.
    let mut absent_until = [0; 3];
    let mut protected_index = 0;
    let mut source = String::with_capacity(text.len());
    let mut math = Vec::new();
    let mut index = 0;

    let mut next_check = SCAN_INTERVAL;
    while index < text.len() {
        if index >= next_check {
            checkpoint()?;
            next_check = index + SCAN_INTERVAL;
        }
        while protected
            .get(protected_index)
            .is_some_and(|range| range.end <= index)
        {
            protected_index += 1;
        }
        if let Some(range) = protected
            .get(protected_index)
            .filter(|range| range.start == index)
        {
            source.push_str(&text[range.clone()]);
            index = range.end;
            protected_index += 1;
            continue;
        }

        if let Some(delimiter) =
            MathDelimiter::opening_at(text, index).filter(|d| index >= absent_until[*d as usize])
        {
            let content_start = index + delimiter.open().len();
            let end = protected
                .get(protected_index)
                .map_or(text.len(), |range| range.start);
            if let Some(close_start) = find_closing_delimiter(
                text,
                content_start,
                delimiter.close(),
                end,
                &mut checkpoint,
            )? {
                let placeholder = format!("<rho-math-{} />", math.len());
                let placeholder_start = source.len();
                source.push_str(&placeholder);
                math.push(ExtractedMath {
                    placeholder_range: placeholder_start..source.len(),
                    tex: text[content_start..close_start].to_owned(),
                    display: delimiter.display(),
                    syntax: delimiter.syntax(),
                });
                index = close_start + delimiter.close().len();
                continue;
            }
            absent_until[delimiter as usize] = end;
        }

        let ch = text[index..]
            .chars()
            .next()
            .expect("index remains on a character boundary");
        source.push(ch);
        index += ch.len_utf8();
    }

    Ok(PreparedMarkdown { source, math })
}

fn find_closing_delimiter(
    text: &str,
    mut index: usize,
    delimiter: &str,
    end: usize,
    checkpoint: &mut impl FnMut() -> std::io::Result<()>,
) -> std::io::Result<Option<usize>> {
    let mut next_check = index + SCAN_INTERVAL;
    while index < end {
        if index >= next_check {
            checkpoint()?;
            next_check = index + SCAN_INTERVAL;
        }
        if starts_with_unescaped(text, index, delimiter) {
            return Ok(Some(index));
        }
        let ch = text[index..]
            .chars()
            .next()
            .expect("index remains on a character boundary");
        index += ch.len_utf8();
    }
    Ok(None)
}

fn protected_markdown_ranges(text: &str) -> Vec<Range<usize>> {
    Parser::new_ext(text, DIALECT)
        .into_offset_iter()
        .filter_map(|(event, range)| match event {
            Event::Code(_)
            | Event::Html(_)
            | Event::InlineHtml(_)
            | Event::Start(Tag::CodeBlock(_)) => Some(range),
            _ => None,
        })
        .collect()
}

fn starts_with_unescaped(text: &str, index: usize, delimiter: &str) -> bool {
    text[index..].starts_with(delimiter)
        && text[..index]
            .chars()
            .rev()
            .take_while(|ch| *ch == '\\')
            .count()
            .is_multiple_of(2)
}

#[derive(Clone, Copy)]
enum MathDelimiter {
    TexInline,
    TexBlock,
    DollarBlock,
}

impl MathDelimiter {
    fn opening_at(text: &str, index: usize) -> Option<Self> {
        [Self::TexBlock, Self::TexInline, Self::DollarBlock]
            .into_iter()
            .find(|delimiter| starts_with_unescaped(text, index, delimiter.open()))
    }

    fn open(self) -> &'static str {
        match self {
            Self::TexInline => r"\(",
            Self::TexBlock => r"\[",
            Self::DollarBlock => "$$",
        }
    }

    fn close(self) -> &'static str {
        match self {
            Self::TexInline => r"\)",
            Self::TexBlock => r"\]",
            Self::DollarBlock => "$$",
        }
    }

    fn display(self) -> MathDisplay {
        match self {
            Self::TexInline => MathDisplay::Inline,
            Self::TexBlock | Self::DollarBlock => MathDisplay::Block,
        }
    }

    fn syntax(self) -> MathSyntax {
        match self {
            Self::TexInline | Self::TexBlock => MathSyntax::Tex,
            Self::DollarBlock => MathSyntax::Dollar,
        }
    }
}

fn is_ambiguous_inline_math(text: &str, range_end: usize) -> bool {
    text[range_end..]
        .chars()
        .next()
        .is_some_and(char::is_alphanumeric)
}

#[derive(Clone, Copy)]
enum MathSyntax {
    Dollar,
    Tex,
}

#[derive(Clone, Copy)]
enum MathDisplay {
    Inline,
    Block,
}

fn math_event<'a>(
    context: &KatexContext,
    settings: &mut Settings,
    tex: &str,
    display: MathDisplay,
    syntax: MathSyntax,
) -> Event<'a> {
    settings.display_mode = matches!(display, MathDisplay::Block);
    let markup = katex::render_to_string(context, tex, settings)
        .unwrap_or_else(|_| fallback_markup(tex, display, syntax));
    Event::InlineHtml(CowStr::Boxed(markup.into_boxed_str()))
}

fn fallback_markup(tex: &str, display: MathDisplay, syntax: MathSyntax) -> String {
    let (open, close) = match (display, syntax) {
        (MathDisplay::Inline, MathSyntax::Dollar) => ("$", "$"),
        (MathDisplay::Block, MathSyntax::Dollar) => ("$$", "$$"),
        (MathDisplay::Inline, MathSyntax::Tex) => (r"\(", r"\)"),
        (MathDisplay::Block, MathSyntax::Tex) => (r"\[", r"\]"),
    };
    format!(
        "<code class=\"math-fallback\">{open}{}{close}</code>",
        super::escape_html(tex)
    )
}

#[cfg(test)]
#[path = "markdown_tests.rs"]
mod tests;
