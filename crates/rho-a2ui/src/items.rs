//! `Items`: a long list a person searches, filters, groups and orders. It
//! says which rows show, in which order and under which heading, and keeps
//! what the person chose through every change of the data. A client draws
//! the lines and tells it where the person is.
//!
//! What it needs of an item is read once, when that item changes. Items are
//! kept by id, so a row stays the same row when others come and go.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use serde_json::Value;

use crate::data_model::DataModel;
use crate::pointer::Pointer;
use crate::resolve::Scope;
use crate::said::text;
use crate::standing::Standing;

mod row;
mod spec;

pub use row::{Ask, Row};
pub use spec::{with_context, Fact, ItemsError, ItemsSpec};

/// How many questions show before the rest fold away. One more than fits
/// shows too, since "1 more" would take its room.
const ASKS: usize = 3;

/// An `Items` component on a person's screen: its items, and what the
/// person chose.
#[derive(Debug, Clone)]
pub struct Items {
    spec: ItemsSpec,
    /// The items at their places in the data's list. An entry of the list
    /// that is null is no item.
    rows: Vec<Option<Arc<Row>>>,
    places: HashMap<String, usize>,
    query: Vec<String>,
    only: Option<Standing>,
    picked: BTreeMap<usize, BTreeSet<Option<String>>>,
    grouping: Grouping,
    /// The layout's order chosen, else what presses most first.
    order: Option<usize>,
    open: HashSet<String>,
    folded: HashSet<(Grouping, Group)>,
    all_asks: bool,
    held: bool,
    focus: Option<String>,
    /// The focused item after the data dropped it.
    gone: Option<Arc<Row>>,
    /// The rows in the order they show, as last arranged.
    arranged: Vec<(Group, String)>,
}

/// What the rows are grouped by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Grouping {
    /// How they stand.
    Standing,
    /// The layout's `group` at this place.
    By(usize),
    /// Nothing. What needs the person still comes first.
    Nothing,
}

/// The group a row is in.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Group {
    /// Those that stand so. What needs the person is a group of its own
    /// whatever the rest are grouped by.
    Standing(Standing),
    /// Those with this value of what they are grouped by, or without one.
    Value(Option<String>),
    /// All that don't need the person, without a heading.
    Rest,
}

/// A line of the list.
#[derive(Debug, Clone, PartialEq)]
pub enum Line {
    /// The heading of the lines below.
    Heading {
        /// The group.
        group: Group,
        /// Its name.
        name: String,
        /// How many rows are in it.
        count: usize,
        /// How many of them stand how, the most pressing first.
        standings: Vec<(Standing, usize)>,
        /// Whether its rows are folded away.
        folded: bool,
    },
    /// An item.
    Item {
        /// The item.
        row: Arc<Row>,
        /// Its place in the data's list, for [`Items::scope`]. `None` once
        /// the data dropped it: it shows until the person leaves it.
        at: Option<usize>,
        /// Whether its details show.
        open: bool,
    },
    /// How many more questions there are than show, or than fold away.
    Asks {
        /// How many are folded away now. None when all show.
        folded: usize,
    },
}

/// A value a filter offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    /// The value, or `None` for the items without one.
    pub value: Option<String>,
    /// Its name.
    pub name: String,
    /// How many items have it among those the rest of what is chosen leaves.
    pub count: usize,
    /// Whether it is picked.
    pub picked: bool,
}

/// What changed in the data and doesn't show yet, so that nothing moves
/// under the person. [`Items::arrange`] shows it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Unseen {
    /// How many items are new to the list.
    pub new: usize,
    /// How many are now in another group than where they show.
    pub moved: usize,
}

impl Items {
    /// The list a layout describes, without items yet.
    #[must_use]
    pub fn new(spec: ItemsSpec) -> Self {
        let mut items = Self {
            rows: Vec::new(),
            places: HashMap::new(),
            query: Vec::new(),
            only: None,
            picked: BTreeMap::new(),
            grouping: Grouping::Nothing,
            order: None,
            open: HashSet::new(),
            folded: HashSet::new(),
            all_asks: false,
            held: false,
            focus: None,
            gone: None,
            arranged: Vec::new(),
            spec,
        };
        items.grouping = items.groupings()[0].0;
        items
    }

