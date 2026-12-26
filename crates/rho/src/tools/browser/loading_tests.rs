use super::*;
use pretty_assertions::assert_eq;
use rho_browser::capture::OpenRequest;

// Covers: a page making the reply longer without bound, or putting words of
// its own into it, with the hosts and the number of what it waits for; and a
// data request, which may be the content itself, left out.
// Owner: browser tools
#[test]
fn what_a_page_waits_for_is_counted_and_its_hosts_are_bounded_and_plain() {
    let long = format!(
        "https://{}.evil.example/",
        "a.".repeat(100).trim_end_matches('.')
    );
    let cut = format!("…{}.evil.example", ".a".repeat(23));
    let cases = [
        (vec![], None),
        (
            vec![
                (Resource::Image, "https://cdn.example/a.png?ignore=this"),
                (Resource::Image, "https://cdn.example/b.png"),
                (Resource::Data, "https://api.example:8443/items"),
            ],
            Some("1 data request, 2 images (from api.example, cdn.example)".to_owned()),
        ),
        (
            vec![
                (Resource::Script, "https://a.example/"),
                (Resource::Script, "https://b.example/"),
                (Resource::Script, "https://c.example/"),
                (Resource::Script, "https://bücher.example/"),
            ],
            Some("4 scripts (from a.example, b.example and 2 more hosts)".to_owned()),
        ),
        (
            vec![
                (Resource::Image, long.as_str()),
                (Resource::Image, "https://now(run-this)!.example/"),
                (Resource::Other, "blob:nothing"),
            ],
            Some(format!("1 other request, 2 images (from {cut})")),
        ),
    ];
    for (requests, expected) in cases {
        let requests = requests
            .into_iter()
            .map(|(resource, url)| OpenRequest {
                resource,
                url: url.to_owned(),
            })
            .collect();
        assert_eq!(missing(&StillLoading { requests }), expected);
    }
}

// Covers: a reply that names an address the browser's check refuses as where a
// page went on to, or that lets one break the line.
// Owner: browser tools
#[tokio::test]
async fn where_a_page_went_on_to_is_named_only_if_it_may_load() {
    let cases = [
        (
            "http://127.0.0.1/next\nline",
            "http://127.0.0.1/nextline",
            true,
        ),
        ("http://169.254.169.254/latest/", "169.254.169.254", false),
    ];
    for (to, name, is_named) in cases {
        let went_on = Unfinished::WentOn { to: to.to_owned() };
        let said = left_open("The page", &went_on).await;
        assert_eq!(said.contains(name), is_named, "{said}");
    }
}
