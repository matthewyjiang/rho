//! Single-line controls. The host supplies display text, owns the editors and
//! interprets the typed hits. A layout can only reserve space for a secret.
use crate::Hits;
use ratatui::{
    layout::Rect,
    text::{Line, Span},
};

/// A public, styled editor projection and its input target.
pub struct TextField<T> {
    pub target: T,
    pub label: Line<'static>,
    pub value: Span<'static>,
}

/// The selected label, not the list or the logic for changing it.
pub struct Choice<T> {
    pub target: T,
    pub label: Line<'static>,
    pub selection: Span<'static>,
}

/// An opaque host editor slot. There is deliberately no text, cursor or callback.
pub struct SecretField<T> {
    pub target: T,
    pub area: Rect,
}

/// A row a view places in the terminal's composer. A secret's label is public;
/// its value is painted separately by the host in the returned slot.
pub enum Field<T> {
    Text(TextField<T>),
    Choice(Choice<T>),
    Secret { target: T, label: Line<'static> },
}

impl<T: Clone> Field<T> {
    /// Append the row, registering its actual position and any opaque slot.
    pub fn place(
        self,
        width: u16,
        lines: &mut Vec<Line<'static>>,
        hits: &mut Hits<T>,
    ) -> Option<SecretField<T>> {
        let row = lines.len() as u16;
        let (target, mut label, value) = match self {
            Self::Text(field) => (field.target, field.label, Some(field.value)),
            Self::Choice(field) => (field.target, field.label, Some(field.selection)),
            Self::Secret { target, label } => (target, label, None),
        };
        hits.push(Rect::new(0, row, width, 1), target.clone());
        let slot = if let Some(value) = value {
            label.push_span(value);
            None
        } else {
            let start = label.width().min(usize::from(width)) as u16;
            Some(SecretField {
                target,
                area: Rect::new(start, row, width - start, 1),
            })
        };
        lines.push(label);
        slot
    }
}

impl crate::List {
    /// A form follows the focused control, with its title and footer outside the list.
    pub fn field_viewport(
        &self,
        width: u16,
        height: u16,
        selected: Option<usize>,
    ) -> crate::Viewport {
        self.viewport(
            Rect::new(0, 0, width, height),
            &mut crate::Scroll::default(),
            selected,
            /*extra*/ 0,
        )
    }
}