    /// What the layout says.
    #[must_use]
    pub fn spec(&self) -> &ItemsSpec {
        &self.spec
    }

    // The data.

    /// Takes the whole list, and reads every item.
    pub fn replace(&mut self, items: &[Value]) {
        let old = std::mem::take(&mut self.rows);
        self.places.clear();
        self.rows.reserve(items.len());
        for (at, item) in items.iter().enumerate() {
            let row = self.read(item, at);
            self.rows.push(row);
        }
        for row in old.into_iter().flatten() {
            self.dropped(row);
        }
        self.changed();
    }

    /// Takes one item that is new or changed, and reads only that. Returns
    /// its place in the list: a new one goes last.
    ///
    /// An item needs an `id` for this. Without one it is taken as new.
    pub fn change(&mut self, item: &Value) -> usize {
        let known = text(item, "id").and_then(|id| self.places.get(&id).copied());
        let at = known.unwrap_or(self.rows.len());
        self.set(at, item);
        self.changed();
        at
    }

    /// Drops the item `id`. Returns the place in the list it had; those after
    /// it move up by one.
    pub fn remove(&mut self, id: &str) -> Option<usize> {
        let at = self.places.remove(id)?;
        let row = self.rows.remove(at);
        for place in self.places.values_mut() {
            *place -= usize::from(*place > at);
        }
        if let Some(row) = row {
            self.dropped(row);
        }
        self.changed();
        Some(at)
    }

    /// Takes over a write to `path` of the data model `data`, and reads only
    /// the items it touched. Says whether it touched the list.
    pub fn written(&mut self, data: &DataModel, path: &Pointer) -> bool {
        let list = &self.spec.list;
        let within = list.is_prefix_of(path);
        if !within && !path.is_prefix_of(list) {
            return false;
        }
        let items = data.get(list).and_then(Value::as_array);
        let items = items.map_or(&[][..], Vec::as_slice);
        let place = path.segments().get(list.segments().len());
        let place = place.filter(|_| within).and_then(|at| at.parse().ok());
        match place.and_then(|at: usize| Some((at, items.get(at)?))) {
            // A write past the end pads the list, so it may add more than one.
            Some((at, item)) if at <= self.rows.len() => {
                self.set(at, item);
                self.changed();
            }
            _ => self.replace(items),
        }
        true
    }

    /// Puts what `item` says at place `at`, at most one past the last.
    fn set(&mut self, at: usize, item: &Value) {
        let old = self.rows.get_mut(at).and_then(Option::take);
        if let Some(old) = &old {
            self.places.remove(&old.id);
        }
        let row = self.read(item, at);
        match self.rows.get_mut(at) {
            Some(slot) => *slot = row,
            None => self.rows.push(row),
        }
        if let Some(old) = old {
            self.dropped(old);
        }
    }

    fn read(&mut self, item: &Value, at: usize) -> Option<Arc<Row>> {
        if item.is_null() {
            return None;
        }
        let free = |id: &String| !self.places.contains_key(id);
        let own = text(item, "id").filter(free);
        let id = own.unwrap_or_else(|| {
            let mut names = (at..).map(|at| format!("#{at}"));
            names.find(free).unwrap_or_default()
        });
        self.places.insert(id.clone(), at);
        Some(Arc::new(Row::read(&self.spec, item, id)))
    }

    /// Keeps `row`, which the data no longer has at its place, while the
    /// person is on it.
    fn dropped(&mut self, row: Arc<Row>) {
        if !self.places.contains_key(&row.id) && self.focus.as_ref() == Some(&row.id) {
            self.gone = Some(row);
        }
    }

