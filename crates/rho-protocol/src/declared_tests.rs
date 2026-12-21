use super::*;

// Covers: the gated and the linked machines' methods stay in name order,
// so two changes that each add one merge cleanly. Owner: protocol
// capability gate.
#[test]
fn the_methods_that_need_answer_are_in_name_order() {
    for (list, methods) in [
        ("NEEDS_ANSWER", NEEDS_ANSWER),
        ("FOR_LINKED_MACHINES", FOR_LINKED_MACHINES),
    ] {
        assert!(
            methods.windows(2).all(|pair| pair[0] < pair[1]),
            "add a method at its name in {list}"
        );
    }
}

// Covers: only a person's frontend may inspect or commit inference setup or manage guest links.
// Owner: daemon protocol admission, before decoding a proposed destination.
#[test]
fn inference_setup_and_guest_management_require_a_frontend_on_the_selected_machine() {
    for (opener, role, capabilities, expected) in [
        (
            Opener::Device,
            ClientRole::Frontend,
            BTreeSet::from([ClientCapability::Answer]),
            Ok(()),
        ),
        (
            Opener::Device,
            ClientRole::Frontend,
            BTreeSet::new(),
            Err(ErrorCode::CapabilityRequired),
        ),
        (
            Opener::Client,
            ClientRole::Agent,
            BTreeSet::new(),
            Err(ErrorCode::CapabilityRequired),
        ),
        (
            Opener::LinkedMachine,
            ClientRole::Agent,
            BTreeSet::new(),
            Err(ErrorCode::NotForLinkedMachines),
        ),
    ] {
        let client = Declared {
            role,
            capabilities,
            opener,
        };
        for method in [
            LIMITS_CLIPROXYAPI_GET,
            LIMITS_CLIPROXYAPI_VALIDATE,
            LIMITS_CLIPROXYAPI_ENABLE,
        ] {
            let monitor = match opener {
                Opener::Device => Err(ErrorCode::LocalOnly),
                Opener::LinkedMachine | Opener::Client => expected,
            };
            assert_eq!(
                client
                    .permit(method)
                    .map_err(|error| error.error_code().unwrap()),
                monitor,
                "{method} for {client:?}"
            );
        }
        for method in [
            AUTH_CLIPROXYAPI_GET,
            AUTH_CLIPROXYAPI_SET,
            GUEST_CREATE,
            GUEST_STATUS,
            GUEST_REVOKE,
        ] {
            assert_eq!(
                client
                    .permit(method)
                    .map_err(|error| error.error_code().unwrap()),
                expected,
                "{method} for {client:?}"
            );
        }
    }
}
