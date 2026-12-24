//! The rules between the fields of one answer, which serde can't check.

use std::collections::HashSet;

use super::{
    order::{self, Disorder},
    Description, Flow, Listing, FLOWS_MAX, NODES_MAX, VERSIONS_MAX,
};
use crate::forge_adapter::AnswerError;

pub(super) fn description(description: &Description) -> Result<(), AnswerError> {
    let config = description.config.iter().map(|field| field.name.as_str());
    unique(config, |index| format!("config[{index}].name"))?;
    let fields = description.fields.iter().map(|field| field.name.as_str());
    unique(fields, |index| format!("fields[{index}].name"))
}

pub(super) fn listing(listing: &Listing) -> Result<(), AnswerError> {
    let items = listing.items.as_deref();
    let flows = listing.flows.as_deref().unwrap_or_default();
    if listing.unchanged {
        if !items.unwrap_or_default().is_empty() || !flows.is_empty() || listing.more {
            return Err(wrong(
                "unchanged",
                "it is true, so there are no items or flows and no `more`",
            ));
        }
        return Ok(());
    }
    let Some(items) = items else {
        return Err(wrong(
            "items",
            "it is missing; print [] when there are none",
        ));
    };
    if listing.more && listing.cursor.is_none() {
        return Err(wrong("cursor", "it is missing, and `more` is true"));
    }
    unique(items.iter().map(|item| item.id.as_str()), |index| {
        format!("items[{index}].id")
    })?;
    at_most(FLOWS_MAX, flows, || "flows".to_owned())?;
    unique(flows.iter().map(|flow| flow.id.as_str()), |index| {
        format!("flows[{index}].id")
    })?;
    flows
        .iter()
        .enumerate()
        .try_for_each(|(index, flow)| check_flow(flow, &format!("flows[{index}]")))
}

fn check_flow(flow: &Flow, at: &str) -> Result<(), AnswerError> {
    at_most(VERSIONS_MAX, &flow.versions, || format!("{at}.versions"))?;
    let versions = flow.versions.iter().map(|version| version.id.as_str());
    unique(versions, |index| format!("{at}.versions[{index}].id"))?;
    at_most(NODES_MAX, &flow.nodes, || format!("{at}.nodes"))?;
    let nodes = flow.nodes.iter().map(|node| node.id.as_str());
    unique(nodes, |index| format!("{at}.nodes[{index}].id"))?;
    if let Some(index) = flow.nodes.iter().position(|node| node.attempt == Some(0)) {
        return Err(wrong(
            format!("{at}.nodes[{index}].attempt"),
            "the first try is 1",
        ));
    }
    order::check(&flow.nodes).map_err(|disorder| match disorder {
        Disorder::Nowhere { node, entry } => {
            let name = flow.nodes[node].after[entry].as_str();
            wrong(
                format!("{at}.nodes[{node}].after[{entry}]"),
                format!("{name:?} is no node and no group of this flow"),
            )
        }
        Disorder::Loop { node, ids } => wrong(
            format!("{at}.nodes[{node}].after"),
            format!("it makes a loop: {}", ids.join(" after ")),
        ),
    })
}

fn unique<'a>(
    ids: impl Iterator<Item = &'a str>,
    field: impl Fn(usize) -> String,
) -> Result<(), AnswerError> {
    let mut seen = HashSet::new();
    for (index, id) in ids.enumerate() {
        if !seen.insert(id) {
            return Err(wrong(field(index), format!("{id:?} is there twice")));
        }
    }
    Ok(())
}

fn at_most<T>(max: usize, list: &[T], field: impl FnOnce() -> String) -> Result<(), AnswerError> {
    if list.len() <= max {
        return Ok(());
    }
    let message = format!("it has {}, and may have {max}", list.len());
    Err(wrong(field(), message))
}

fn wrong(field: impl Into<String>, message: impl Into<String>) -> AnswerError {
    AnswerError {
        field: Some(field.into()),
        message: message.into(),
    }
}
