use super::*;
use pretty_assertions::assert_eq;
use AcpProtocol::{V1, V2};

/// What a run hears from an adapter.
enum Heard {
    /// It answered v1 to v2.
    SpokeV1,
    /// Its `initialize` answered on a protocol, at a version, taking
    /// images or not.
    Initialized(AcpProtocol, &'static str, bool),
}

// Covers: an adapter that answered v1 to v2 starts its next runs on v1
// until it reports another version, or answers v2; one a policy ran on v1
// is not v1-only; and what an adapter's last `initialize` said is known,
// nothing before one answered.
// Owner: ACP adapter cache (pure).
#[test]
fn the_cache_remembers_what_each_adapter_said() {
    use Heard::{Initialized, SpokeV1};
    let facts = |protocol, images| Some(AdapterFacts { protocol, images });
    // (case, what runs heard, then the protocol a v2 run starts on and
    // what is known)
    let cases = [
        ("an adapter never run", vec![], (V2, None)),
        (
            "one that answered v1, before its v1 answer",
            vec![SpokeV1],
            (V1, None),
        ),
        (
            "a v2 adapter",
            vec![Initialized(V2, "0.114.0", true)],
            (V2, facts(V2, true)),
        ),
        (
            "a v1-only adapter starts on v1",
            vec![SpokeV1, Initialized(V1, "0.9.0", true)],
            (V1, facts(V1, true)),
        ),
        (
            "and stays there at the same version",
            vec![
                SpokeV1,
                Initialized(V1, "0.9.0", true),
                Initialized(V1, "0.9.0", true),
            ],
            (V1, facts(V1, true)),
        ),
        (
            "an upgrade tries v2 again",
            vec![
                SpokeV1,
                Initialized(V1, "0.9.0", true),
                Initialized(V1, "1.0.0", true),
            ],
            (V2, facts(V1, true)),
        ),
        (
            "an adapter that answers v2 later is not v1-only",
            vec![
                SpokeV1,
                Initialized(V1, "0.9.0", true),
                Initialized(V2, "1.0.0", true),
            ],
            (V2, facts(V2, true)),
        ),
        (
            "an adapter its policy runs on v1 is not v1-only",
            vec![Initialized(V1, "1.5.23", true)],
            (V2, facts(V1, true)),
        ),
        (
            "one that takes no images says so",
            vec![Initialized(V2, "0.114.0", false)],
            (V2, facts(V2, false)),
        ),
    ];
    let path = Path::new("/bin/adapter");
    for (case, heard, expected) in cases {
        let adapters = Adapters::default();
        for heard in heard {
            match heard {
                SpokeV1 => adapters.spoke_v1(path),
                Initialized(protocol, version, images) => {
                    adapters.initialized(path, protocol, Some(version.to_owned()), images);
                }
            }
        }
        assert_eq!(
            (adapters.start_on(path, V2), adapters.known(path)),
            expected,
            "{case}"
        );
    }
}