    /// Settles the list after the data changed.
    fn changed(&mut self) {
        let back = |row: &Arc<Row>| self.places.contains_key(&row.id);
        if self.gone.as_ref().is_some_and(back) {
            self.gone = None;
        }
        if !self.held {
            self.arrange();
        }
    }

    /// How many items the data has.
    #[must_use]
    pub fn total(&self) -> usize {
        self.rows.iter().flatten().count()
    }

    /// How many items the search and what is picked leave.
    #[must_use]
    pub fn shown(&self) -> usize {
        self.rows
            .iter()
            .flatten()
            .filter(|row| self.matches(row))
            .count()
    }

    /// The item `id`, while the data has it.
    #[must_use]
    pub fn row(&self, id: &str) -> Option<&Arc<Row>> {
        self.rows[*self.places.get(id)?].as_ref()
    }

    /// The item at place `at` of the data's list.
    #[must_use]
    pub fn at(&self, at: usize) -> Option<&Arc<Row>> {
        self.rows.get(at)?.as_ref()
    }

    /// The place of item `id` in the data's list, while the data has it.
    #[must_use]
    pub fn place(&self, id: &str) -> Option<usize> {
        self.places.get(id).copied()
    }

    /// Where item `at` of the list is in the data model, for its
    /// `details` to resolve in.
    #[must_use]
    pub fn scope(&self, at: usize) -> Scope {
        let list = self.spec.list.to_string();
        Scope::item(format!("{}/{at}", list.trim_end_matches('/')), at)
    }

    // What the person chooses. Each choice arranges the list again.

    /// Shows only the items that have every word of `query` in the paths the
    /// layout searches.
    pub fn search(&mut self, query: &str) {
        self.query = query.split_whitespace().map(str::to_lowercase).collect();
        self.arrange();
    }

    /// Whether the layout has anything to search in.
    #[must_use]
    pub fn searches(&self) -> bool {
        !self.spec.search.is_empty()
    }

    /// Shows only the items that stand so, or all with `None`.
    pub fn show_only(&mut self, standing: Option<Standing>) {
        self.only = standing;
        self.arrange();
    }

    /// The one group that shows, if the person picked one.
    #[must_use]
    pub fn only(&self) -> Option<Standing> {
        self.only
    }

    /// How many items stand how, first to last, of those the search and the
    /// filters leave. Groups without an item are left out.
    #[must_use]
    pub fn counts(&self) -> Vec<(Standing, usize)> {
        let rows = self.rows.iter().flatten();
        count(rows.filter(|row| self.passes(row, None)))
    }

    /// The labels of the layout's filters.
    pub fn filters(&self) -> impl Iterator<Item = &str> {
        self.spec.filter.iter().map(|filter| filter.label.as_str())
    }

    /// The values filter `filter` offers, with their counts: in their own
    /// order if they have one, else the most common first.
    #[must_use]
    pub fn offers(&self, filter: usize) -> Vec<Offer> {
        let Some(by) = self.spec.filter.get(filter) else {
            return Vec::new();
        };
        let picked = self.picked.get(&filter);
        let mut counts: HashMap<Option<&str>, (usize, usize)> = HashMap::new();
        for row in self.rows.iter().flatten() {
            let shows = self.shows(row) && self.passes(row, Some(filter));
            for value in row.filter[filter].each() {
                let (all, some) = counts.entry(value).or_default();
                *all += 1;
                *some += usize::from(shows);
            }
        }
        // One picked stays on offer, or it couldn't be put back.
        for value in picked.into_iter().flatten() {
            counts.entry(value.as_deref()).or_default();
        }
        let mut offers: Vec<_> = counts.into_iter().collect();
        offers.sort_by(|(a, (all_a, _)), (b, (all_b, _))| {
            let rank = |value: &Option<&str>| value.map(|value| by.rank(value));
            (a.is_none().cmp(&b.is_none()))
                .then_with(|| rank(a).cmp(&rank(b)))
                .then_with(|| all_b.cmp(all_a))
                .then_with(|| a.cmp(b))
        });
        offers
            .into_iter()
            .map(|(value, (_, count))| Offer {
                name: value.map_or_else(|| by.none(), spec::Choice::name),
                picked: picked.is_some_and(|picked| picked.contains(&value.map(str::to_owned))),
                value: value.map(str::to_owned),
                count,
            })
            .collect()
    }

