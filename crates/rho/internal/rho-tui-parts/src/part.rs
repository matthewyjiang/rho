//! What a view is made of. A view only names its parts and their order. This
//! gives each one its rows, and decides what gives way in a low window.
use ratatui::layout::Rect;

/// `S` names what the program draws itself, `L` its labels in a rule.
pub enum Part<S, L> {
    Column(Vec<Self>),
    Slot(S),
    /// A rule above `child` and one below. Around nothing, it is one rule.
    Box {
        child: Box<Self>,
        spots: Spots<L>,
    },
}

/// The labels in the upper rule of a box. Spots exist only for a line where
/// Rho itself puts several small texts. Anything else is replaced or wrapped
/// as a whole.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spots<L> {
    pub top_left: Vec<L>,
    pub top_right: Vec<L>,
}

/// How a slot takes fewer rows than it wants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    /// Keeps its rows as long as the slot that scrolls has one.
    Rigid,
    /// Gives way before anything else does.
    First,
    /// Scrolls, and keeps its last row to the end.
    Scrolls,
}

impl Fit {
    fn gives_way(self) -> bool {
        match self {
            Self::Rigid => false,
            Self::First | Self::Scrolls => true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Piece<S, L> {
    Slot(S),
    TopRule(Spots<L>),
    BottomRule,
}

/// The pieces of a part from the top down, each with the rows it wants.
pub struct Measured<S, L>(Vec<(Piece<S, L>, usize, Fit)>);

impl<S: Copy, L: Clone> Part<S, L> {
    /// `wants` says how many rows a slot wants.
    pub fn measure(&self, wants: &impl Fn(S) -> (usize, Fit)) -> Measured<S, L> {
        match self {
            Self::Column(parts) => Measured(
                parts
                    .iter()
                    .flat_map(|part| part.measure(wants).0)
                    .collect(),
            ),
            Self::Slot(slot) => {
                let (rows, fit) = wants(*slot);
                Measured(vec![(Piece::Slot(*slot), rows, fit)])
            }
            Self::Box { child, spots } => {
                let mut pieces = child.measure(wants).0;
                if pieces.iter().any(|(_, rows, _)| *rows > 0) {
                    pieces.insert(0, (Piece::TopRule(spots.clone()), 1, Fit::Rigid));
                }
                pieces.push((Piece::BottomRule, 1, Fit::Rigid));
                Measured(pieces)
            }
        }
    }
}

impl<S, L> Measured<S, L> {
    /// Rows that only go once the slot that scrolls is down to one.
    pub fn rigid(&self) -> usize {
        self.rows(|fit| !fit.gives_way())
    }

    /// Rows that give way to what is around the view.
    pub fn flexible(&self) -> usize {
        self.rows(Fit::gives_way)
    }

    fn rows(&self, counts: impl Fn(Fit) -> bool) -> usize {
        let counted = self.0.iter().filter(|(.., fit)| counts(*fit));
        counted.map(|(_, rows, _)| rows).sum()
    }

    /// Stacks the pieces in `area`. Where it is too low, rows go in this
    /// order: slots that give way first, the one that scrolls down to its last
    /// row, the rigid ones above it from the top, then those below it from the
    /// bottom.
    pub fn place(mut self, area: Rect) -> Vec<(Piece<S, L>, Rect)> {
        let pieces = &mut self.0;
        let wanted: usize = pieces.iter().map(|(_, rows, _)| rows).sum();
        let mut over = wanted.saturating_sub(usize::from(area.height));
        let mut give = |rows: &mut usize, keep: usize| {
            let given = over.min(rows.saturating_sub(keep));
            *rows -= given;
            over -= given;
        };
        for (_, rows, _) in pieces.iter_mut().filter(|(.., fit)| *fit == Fit::First) {
            give(rows, /*keep*/ 0);
        }
        for (_, rows, _) in pieces.iter_mut().filter(|(.., fit)| *fit == Fit::Scrolls) {
            give(rows, /*keep*/ 1);
        }
        let scrolls = pieces.iter().position(|(.., fit)| *fit == Fit::Scrolls);
        let (above, rest) = pieces.split_at_mut(scrolls.unwrap_or(0));
        for (_, rows, _) in above.iter_mut().chain(rest.iter_mut().rev()) {
            give(rows, /*keep*/ 0);
        }
        let mut y = area.y;
        self.0
            .into_iter()
            .map(|(piece, rows, _)| {
                let placed = Rect::new(area.x, y, area.width, rows as u16);
                y = placed.bottom();
                (piece, placed)
            })
            .collect()
    }
}

#[cfg(test)]
#[path = "part_tests.rs"]
mod tests;
