//! Terminal choices for commands: a settings page or rows inline with their output.

use std::io::{self, Write as _};

use crossterm::{
    cursor,
    event::{Event, KeyCode, KeyEventKind, KeyModifiers},
    execute, queue,
    style::Stylize,
    terminal::{self, ClearType},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub(super) use rho_tui::ConfigChoice;
use rho_tui::{pick_config, InlinePromptInput};

/// Open a config page and keep its selection when returning from a nested page.
pub(super) async fn pick<T>(
    title: &str,
    choices: Vec<(ConfigChoice, T)>,
    current: &mut usize,
) -> anyhow::Result<Option<T>> {
    let (rows, mut actions): (Vec<_>, Vec<_>) = choices.into_iter().unzip();
    let Some(index) = pick_config(title, rows, *current).await? else {
        return Ok(None);
    };
    *current = index;
    Ok(Some(actions.swap_remove(index)))
}

/// Which way a row is turned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Turn {
    Left,
    Right,
}

#[derive(Clone, Default)]
pub(super) struct Row {
    pub label: String,
    pub detail: String,
}

/// Shows `rows` under `header`, each as `line` words it, until Enter: the
/// index of the one it is on. Left and Right `turn` that one. The rows stay
/// on the screen.
///
/// # Errors
///
/// When there is no terminal, and on Esc.
pub(super) async fn choose<T>(
    header: &str,
    rows: &mut [T],
    line: impl Fn(&T) -> Row,
    turn: impl Fn(&mut T, Turn),
) -> anyhow::Result<usize> {
    let mut input = InlinePromptInput::acquire()?;
    let mut out = io::stdout();
    write!(out, "{header}\r\n")?;
    execute!(out, cursor::Hide)?;
    let _shown = ShownCursor;
    let mut on = 0_usize;
    let mut drawn = 0;
    loop {
        let (columns, lines) = terminal::size()?;
        // Those around the chosen one, when not all fit; one line is the
        // cursor's.
        let fit = usize::from(lines).saturating_sub(2).max(1);
        let first = (on + 1).saturating_sub(fit);
        if drawn > 0 {
            queue!(
                out,
                cursor::MoveUp(drawn),
                terminal::Clear(ClearType::FromCursorDown)
            )?;
        }
        drawn = 0;
        for (index, row) in rows.iter().enumerate().skip(first).take(fit) {
            let Row { label, detail } = line(row);
            let width = usize::from(columns).saturating_sub(3);
            let text = cut(&label, width);
            let detail = cut(&detail, width.saturating_sub(text.width()));
            match index == on {
                true => write!(out, "{}", format!("> {text}").cyan().bold())?,
                false => write!(out, "  {text}")?,
            }
            if !detail.is_empty() {
                write!(out, "{}", detail.dim())?;
            }
            write!(out, "\r\n")?;
            drawn += 1;
        }
        out.flush()?;
        let Event::Key(key) = input.next().await? else {
            continue;
        };
        if key.kind == KeyEventKind::Release {
            continue;
        }
        match key.code {
            KeyCode::Enter => return Ok(on),
            KeyCode::Up => on = on.saturating_sub(1),
            KeyCode::Down => on = (on + 1).min(rows.len().saturating_sub(1)),
            KeyCode::Left => rows
                .get_mut(on)
                .into_iter()
                .for_each(|row| turn(row, Turn::Left)),
            KeyCode::Right => rows
                .get_mut(on)
                .into_iter()
                .for_each(|row| turn(row, Turn::Right)),
            KeyCode::Esc => return Err(Back.into()),
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                anyhow::bail!("cancelled")
            }
            _ => {}
        }
    }
}

/// Esc goes back one page in settings and cancels a standalone prompt.
#[derive(Debug, thiserror::Error)]
#[error("cancelled")]
pub(super) struct Back;

/// As much of `text` as fits `width` columns, so that a row takes one line.
fn cut(text: &str, width: usize) -> String {
    let mut left = width;
    text.graphemes(true)
        .take_while(|grapheme| {
            let fits = grapheme.width() <= left;
            left = left.saturating_sub(grapheme.width());
            fits
        })
        .collect()
}

/// Shows the cursor again, however the choice ends.
struct ShownCursor;

impl Drop for ShownCursor {
    fn drop(&mut self) {
        let _ = execute!(io::stdout(), cursor::Show);
    }
}