    /// Picks `value` of filter `filter`, or puts it back. Items with any of
    /// a filter's picked values show.
    pub fn pick(&mut self, filter: usize, value: Option<&str>) {
        if filter >= self.spec.filter.len() {
            return;
        }
        let values = self.picked.entry(filter).or_default();
        let value = value.map(str::to_owned);
        if !values.remove(&value) {
            values.insert(value);
        }
        if values.is_empty() {
            self.picked.remove(&filter);
        }
        self.arrange();
    }

    /// Whether the search, a filter or a picked group leaves items out.
    #[must_use]
    pub fn is_narrowed(&self) -> bool {
        !self.query.is_empty() || !self.picked.is_empty() || self.only.is_some()
    }

    /// Shows every item again.
    pub fn clear(&mut self) {
        self.query.clear();
        self.picked.clear();
        self.only = None;
        self.arrange();
    }

    /// What the rows can be grouped by, with the label of each. The first is
    /// chosen until the person picks another.
    #[must_use]
    pub fn groupings(&self) -> Vec<(Grouping, &str)> {
        let by = |(at, choice): (usize, &'_ spec::Choice)| {
            // How items stand comes from their state, and says more.
            (Some(&choice.path) != self.spec.state.as_ref()).then_some(Grouping::By(at))
        };
        let own = self.spec.group.iter().enumerate();
        let mut all: Vec<_> = own
            .filter_map(|(at, choice)| Some((by((at, choice))?, choice.label.as_str())))
            .collect();
        if self.spec.state.is_some() {
            all.push((Grouping::Standing, "State"));
        }
        all.push((Grouping::Nothing, "Nothing"));
        all
    }

    /// What the rows are grouped by.
    #[must_use]
    pub fn grouping(&self) -> Grouping {
        self.grouping
    }

    /// Groups the rows by `grouping`, one of [`Items::groupings`].
    pub fn group_by(&mut self, grouping: Grouping) {
        if self.groupings().iter().any(|(other, _)| *other == grouping) {
            self.grouping = grouping;
            self.arrange();
        }
    }

    /// The labels of the layout's orders.
    pub fn orders(&self) -> impl Iterator<Item = &str> {
        self.spec.sort.iter().map(|sort| sort.label.as_str())
    }

    /// The layout's order chosen. `None` is what presses most first, which
    /// is chosen until the person picks another.
    #[must_use]
    pub fn order(&self) -> Option<usize> {
        self.order
    }

    /// Orders the rows of each group by the layout's order `order`, or by
    /// what presses most.
    pub fn order_by(&mut self, order: Option<usize>) {
        self.order = order.filter(|&order| order < self.spec.sort.len());
        self.arrange();
    }

    // What the person opens. Nothing is arranged again.

    /// Opens the details of item `id`, or closes them.
    pub fn set_open(&mut self, id: &str, open: bool) {
        if open {
            self.open.insert(id.to_owned());
        } else {
            self.open.remove(id);
        }
    }

    /// Folds the rows of `group` away, or shows them.
    pub fn set_folded(&mut self, group: &Group, folded: bool) {
        let key = (self.grouping, group.clone());
        if folded {
            self.folded.insert(key);
        } else {
            self.folded.remove(&key);
        }
    }

    /// Shows every question, or only the first few.
    pub fn show_all_asks(&mut self, all: bool) {
        self.all_asks = all;
    }

    // Where the person is.

    /// Says that the person is in the list, on item `id` or on none. From
    /// here on new data moves no row: it changes what rows say, and
    /// [`Items::unseen`] counts the rest. A row the person is on stays, though
    /// a filter or the data drops it, until they leave it.
    pub fn enter(&mut self, id: Option<&str>) {
        self.held = true;
        if self.focus.as_deref() != id {
            self.focus = id.map(str::to_owned);
            self.gone = None;
        }
    }

