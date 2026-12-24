use super::*;
use crate::tools::ui::SurfaceHost;

fn client(components: &[&str]) -> Drawn {
    Drawn::by_client(components.iter().map(|name| (*name).to_owned()).collect())
}

// Covers: the notation must teach only what every client that follows the
// session draws, or, with none, what its opener draws; a component no client
// draws costs the agent a refused call, and one left out is never used.
// Owner: surface host
#[test]
fn the_notation_teaches_what_every_follower_draws() {
    let cases: [(&str, Drawn, &[Drawn], &[&str]); 5] = [
        ("opener", client(&["Items"]), &[], &["Collapsible", "Items"]),
        ("names nothing", client(&[]), &[], &["Collapsible"]),
        (
            "names a later one",
            client(&["Facts", "Gauge"]),
            &[],
            &["Collapsible", "Facts"],
        ),
        (
            "one follower",
            client(&[]),
            &[client(&["Facts"])],
            &["Collapsible", "Facts"],
        ),
        (
            "two followers",
            Drawn::every_component(),
            &[client(&["Items"]), client(&["Facts"])],
            &["Collapsible"],
        ),
    ];
    for (name, opener, followers, taught) in cases {
        let host = SurfaceHost::opened_by(opener);
        let _viewers: Vec<_> = followers
            .iter()
            .map(|draws| host.viewer(draws.clone()))
            .collect();
        let notation = host.drawn().notation();
        let found: Vec<&str> = Catalog::rho()
            .components()
            .keys()
            .map(String::as_str)
            .filter(|component| notation.contains(&format!("{component}(")))
            .collect();
        assert_eq!(found, taught, "{name}");
    }
}
