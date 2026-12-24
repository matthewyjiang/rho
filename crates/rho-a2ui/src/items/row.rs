//! One item of a list, with everything the list needs of it read once.

use std::cmp::Ordering;

use chrono::{DateTime, Utc};
use serde_json::Value;

use super::spec::{Choice, ItemsSpec};
use crate::said::{age, said, text, ItemPath};
use crate::standing::{Agent, AgentState, Level, Standing, State};

/// An item, as its row says it.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// Its id. An item without one of its own gets `#` and its place.
    pub id: String,
    /// Its title.
    pub title: String,
    /// How it is, when the layout says where to read that.
    pub state: Option<State>,
    /// Which group it is in, when its state is known.
    pub standing: Option<Standing>,
    /// How bad it is.
    pub level: Option<Level>,
    /// The agent on it.
    pub agent: Option<Agent>,
    /// The question it asks the person, while it needs them.
    pub ask: Option<Ask>,
    age: Option<String>,
    /// What its second line may say, for each part of the layout's `line`.
    pub(super) line: Vec<Option<String>>,
    pub(super) group: Vec<Cell>,
    pub(super) filter: Vec<Cell>,
    pub(super) sort: Vec<Cell>,
    haystack: String,
}

/// A question an item asks the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    /// The question.
    pub text: String,
    /// The answers to choose from.
    pub options: Vec<String>,
}

/// A value to group, filter or order by. A list has one text for each entry.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Cell {
    texts: Vec<String>,
    number: Option<f64>,
}

impl Row {
    pub(super) fn read(spec: &ItemsSpec, item: &Value, id: String) -> Self {
        let text_of = |path: &Option<ItemPath>| path.as_ref().and_then(|path| path.text(item));
        let agent = spec
            .agent
            .as_ref()
            .and_then(|path| read_agent(path.find(item)?));
        let ask = spec
            .ask
            .as_ref()
            .and_then(|path| Ask::read(path.find(item)?));
        let word = text_of(&spec.state);
        let (state, standing) = if spec.state.is_none() && ask.is_none() {
            (None, None)
        } else {
            let state = match word.as_deref().map_or(State::Unknown, State::read) {
                State::Unknown if ask.is_some() => State::NeedsYou,
                state => state,
            };
            let agent = agent.as_ref().map(|agent| agent.state);
            (Some(state), Some(Standing::of(state, agent)))
        };
        let cells = |choices: &[Choice]| -> Vec<Cell> {
            let find = |choice: &Choice| choice.path.find(item).map(Cell::read);
            let cell = choices.iter().map(find);
            cell.map(Option::unwrap_or_default).collect()
        };
        let found = spec.search.iter().filter_map(|path| path.text(item));
        Self {
            id,
            title: spec.title.text(item).unwrap_or_default(),
            state,
            standing,
            level: text_of(&spec.level).and_then(|word| Level::read(&word)),
            agent,
            ask: ask.filter(|_| standing == Some(Standing::NeedsYou)),
            age: text_of(&spec.age),
            line: spec.line.iter().map(|part| part.words(item)).collect(),
            group: cells(&spec.group),
            filter: cells(&spec.filter),
            sort: cells(&spec.sort),
            haystack: found.collect::<Vec<_>>().join("\n").to_lowercase(),
        }
    }

    /// How old it is. Data that holds a time says it as an age before `now`.
    #[must_use]
    pub fn age(&self, now: DateTime<Utc>) -> Option<String> {
        let said = self.age.as_ref()?;
        Some(age(said, now).unwrap_or_else(|| said.clone()))
    }

    pub(super) fn has(&self, words: &[String]) -> bool {
        words.iter().all(|word| self.haystack.contains(word))
    }

    /// What comes first when nobody chose an order: the group, then the
    /// state, then how bad it is, then whether an agent waits for an answer.
    pub(super) fn urgency(&self) -> impl Ord {
        let asks = |agent: &Agent| agent.state == AgentState::NeedsYou;
        (
            self.standing.unwrap_or(Standing::Done),
            self.state.unwrap_or(State::Passed),
            self.level.unwrap_or(Level::Low),
            !self.agent.as_ref().is_some_and(asks),
        )
    }
}

impl Ask {
    fn read(ask: &Value) -> Option<Self> {
        if let Value::String(_) = ask {
            return Some(Self {
                text: said(ask),
                options: Vec::new(),
            });
        }
        let options = ask.get("options").and_then(Value::as_array);
        Some(Self {
            text: text(ask, "text")?,
            options: options.into_iter().flatten().map(said).collect(),
        })
    }
}

fn read_agent(agent: &Value) -> Option<Agent> {
    match agent {
        Value::String(id) => Some(Agent {
            id: id.clone(),
            state: AgentState::Working,
        }),
        agent => Some(Agent {
            id: text(agent, "id")?,
            state: AgentState::read(&text(agent, "state").unwrap_or_default()),
        }),
    }
}

impl Cell {
    fn read(value: &Value) -> Self {
        Self {
            texts: match value {
                Value::Array(items) => items.iter().map(said).collect(),
                value => vec![said(value)],
            },
            number: value.as_f64(),
        }
    }

    /// The one value to group by.
    pub(super) fn one(&self) -> Option<String> {
        (!self.texts.is_empty()).then(|| self.texts.join(", "))
    }

    /// Every value to filter by. Without one, that it has none.
    pub(super) fn each(&self) -> impl Iterator<Item = Option<&str>> {
        let none = self.texts.is_empty().then_some(None);
        self.texts
            .iter()
            .map(|text| Some(text.as_str()))
            .chain(none)
    }

    /// Numbers before words, words by their own order if they have one, and
    /// what has no value last either way.
    pub(super) fn compare(&self, other: &Self, by: &Choice) -> Ordering {
        let (Some(a), Some(b)) = (self.texts.first(), other.texts.first()) else {
            return self.texts.is_empty().cmp(&other.texts.is_empty());
        };
        let order = match (self.number, other.number) {
            (Some(a), Some(b)) => a.total_cmp(&b),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => by
                .rank(a)
                .cmp(&by.rank(b))
                .then_with(|| a.to_lowercase().cmp(&b.to_lowercase())),
        };
        if by.descending {
            order.reverse()
        } else {
            order
        }
    }
}

impl Choice {
    /// Where `value` comes in the values' own order: the layout's, that of
    /// levels, or that of states. Values without one share the last place.
    pub(super) fn rank(&self, value: &str) -> usize {
        if let Some(at) = self.order.iter().position(|word| word == value) {
            return at;
        }
        let level = Level::read(value).map(|level| level as usize);
        level
            .or_else(|| State::known(value).map(|state| state as usize))
            .unwrap_or(usize::MAX)
    }

    /// What the items with `value` are called together. A value that says
    /// nothing alone, such as `3` or `Yes`, gets its label.
    pub(super) fn heading(&self, value: Option<&str>) -> String {
        let Some(value) = value else {
            return self.none();
        };
        let bare = matches!(value, "Yes" | "No") || value.parse::<f64>().is_ok();
        if bare {
            format!("{}: {value}", self.label)
        } else {
            Self::name(value)
        }
    }

    pub(super) fn none(&self) -> String {
        let none = || format!("No {}", self.label.to_lowercase());
        self.empty.clone().unwrap_or_else(none)
    }

    pub(super) fn name(value: &str) -> String {
        Level::read(value).map_or_else(|| value.to_owned(), |level| level.label().to_owned())
    }
}
