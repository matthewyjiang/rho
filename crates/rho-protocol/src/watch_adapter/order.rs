//! The order of a flow's nodes, which their `after` gives.

use std::collections::HashMap;

use super::Node;

/// What is wrong with the `after` of a flow's nodes.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Disorder<'a> {
    /// The entry `entry` of the node `node` names no node and no group.
    Nowhere { node: usize, entry: usize },
    /// The nodes of a loop, each after the one that follows it, and the
    /// first again at the end.
    Loop { node: usize, ids: Vec<&'a str> },
}

/// A node, or a group, which is after each node in it: that keeps the edges
/// as few as the entries of `after`.
struct Point {
    node: Option<usize>,
    before: Vec<usize>,
}

pub(super) fn check(nodes: &[Node]) -> Result<(), Disorder<'_>> {
    let mut points: Vec<Point> = (0..nodes.len())
        .map(|index| Point {
            node: Some(index),
            before: Vec::new(),
        })
        .collect();
    let mut named: HashMap<&str, usize> = HashMap::new();
    for (index, node) in nodes.iter().enumerate() {
        let Some(group) = &node.group else { continue };
        let point = *named.entry(group.as_str()).or_insert_with(|| {
            points.push(Point {
                node: None,
                before: Vec::new(),
            });
            points.len() - 1
        });
        points[point].before.push(index);
    }
    // After the groups: a name that is both is the node's.
    named.extend(
        nodes
            .iter()
            .enumerate()
            .map(|(index, node)| (node.id.as_str(), index)),
    );
    for (index, node) in nodes.iter().enumerate() {
        for (entry, name) in node.after.iter().enumerate() {
            let Some(&point) = named.get(name.as_str()) else {
                return Err(Disorder::Nowhere { node: index, entry });
            };
            points[index].before.push(point);
        }
    }
    let Some(ring) = find_loop(&points) else {
        return Ok(());
    };
    // Two groups never follow one another, so a loop has a node.
    let in_ring: Vec<usize> = ring
        .iter()
        .filter_map(|&point| points[point].node)
        .collect();
    let ids = in_ring.iter().chain(in_ring.first());
    Err(Disorder::Loop {
        node: in_ring[0],
        ids: ids.map(|&node| nodes[node].id.as_str()).collect(),
    })
}

/// The points of a loop, in order, if there is one.
fn find_loop(points: &[Point]) -> Option<Vec<usize>> {
    #[derive(Clone, Copy, PartialEq)]
    enum Seen {
        No,
        OnPath,
        Done,
    }
    let mut seen = vec![Seen::No; points.len()];
    for start in 0..points.len() {
        if seen[start] != Seen::No {
            continue;
        }
        // The path so far, each point with how many of its `before` are done.
        let mut path = vec![(start, 0)];
        seen[start] = Seen::OnPath;
        while let Some((point, done)) = path.last_mut() {
            let Some(&before) = points[*point].before.get(*done) else {
                seen[*point] = Seen::Done;
                path.pop();
                continue;
            };
            *done += 1;
            match seen[before] {
                Seen::No => {
                    seen[before] = Seen::OnPath;
                    path.push((before, 0));
                }
                Seen::OnPath => {
                    let ring = path.iter().map(|&(point, _)| point);
                    return Some(ring.skip_while(|&point| point != before).collect());
                }
                Seen::Done => {}
            }
        }
    }
    None
}

#[cfg(test)]
#[path = "order_tests.rs"]
mod tests;
