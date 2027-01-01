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

// Covers: only a person's frontend may inspect or commit inference setup, vouch for a device,
// read a pull request, its changes or artifacts with the person's sign-in, manage guest links or change
// extensions, plugins, triggers or the bot, while an agent may still read those.
// Runtime account labels and sign-out require an answering frontend.
// A linked machine cannot check, store or delete MCP secrets.
// Owner: daemon protocol admission, before params are decoded.
#[test]
fn only_a_persons_frontend_may_do_what_acts_for_the_person() {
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
            PROVIDER_SETUP,
            DEVICE_VOUCH,
            FORGE_ARTIFACTS,
            FORGE_DIFF,
            FORGE_SHOW,
            GUEST_CREATE,
            GUEST_INSTALL,
            GUEST_STATUS,
            GUEST_REVOKE,
            EXTENSIONS_APPLY,
            EXTENSIONS_PREPARE,
            EXTENSIONS_SET_ENABLED,
            EXTENSIONS_SET_SETTING,
            PLUGINS_INSTALL,
            PLUGINS_REMOVE,
            PLUGINS_SET_ENABLED,
            PLUGINS_UPDATE,
            RUNTIME_SIGN_IN_STATUS,
            RUNTIME_LOGOUT,
            TRIGGERS_PAUSE,
            TRIGGERS_REMOVE,
            TRIGGERS_RUN,
            TRIGGERS_SAVE,
            BOT_ADD,
            BOT_CHANNEL_ADD,
            BOT_CHANNEL_CAN_READ,
            BOT_CHANNEL_DEFAULT_MODE,
            BOT_CHANNEL_LEAD,
            BOT_CHANNEL_LEVEL,
            BOT_CHANNEL_OPEN,
            BOT_CHANNEL_POST_APPROVAL,
            BOT_CHANNEL_REMOVE,
            BOT_CHANNEL_SHELL_ACCESS,
            BOT_CHANNEL_WEB_ACCESS,
            BOT_CHANNEL_WORK_APPROVAL,
            BOT_CHANNEL_WRITERS,
            BOT_CHANNELS,
            BOT_DISCORD_ADD,
            BOT_DISCORD_REMOVE,
            BOT_OPEN,
            BOT_REMOVAL,
            BOT_REMOVE,
            BOT_SET,
        ] {
            assert_eq!(
                client
                    .permit(method)
                    .map_err(|error| error.error_code().unwrap()),
                expected,
                "{method} for {client:?}"
            );
        }
        let list = match opener {
            Opener::LinkedMachine => Err(ErrorCode::NotForLinkedMachines),
            Opener::Device | Opener::Client => Ok(()),
        };
        for method in [
            EXTENSIONS_LIST,
            PLUGINS_LIST,
            TRIGGERS_LIST,
            BOT_GET,
            MCP_SECRET_STATUS,
            MCP_SECRET_SET,
            MCP_SECRET_DELETE,
        ] {
            assert_eq!(
                client
                    .permit(method)
                    .map_err(|error| error.error_code().unwrap()),
                list,
                "{method} for {client:?}"
            );
        }
    }
}