    /// Says that the person left the list. New data arranges it again.
    pub fn leave(&mut self) {
        self.held = false;
        self.focus = None;
        self.gone = None;
        self.arrange();
    }

    /// The item the person is on.
    #[must_use]
    pub fn focus(&self) -> Option<&str> {
        self.focus.as_deref()
    }

    /// What changed in the data and doesn't show yet.
    #[must_use]
    pub fn unseen(&self) -> Unseen {
        let shown: HashMap<&str, &Group> = self
            .arranged
            .iter()
            .map(|(group, id)| (id.as_str(), group))
            .collect();
        let mut unseen = Unseen::default();
        for row in self.rows.iter().flatten().filter(|row| self.matches(row)) {
            match shown.get(row.id.as_str()) {
                None => unseen.new += 1,
                Some(group) => unseen.moved += usize::from(**group != self.group_of(row)),
            }
        }
        unseen
    }

    /// Puts every row where it belongs now, new ones too.
    pub fn arrange(&mut self) {
        let mut rows: Vec<&Arc<Row>> = self
            .rows
            .iter()
            .flatten()
            .filter(|row| self.matches(row))
            .collect();
        match self
            .order
            .and_then(|order| Some((order, self.spec.sort.get(order)?)))
        {
            Some((order, by)) => {
                rows.sort_by(|a, b| a.sort[order].compare(&b.sort[order], by));
            }
            None => rows.sort_by_key(|row| row.urgency()),
        }
        let mut found: HashMap<Group, usize> = HashMap::new();
        let mut groups: Vec<(Group, Vec<&Arc<Row>>)> = Vec::new();
        for row in rows {
            let group = self.group_of(row);
            let at = *found.entry(group.clone()).or_insert_with(|| {
                groups.push((group, Vec::new()));
                groups.len() - 1
            });
            groups[at].1.push(row);
        }
        groups.sort_by_cached_key(|(group, rows)| self.rank(group, rows));
        self.arranged = groups
            .into_iter()
            .flat_map(|(group, rows)| rows.into_iter().map(move |row| (group.clone(), row)))
            .map(|(group, row)| (group, row.id.clone()))
            .collect();
    }

    // What shows.

    /// The lines of the list, from the first to the last.
    #[must_use]
    pub fn lines(&self) -> Vec<Line> {
        let mut lines = Vec::with_capacity(self.arranged.len());
        let shown: Vec<(&Group, &Arc<Row>, Option<usize>)> = self
            .arranged
            .iter()
            .filter_map(|(group, id)| {
                let (row, at) = match self.places.get(id) {
                    Some(&at) => (self.rows[at].as_ref()?, Some(at)),
                    None => (self.gone.as_ref().filter(|row| row.id == *id)?, None),
                };
                (at.is_none() || self.stays(row) || self.matches(row)).then_some((group, row, at))
            })
            .collect();
        for rows in shown.chunk_by(|(a, ..), (b, ..)| a == b) {
            let group = rows[0].0;
            let folded = self.folded.contains(&(self.grouping, group.clone()));
            if *group != Group::Rest {
                lines.push(Line::Heading {
                    group: group.clone(),
                    name: self.name(group),
                    count: rows.len(),
                    standings: count(rows.iter().map(|(_, row, _)| *row)),
                    folded,
                });
                if folded {
                    continue;
                }
            }
            let asks = *group == Group::Standing(Standing::NeedsYou)
                && self.spec.ask.is_some()
                && rows.len() > ASKS + 1
                && self.only.is_none();
            let mut hidden = 0;
            for (place, (_, row, at)) in rows.iter().enumerate() {
                if asks && !self.all_asks && place >= ASKS && !self.stays(row) {
                    hidden += 1;
                    continue;
                }
                lines.push(Line::Item {
                    open: at.is_some() && self.open.contains(&row.id),
                    row: Arc::clone(row),
                    at: *at,
                });
            }
            if asks && (self.all_asks || hidden > 0) {
                lines.push(Line::Asks { folded: hidden });
            }
        }
        lines
    }

    /// What the second line of `row` says under the heading of `group`,
    /// without what that heading says already.
    #[must_use]
    pub fn second_line<'r>(&self, row: &'r Row, group: &Group) -> Vec<&'r str> {
        let heading = match (group, self.grouping) {
            (Group::Value(_), Grouping::By(by)) => self.spec.group.get(by).map(|by| &by.path),
            _ => None,
        };
        let parts = self.spec.line.iter().zip(&row.line);
        parts
            .filter(|(part, _)| Some(&part.path) != heading)
            .filter_map(|(_, words)| words.as_deref())
            .collect()
    }

    /// Whether a person is on it or has it open, so that it doesn't leave
    /// under their eyes.
    fn stays(&self, row: &Row) -> bool {
        self.held && (self.focus.as_ref() == Some(&row.id) || self.open.contains(&row.id))
    }

    fn matches(&self, row: &Row) -> bool {
        self.shows(row) && self.passes(row, None)
    }

    fn shows(&self, row: &Row) -> bool {
        self.only.is_none_or(|only| row.standing == Some(only))
    }

    /// Whether the search and every filter but `except` let `row` through.
    fn passes(&self, row: &Row, except: Option<usize>) -> bool {
        row.has(&self.query)
            && self.picked.iter().all(|(&filter, values)| {
                Some(filter) == except
                    || row.filter[filter]
                        .each()
                        .any(|value| values.contains(&value.map(str::to_owned)))
            })
    }

    fn group_of(&self, row: &Row) -> Group {
        match (self.grouping, row.standing) {
            (_, Some(Standing::NeedsYou)) => Group::Standing(Standing::NeedsYou),
            (Grouping::Standing, standing) => Group::Standing(standing.unwrap_or(Standing::Done)),
            (Grouping::By(by), _) => Group::Value(row.group[by].one()),
            (Grouping::Nothing, _) => Group::Rest,
        }
    }

    /// Where a group comes: what needs the person, then by its values' own
    /// order, then what presses most, then the largest.
    fn rank(&self, group: &Group, rows: &[&Arc<Row>]) -> impl Ord {
        let (own, none, name) = match (group, self.grouping) {
            (Group::Standing(standing), _) => (*standing as usize, false, None),
            (Group::Value(value), Grouping::By(by)) => {
                let by = &self.spec.group[by];
                let own = value.as_deref().map_or(usize::MAX, |value| by.rank(value));
                (own, value.is_none(), value.clone())
            }
            (Group::Value(_), Grouping::Standing | Grouping::Nothing) | (Group::Rest, _) => {
                (0, false, None)
            }
        };
        let rest = *group != Group::Standing(Standing::NeedsYou);
        let worst = rows.iter().filter_map(|row| row.standing).min();
        (rest, own, worst, none, std::cmp::Reverse(rows.len()), name)
    }

    fn name(&self, group: &Group) -> String {
        match (group, self.grouping) {
            (Group::Standing(standing), _) => standing.label().to_owned(),
            (Group::Value(value), Grouping::By(by)) => {
                self.spec.group[by].heading(value.as_deref())
            }
            (Group::Value(_), Grouping::Standing | Grouping::Nothing) | (Group::Rest, _) => {
                String::new()
            }
        }
    }
}

/// How many of `rows` stand how, first to last.
fn count<'r>(rows: impl Iterator<Item = &'r Arc<Row>>) -> Vec<(Standing, usize)> {
    let mut counts: BTreeMap<Standing, usize> = BTreeMap::new();
    for standing in rows.filter_map(|row| row.standing) {
        *counts.entry(standing).or_default() += 1;
    }
    counts.into_iter().collect()
}

#[cfg(test)]
#[path = "items_tests.rs"]
mod tests;
