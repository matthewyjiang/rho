# Changelog

## [6.17.1](https://github.com/matthewyjiang/rho/compare/rho-sdk-v6.17.0...rho-sdk-v6.17.1) (2027-01-02)


### Bug Fixes

* **sdk:** announce a reply the provider returns whole ([#3591](https://github.com/matthewyjiang/rho/issues/3591)) ([ebeee15](https://github.com/matthewyjiang/rho/commit/ebeee151ad97b1f25f61098922959920d1d7f02c))

## [6.17.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v6.16.0...rho-sdk-v6.17.0) (2027-01-02)


### Features

* **extensions:** ask or stop before a shell command runs ([#3520](https://github.com/matthewyjiang/rho/issues/3520)) ([1fc1d13](https://github.com/matthewyjiang/rho/commit/1fc1d13d6052841af2cc1c9f41dffcf2b211b6a5))
* **extensions:** let an extension ask or stop before a shell command runs ([1fc1d13](https://github.com/matthewyjiang/rho/commit/1fc1d13d6052841af2cc1c9f41dffcf2b211b6a5))

## [6.16.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v6.15.0...rho-sdk-v6.16.0) (2027-01-01)


### Features

* **sessions:** let agents mark inactive sessions they started as done ([#3472](https://github.com/matthewyjiang/rho/issues/3472)) ([5cfcd16](https://github.com/matthewyjiang/rho/commit/5cfcd16432c0f3b8a38594a93a079fb8d90babdc))


### Bug Fixes

* **sessions:** hold late results after a refusal or failed turn ([#3488](https://github.com/matthewyjiang/rho/issues/3488)) ([4e353a3](https://github.com/matthewyjiang/rho/commit/4e353a30a8b6bed6fbb32bf53eb257b10a78fdf2))


### Performance Improvements

* **sessions:** render older replay rows from indexed records ([#3508](https://github.com/matthewyjiang/rho/issues/3508)) ([a889852](https://github.com/matthewyjiang/rho/commit/a889852de362536dceb31ba28807960b83baf38a))

## [6.15.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v6.14.0...rho-sdk-v6.15.0) (2027-01-01)


### Features

* **extensions:** move RTK out of the built-in shell tools ([#3469](https://github.com/matthewyjiang/rho/issues/3469)) ([2b73d38](https://github.com/matthewyjiang/rho/commit/2b73d38dc6c841e6ce00a46d024559850b523594))

## [6.14.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v6.13.1...rho-sdk-v6.14.0) (2026-12-31)


### Features

* **compaction:** keep the agent working while the summary is written ([#3416](https://github.com/matthewyjiang/rho/issues/3416)) ([9f1a1f7](https://github.com/matthewyjiang/rho/commit/9f1a1f74b5a376a2778c8e595cf5be68152fb5b4))

## [6.13.1](https://github.com/matthewyjiang/rho/compare/rho-sdk-v6.13.0...rho-sdk-v6.13.1) (2026-12-28)


### Bug Fixes

* **bot:** remind again after a steer kept the reminder from the model ([#3221](https://github.com/matthewyjiang/rho/issues/3221)) ([11a7933](https://github.com/matthewyjiang/rho/commit/11a79338857b2964db047b05096ce72fed0f32cf))

## [6.13.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v6.12.0...rho-sdk-v6.13.0) (2026-12-27)


### Features

* **sdk:** add `HostInputRefusal::Unattended`, for a question nobody is there to answer ([8ed73ad](https://github.com/matthewyjiang/rho/commit/8ed73ad3d2cff66331b9f2352690fb8396b52039))


### Bug Fixes

* **bot:** finish channel work in Auto when nobody is there ([#3175](https://github.com/matthewyjiang/rho/issues/3175)) ([8ed73ad](https://github.com/matthewyjiang/rho/commit/8ed73ad3d2cff66331b9f2352690fb8396b52039))
* **sdk:** keep serving a run after `BoundaryInputRequest::respond` returns false, which can now mean the run left the checkpoint for a steer ([ce1d917](https://github.com/matthewyjiang/rho/commit/ce1d91749e527358ce444d8ed29020a280dc1cdf))
* **sdk:** let a steer end a turn's wait for background work ([#3152](https://github.com/matthewyjiang/rho/issues/3152)) ([ce1d917](https://github.com/matthewyjiang/rho/commit/ce1d91749e527358ce444d8ed29020a280dc1cdf))

## [6.12.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v6.11.0...rho-sdk-v6.12.0) (2026-12-26)


### Features

* **tools:** let a long command go on in the background instead of blocking the agent ([#3054](https://github.com/matthewyjiang/rho/issues/3054)) ([49f6c9a](https://github.com/matthewyjiang/rho/commit/49f6c9ab882755833a1b26df870a907a3f12bffb))
* **triggers:** choose an agent and permission mode for new sessions ([#3112](https://github.com/matthewyjiang/rho/issues/3112)) ([f052808](https://github.com/matthewyjiang/rho/commit/f0528084218287c92dd515a69d5880656c67935e))


### Bug Fixes

* **triggers:** identify session approvals without skipping existing hooks ([#3131](https://github.com/matthewyjiang/rho/issues/3131)) ([90e29a5](https://github.com/matthewyjiang/rho/commit/90e29a53e0f1b2ad311260280cf60a33e328207c))

## [6.11.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v6.10.1...rho-sdk-v6.11.0) (2026-12-25)


### Features

* **bot:** keep a bot to talk to in Rho and on Discord ([#3070](https://github.com/matthewyjiang/rho/issues/3070)) ([4a6d651](https://github.com/matthewyjiang/rho/commit/4a6d651b68ccbb5e97c3a0a2b13a151a7bb6e2a2))
* **providers:** add an opt-in AWS Bedrock provider for Claude models ([#2793](https://github.com/matthewyjiang/rho/issues/2793)) ([feeb242](https://github.com/matthewyjiang/rho/commit/feeb242aa5fd396217f7742de5aaba2d9dcddf5c))
* **triggers:** keep rho's words and the agent's apart in a trigger's approval ([#3042](https://github.com/matthewyjiang/rho/issues/3042)) ([5063d1f](https://github.com/matthewyjiang/rho/commit/5063d1ffc7bf2487b1c34439ed1b27e2d63fda20))
* **triggers:** say what a trigger does when it asks for approval ([#3009](https://github.com/matthewyjiang/rho/issues/3009)) ([9075152](https://github.com/matthewyjiang/rho/commit/9075152f89fbbda1818b551d2cf6d9999c56d7c0))


### Bug Fixes

* **tools:** refuse network paths outside the workspace in file tools ([#2986](https://github.com/matthewyjiang/rho/issues/2986)) ([5983d79](https://github.com/matthewyjiang/rho/commit/5983d7919accfceebab6684fc56ce061ec2b8184))

## [6.10.1](https://github.com/matthewyjiang/rho/compare/rho-sdk-v6.10.0...rho-sdk-v6.10.1) (2026-12-24)


### Bug Fixes

* **providers:** say when a content filter stopped the answer ([#2841](https://github.com/matthewyjiang/rho/issues/2841)) ([d5be836](https://github.com/matthewyjiang/rho/commit/d5be8367d246e6c7ccd56a5e31e8b98dfc21e1cc))
* **sdk:** keep a steer the model took when its response fails ([#2837](https://github.com/matthewyjiang/rho/issues/2837)) ([50da5c5](https://github.com/matthewyjiang/rho/commit/50da5c50d6a5d260d06daeec3eca399d4abcf53b))

## [6.10.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v6.9.1...rho-sdk-v6.10.0) (2026-12-24)


### Features

* **sdk:** report a compaction's whole context so the meter reads right ([#2737](https://github.com/matthewyjiang/rho/issues/2737)) ([2780cd5](https://github.com/matthewyjiang/rho/commit/2780cd542b3b930ee87679f0739998d9a1435041))


### Bug Fixes

* **codemode:** keep scripts running past a failed call and keep their images ([#2736](https://github.com/matthewyjiang/rho/issues/2736)) ([6d7a587](https://github.com/matthewyjiang/rho/commit/6d7a5874296176a89da74f612f70b802d3374fbd))

## [6.9.1](https://github.com/matthewyjiang/rho/compare/rho-sdk-v6.9.0...rho-sdk-v6.9.1) (2026-12-23)


### Bug Fixes

* **sdk:** retry a compaction the provider refuses ([#2697](https://github.com/matthewyjiang/rho/issues/2697)) ([75bb1fe](https://github.com/matthewyjiang/rho/commit/75bb1fe2e4ef9943625d02d76e67bb78a3bbeead))

## [6.9.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v6.8.0...rho-sdk-v6.9.0) (2026-12-23)


### Features

* **sessions:** let rho's agents on Claude Code report, ask and lead ([#2642](https://github.com/matthewyjiang/rho/issues/2642)) ([d3971b4](https://github.com/matthewyjiang/rho/commit/d3971b4b5e2bf5333df1f55d49e1342d168eb67e))

## [6.8.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v6.7.0...rho-sdk-v6.8.0) (2026-12-22)


### Features

* wait out provider outages with a configurable retry limit ([#2637](https://github.com/matthewyjiang/rho/issues/2637)) ([992a09f](https://github.com/matthewyjiang/rho/commit/992a09fe21ddf3a2102176a6c28c2557f9715f5e))

## [6.7.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v6.6.0...rho-sdk-v6.7.0) (2026-12-14)


### Features

* **lead:** hand back recoverable blockers without a public reply ([#2559](https://github.com/matthewyjiang/rho/issues/2559)) ([5b90fdb](https://github.com/matthewyjiang/rho/commit/5b90fdb43ff12289e22706b2cadffb6e8e6e2504))

## [6.6.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v6.5.0...rho-sdk-v6.6.0) (2026-12-12)


### Features

* **providers:** support persistent reasoning for up to 24 hours on GPT-6.3 Astra ([#2518](https://github.com/matthewyjiang/rho/issues/2518)) ([6096b5d](https://github.com/matthewyjiang/rho/commit/6096b5d1c9b6cf3d8ea755ce20832a3199185949))

## [6.5.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v6.4.0...rho-sdk-v6.5.0) (2026-12-09)


### Features

* **sessions:** route session control across linked machines ([#2398](https://github.com/matthewyjiang/rho/issues/2398)) ([7cb2fe2](https://github.com/matthewyjiang/rho/commit/7cb2fe233ae43ad5befdee307c9b6d42c9eb2e55))
* **tools:** request_secret gives commands a secret the agent never sees ([#2418](https://github.com/matthewyjiang/rho/issues/2418)) ([d47ad2d](https://github.com/matthewyjiang/rho/commit/d47ad2d8fbc40e46cb7bdfe4e9d139b0da84ef96))

## [6.4.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v6.3.0...rho-sdk-v6.4.0) (2026-12-03)


### Features

* **daemon:** make a started session's turn take a slot before each model request ([#2181](https://github.com/matthewyjiang/rho/issues/2181)) ([c588fc9](https://github.com/matthewyjiang/rho/commit/c588fc96a2efbbe0790461241c3fcf0a85cbafbc))
* **daemon:** serve rho's tools to Claude Code sessions as the session's own calls ([#2173](https://github.com/matthewyjiang/rho/issues/2173)) ([4889b2e](https://github.com/matthewyjiang/rho/commit/4889b2ebdf1c1cc418d6256aa39507955ae45cf8))
* **mcp:** let MCP clients answer a session's questions ([#2120](https://github.com/matthewyjiang/rho/issues/2120)) ([36c7736](https://github.com/matthewyjiang/rho/commit/36c7736993b05aa10ad99a5550059c9991459523))
* **tools:** add browser page actions ([#2152](https://github.com/matthewyjiang/rho/issues/2152)) ([f11ef0c](https://github.com/matthewyjiang/rho/commit/f11ef0c28f2e3c5e172c7a52de40a8371c693263))

## [6.3.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v6.2.0...rho-sdk-v6.3.0) (2026-11-29)


### Features

* **protocol:** say when a questionnaire timeout has no assumption ([#2094](https://github.com/matthewyjiang/rho/issues/2094)) ([b8aa8d3](https://github.com/matthewyjiang/rho/commit/b8aa8d321ea062f5ff80475e9a6b31a6da3dd6e8))
* **sdk:** add ToolResult::interrupted and ToolResult::is_interrupted ([13f94ea](https://github.com/matthewyjiang/rho/commit/13f94eafb427db32c8934bdf1ffb3900e8366c36))


### Bug Fixes

* **acp:** report ACP v2 tool calls, plans, diffs and elicitations in their Preview shapes ([#2080](https://github.com/matthewyjiang/rho/issues/2080)) ([8429455](https://github.com/matthewyjiang/rho/commit/8429455eeb246e0efbd6396449081bf643deca72))
* **sdk:** report a call whose approval a cancel withdrew as cancelled ([#2082](https://github.com/matthewyjiang/rho/issues/2082)) ([84055be](https://github.com/matthewyjiang/rho/commit/84055be967554c12cf71dbc6971d784eb1c3dd31))
* **sdk:** see a cancel on a parked wait after the scheduling budget runs out ([#2066](https://github.com/matthewyjiang/rho/issues/2066)) ([72999b8](https://github.com/matthewyjiang/rho/commit/72999b833a4955c6f6504dc1318618ecd456d8ba))
* **session:** replay a call a cancelled turn interrupted as cancelled ([13f94ea](https://github.com/matthewyjiang/rho/commit/13f94eafb427db32c8934bdf1ffb3900e8366c36))

## [6.2.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v6.1.0...rho-sdk-v6.2.0) (2026-11-27)


### Features

* **protocol:** carry a questionnaire's reason to whoever answers it ([#2056](https://github.com/matthewyjiang/rho/issues/2056)) ([048d5ea](https://github.com/matthewyjiang/rho/commit/048d5ea5afbf92e8f4120c06db698ab5c39077a9))


### Bug Fixes

* **sdk:** answer a steer while the run waits on its host ([#2044](https://github.com/matthewyjiang/rho/issues/2044)) ([deba19b](https://github.com/matthewyjiang/rho/commit/deba19b1dc59f78c0cc4ef3d5e6a21c939c09cc9))

## [6.1.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v6.0.1...rho-sdk-v6.1.0) (2026-11-25)


### Features

* **daemon:** let a session answer the questions of sessions it started ([#2023](https://github.com/matthewyjiang/rho/issues/2023)) ([e23a34a](https://github.com/matthewyjiang/rho/commit/e23a34ac172b761113ecb792a84fcadcacdd0150))

## [6.0.1](https://github.com/matthewyjiang/rho/compare/rho-sdk-v6.0.0...rho-sdk-v6.0.1) (2026-11-16)


### Bug Fixes

* **providers:** stop interrupted turns from getting later Claude requests refused ([#1981](https://github.com/matthewyjiang/rho/issues/1981)) ([5b1435d](https://github.com/matthewyjiang/rho/commit/5b1435def36f11cd8dcb057bd64e544068aed3b4))

## [6.0.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v5.15.2...rho-sdk-v6.0.0) (2026-11-13)


### ⚠ BREAKING CHANGES

* **sdk:** Message::User, Message::Assistant and Message::BoundaryInput hold Arc<[ContentBlock]> instead of Vec<ContentBlock>; Message::ToolResult holds Arc<ToolResult>; Message::EnrichedAssistant and Message::AbortedAssistant hold Arc instead of Box. Build them with `.into()` and change a shared payload with Arc::make_mut.
* **hooks:** HookCapability::ExecuteProcess gains a requested_command field and HOOK_SCHEMA_VERSION is now 3.
* **sdk:** Message gains CompactionSummary, ModelContext, BoundaryInput, and ReasoningShift variants rendered through Message::wire(); ToolCall.execution replaces async marker blocks; ModelEvent gains ToolCallAccepted, Stopped, and ProviderContext with a ReplayScope; ProviderContextBlock.replay replaces the hard-coded Codex replay exception; the session snapshot schema is now 3. Saved 5.x history loads as typed entries.
* **sdk:** ToolResult carries status: ToolResultStatus and images instead of ok: bool; the tool image supplement message API is removed; ToolCompletion::Completed replaces Success and CompletedFailure; RunEvent::ToolStarted carries execution and replaces ToolDetached; ToolProgress uses new/with_metadata with getters. Saved 2.x sessions still load.
* **sdk:** ModelProvider has one send_turn_stream(request, ProviderTurnContext) and native_compact takes ModelRequestOptions; provider_steering_channel returns ProviderSteeringSender; StepStarted carries context_estimate; SteeringRetraction gains Delivered; InvalidConfiguration, Persistence, and Interrupted errors are struct variants with an optional source; host input and tool host builders use with_* setters and unsuffixed getters; AfterToolUsePayload carries capability and process.
* **sdk:** QuestionKind, DefaultSelection, HostInputSource, CompactorCancellationMode, HookSessionFailureKind, and ScriptedToolOutcome are now #[non_exhaustive]; exhaustive matches outside rho-sdk need a wildcard arm. Decision adapters should reject unknown question kinds with InvalidRequest::UnsupportedQuestionKind.

### Features

* **context:** timestamp user messages and assistant text sent to the model ([#1903](https://github.com/matthewyjiang/rho/issues/1903)) ([39a30ad](https://github.com/matthewyjiang/rho/commit/39a30ad2719f4882988b353a6100bf0f04904a34))
* **daemon:** configure a session's model, reasoning, fast mode and permission mode ([#1740](https://github.com/matthewyjiang/rho/issues/1740)) ([a6c9e39](https://github.com/matthewyjiang/rho/commit/a6c9e39f05d7905014456b44cf2ed62941dfbd7a))
* **daemon:** run a session's commands with its client's environment ([#1733](https://github.com/matthewyjiang/rho/issues/1733)) ([0833ae2](https://github.com/matthewyjiang/rho/commit/0833ae2a9b11bf3979fb1cbbee47668c3090ed46))
* **hooks:** show hooks the command the model requested when rtk rewrites it ([#1892](https://github.com/matthewyjiang/rho/issues/1892)) ([e2e01bd](https://github.com/matthewyjiang/rho/commit/e2e01bd35afe50f558efc5affae8fa0d8fe20712))
* **hooks:** tell hooks when a turn waits for input ([#1721](https://github.com/matthewyjiang/rho/issues/1721)) ([2258360](https://github.com/matthewyjiang/rho/commit/225836085c0b0cb3640b25fbd9fb64b00a83f422))
* **sdk:** add a session-control capability for acting on other sessions ([91b250f](https://github.com/matthewyjiang/rho/commit/91b250f5cfdabbd2e478d4067a299acb861de566))


### Bug Fixes

* **context:** stamp user messages with only their own send time ([#1906](https://github.com/matthewyjiang/rho/issues/1906)) ([bf3af5b](https://github.com/matthewyjiang/rho/commit/bf3af5b787bcd5753479e655303eaeb4d9c55645)), closes [#1903](https://github.com/matthewyjiang/rho/issues/1903)


### Performance Improvements

* **sdk:** share message content between copies of a history ([#1934](https://github.com/matthewyjiang/rho/issues/1934)) ([b80ba7c](https://github.com/matthewyjiang/rho/commit/b80ba7c3d42494d385ee677cf56c5f4ad120f14e))


### Code Refactoring

* **sdk:** carry tool outcomes and images on tool results ([#1693](https://github.com/matthewyjiang/rho/issues/1693)) ([4d52a30](https://github.com/matthewyjiang/rho/commit/4d52a30c553665ebeeeff61a70906afd206fc413))
* **sdk:** collapse provider turn methods and finish builder renames ([#1691](https://github.com/matthewyjiang/rho/issues/1691)) ([233e1f9](https://github.com/matthewyjiang/rho/commit/233e1f92be1f556c3469b9f8ead1447ee9e10579))
* **sdk:** mark host-facing sdk enums non-exhaustive ([#1687](https://github.com/matthewyjiang/rho/issues/1687)) ([3bac6f5](https://github.com/matthewyjiang/rho/commit/3bac6f582ffbce71703e66b176163d5017ff92ab))
* **sdk:** type compaction summaries, model context, and stop reasons in history ([#1695](https://github.com/matthewyjiang/rho/issues/1695)) ([4f44921](https://github.com/matthewyjiang/rho/commit/4f4492157a2835077b131a1ec719faae79f51bc8))

## [5.15.2](https://github.com/matthewyjiang/rho/compare/rho-sdk-v5.15.1...rho-sdk-v5.15.2) (2026-10-31)


### Bug Fixes

* **sdk:** harden runtime edge cases and document public contracts ([#1628](https://github.com/matthewyjiang/rho/issues/1628)) ([bbcceb4](https://github.com/matthewyjiang/rho/commit/bbcceb4cbe835d8d9cdcc79ee5e0ba5d30b3a98b))

## [5.15.1](https://github.com/matthewyjiang/rho/compare/rho-sdk-v5.15.0...rho-sdk-v5.15.1) (2026-10-30)


### Bug Fixes

* **sdk:** stop reporting recorded reasoning effort as dropped context on model switches ([#1622](https://github.com/matthewyjiang/rho/issues/1622)) ([1190306](https://github.com/matthewyjiang/rho/commit/119030640c78c5d9be490dbccff9cc724745133f))

## [5.15.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v5.14.0...rho-sdk-v5.15.0) (2026-10-25)


### Features

* **acp:** speak ACP v2 with hosts that ask for it, such as T3 Code ([#1608](https://github.com/matthewyjiang/rho/issues/1608)) ([762fe4c](https://github.com/matthewyjiang/rho/commit/762fe4cb666a8bacb84f919ddd498e8c1c3da8a3))

## [5.14.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v5.13.0...rho-sdk-v5.14.0) (2026-10-22)


### Features

* **acp:** report max_tokens and refusal stop reasons from provider finishes ([#1599](https://github.com/matthewyjiang/rho/issues/1599)) ([20c3f91](https://github.com/matthewyjiang/rho/commit/20c3f913f7a739855a3ea344b54c1c2023883c11))
* **acp:** run shell commands in client terminals ([#1602](https://github.com/matthewyjiang/rho/issues/1602)) ([12f1f2c](https://github.com/matthewyjiang/rho/commit/12f1f2c99dfd01f5863efa8c51c5b4d7f41671fc))

## [5.13.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v5.12.2...rho-sdk-v5.13.0) (2026-10-21)


### Features

* **acp:** show grep and glob as searches, not file reads ([#1583](https://github.com/matthewyjiang/rho/issues/1583)) ([20b23ed](https://github.com/matthewyjiang/rho/commit/20b23ede2c94e11c45344611aa4a795c09fbba66))
* **tui:** add "Send for this session" so unchanged native-context warnings stop repeating ([#1586](https://github.com/matthewyjiang/rho/issues/1586)) ([eb083c1](https://github.com/matthewyjiang/rho/commit/eb083c191d1cc3680a0f3c565b25d0108f396aaa))

## [5.12.2](https://github.com/matthewyjiang/rho/compare/rho-sdk-v5.12.1...rho-sdk-v5.12.2) (2026-10-20)


### Bug Fixes

* **acp:** show the running shell command in Zed tool cards ([#1577](https://github.com/matthewyjiang/rho/issues/1577)) ([bf62172](https://github.com/matthewyjiang/rho/commit/bf621725bb3aaff02127dc41d044505b7bbf90d4))

## [5.12.1](https://github.com/matthewyjiang/rho/compare/rho-sdk-v5.12.0...rho-sdk-v5.12.1) (2026-10-19)


### Performance Improvements

* **sdk:** hash history incrementally and share runtime snapshots ([#1560](https://github.com/matthewyjiang/rho/issues/1560)) ([de40554](https://github.com/matthewyjiang/rho/commit/de40554a8b6db3545103d3a64e1782f3277f0eac))

## [5.12.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v5.11.1...rho-sdk-v5.12.0) (2026-10-18)


### Features

* **acp:** let editors answer rho's questions and approve plans to leave plan mode ([#1546](https://github.com/matthewyjiang/rho/issues/1546)) ([7183e5f](https://github.com/matthewyjiang/rho/commit/7183e5f0229a7f5021c8c785eb04114df205a5d7))


### Performance Improvements

* **sdk:** halve step checkpoint cost on long sessions ([#1534](https://github.com/matthewyjiang/rho/issues/1534)) ([f882dce](https://github.com/matthewyjiang/rho/commit/f882dce1a0c1c8f8c4e8d5bc99789dfc1b09347c))

## [5.11.1](https://github.com/matthewyjiang/rho/compare/rho-sdk-v5.11.0...rho-sdk-v5.11.1) (2026-10-17)


### Bug Fixes

* **acp:** show file diffs for edit and write calls ([e528ee3](https://github.com/matthewyjiang/rho/commit/e528ee3e297581341b387c4e01c55ddbd04d523b))

## [5.11.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v5.10.0...rho-sdk-v5.11.0) (2026-10-16)


### Features

* **acp:** load every mentioned skill in one host batch ([#1496](https://github.com/matthewyjiang/rho/issues/1496)) ([2cd6c5f](https://github.com/matthewyjiang/rho/commit/2cd6c5f107c4e607bc4fa547ce805ea6966475e3))
* **sdk:** batch host-requested tool calls ([#1494](https://github.com/matthewyjiang/rho/issues/1494)) ([7281464](https://github.com/matthewyjiang/rho/commit/7281464edc20b610c0fb049ea5f437a29b404140))

## [5.10.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v5.9.0...rho-sdk-v5.10.0) (2026-10-15)


### Features

* **tui:** let the model keep the prompt cache warm during long processes ([#1474](https://github.com/matthewyjiang/rho/issues/1474)) ([e45b48b](https://github.com/matthewyjiang/rho/commit/e45b48b8271d2c92a7514ea9078408a81524dfc4))

## [5.9.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v5.8.0...rho-sdk-v5.9.0) (2026-10-10)


### Features

* **todo:** keep task progress accessible across compaction ([#1441](https://github.com/matthewyjiang/rho/issues/1441)) ([77b31cc](https://github.com/matthewyjiang/rho/commit/77b31cc86882ecee3823661e31ed8197d6517302))
* **tui:** show what fills the context window with /context ([#1455](https://github.com/matthewyjiang/rho/issues/1455)) ([b61af1b](https://github.com/matthewyjiang/rho/commit/b61af1b76e33a1bb4fbe6453c62e4bc7d3ff019d))
* **tui:** tell /compact what to keep with optional instructions ([#1458](https://github.com/matthewyjiang/rho/issues/1458)) ([a2b9dbf](https://github.com/matthewyjiang/rho/commit/a2b9dbf4ea8acafe516f0693b2c5f710182f52a7))

## [5.8.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v5.7.0...rho-sdk-v5.8.0) (2026-10-07)


### Features

* **hooks:** give after_tool_use hooks the real exit code and output of shell calls ([#1395](https://github.com/matthewyjiang/rho/issues/1395)) ([fad8ab5](https://github.com/matthewyjiang/rho/commit/fad8ab5aeb99891ff09bb294fb3d2f808c4c6866))
* **providers:** add OpenAI's Decisions API as a decision-model host for the permission screen ([#1433](https://github.com/matthewyjiang/rho/issues/1433)) ([14688fe](https://github.com/matthewyjiang/rho/commit/14688fe1cb20a93c4869a4053500549e51b622b5))

## [5.7.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v5.6.0...rho-sdk-v5.7.0) (2026-10-04)


### Features

* **sdk:** add a public decision protocol with noul, choice, and score questions ([#1387](https://github.com/matthewyjiang/rho/issues/1387)) ([7199e39](https://github.com/matthewyjiang/rho/commit/7199e3937b62407c2b128da737e65c302b7100ae))
* **tools:** Starlark code_mode scaffold (ToolHost + MCP path) ([#1365](https://github.com/matthewyjiang/rho/issues/1365)) ([c2d6771](https://github.com/matthewyjiang/rho/commit/c2d6771920172b03f957de762d316927b1282f8c))
* **workflow:** continue crashed agent nodes from step checkpoints ([#1376](https://github.com/matthewyjiang/rho/issues/1376)) ([c38f12b](https://github.com/matthewyjiang/rho/commit/c38f12b8d320306be3eeac53453d41aa98ab04d5))


### Performance Improvements

* **codemode:** await every call_tools approval at once ([#1393](https://github.com/matthewyjiang/rho/issues/1393)) ([856713e](https://github.com/matthewyjiang/rho/commit/856713e31ef6d781e2a5cd78f6488e5f7c6a150a))
* **permissions:** stop auto-mode approvals from queueing behind each other ([#1391](https://github.com/matthewyjiang/rho/issues/1391)) ([6afc173](https://github.com/matthewyjiang/rho/commit/6afc173cf09a3ec535c8076b275c5fc88df98576))

## [5.6.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v5.5.0...rho-sdk-v5.6.0) (2026-09-29)


### Features

* **compaction:** cut summary cost by reusing the session prompt cache, and allow a cheaper summarizer ([#1313](https://github.com/matthewyjiang/rho/issues/1313)) ([07a5780](https://github.com/matthewyjiang/rho/commit/07a5780c6f1f2fc491284a766ce383c14078690b))
* **compaction:** keep compacting while async tool jobs run ([#1317](https://github.com/matthewyjiang/rho/issues/1317)) ([2803104](https://github.com/matthewyjiang/rho/commit/28031042329bf6fa135959de4632469c09cc7121))
* **compaction:** keep summaries from degrading across repeated compactions ([#1303](https://github.com/matthewyjiang/rho/issues/1303)) ([e56768a](https://github.com/matthewyjiang/rho/commit/e56768ae6fb62a40a76dc5c1e09b95e8f42fe5ff))
* **compaction:** recover from context-window overflows instead of failing the run ([#1282](https://github.com/matthewyjiang/rho/issues/1282)) ([7e614a7](https://github.com/matthewyjiang/rho/commit/7e614a7c04b29acafb057d273d14955fe8e6357d))

## [5.5.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v5.4.1...rho-sdk-v5.5.0) (2026-09-21)


### Features

* **xai:** add grok-4.7 and toggle fast serving with /fast ([#1237](https://github.com/matthewyjiang/rho/issues/1237)) ([b45f01c](https://github.com/matthewyjiang/rho/commit/b45f01c86b6bbdcdfd5e29b2acadcfaf3467d50a))

## [5.4.1](https://github.com/matthewyjiang/rho/compare/rho-sdk-v5.4.0...rho-sdk-v5.4.1) (2026-09-21)


### Bug Fixes

* **compaction:** honor provider usage at automatic thresholds ([#1224](https://github.com/matthewyjiang/rho/issues/1224)) ([2b0fdf5](https://github.com/matthewyjiang/rho/commit/2b0fdf5e6f2fc97c8a00c41994fc7656bdab594e))

## [5.4.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v5.3.0...rho-sdk-v5.4.0) (2026-09-10)


### Features

* **computer:** add opt-in desktop control through Cua Driver ([#1200](https://github.com/matthewyjiang/rho/issues/1200)) ([8fb622a](https://github.com/matthewyjiang/rho/commit/8fb622a7b3f5db7b756ee27892bad8723fbb4827))


### Bug Fixes

* **codex:** preserve encrypted reasoning across model switches ([#1198](https://github.com/matthewyjiang/rho/issues/1198)) ([2a37242](https://github.com/matthewyjiang/rho/commit/2a3724211531c6d7aedb09c5253ee0759cde983c))
* **sdk:** keep tool history paired when cancelling agents ([#1199](https://github.com/matthewyjiang/rho/issues/1199)) ([d8a2e87](https://github.com/matthewyjiang/rho/commit/d8a2e87e1bbc76d3c0769f0f369a443368c83a57))

## [5.3.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v5.2.1...rho-sdk-v5.3.0) (2026-09-06)


### Features

* **questionnaire:** allow explicit timed fallback answers ([#1184](https://github.com/matthewyjiang/rho/issues/1184)) ([3f66de5](https://github.com/matthewyjiang/rho/commit/3f66de57ad35b82847a7e43d98eea6c667bebf30))


### Bug Fixes

* **codex:** preserve compaction summaries across model switches ([#1181](https://github.com/matthewyjiang/rho/issues/1181)) ([af9e72e](https://github.com/matthewyjiang/rho/commit/af9e72eeac7949363a36adfd5245798d86c951f8))
* **tui:** keep agent notifications distinct from human messages ([#1182](https://github.com/matthewyjiang/rho/issues/1182)) ([ab689b5](https://github.com/matthewyjiang/rho/commit/ab689b54ea1471a2e2d34d295fdac8ab3dd2bb70))

## [5.2.1](https://github.com/matthewyjiang/rho/compare/rho-sdk-v5.2.0...rho-sdk-v5.2.1) (2026-09-05)


### Bug Fixes

* **runtime:** reconcile background notifications before completion ([#1166](https://github.com/matthewyjiang/rho/issues/1166)) ([b5630f6](https://github.com/matthewyjiang/rho/commit/b5630f671233519a3036608534f52d8ea8a51ac7))


### Performance Improvements

* **runtime:** speed up session replay and streamed rendering ([#1163](https://github.com/matthewyjiang/rho/issues/1163)) ([242460c](https://github.com/matthewyjiang/rho/commit/242460c7d7e84c7c11d3503d0c027ca409284922))

## [5.2.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v5.1.2...rho-sdk-v5.2.0) (2026-09-04)


### Features

* **openai:** forward mid-turn steering over the Codex websocket on gpt-6-astra ([#1150](https://github.com/matthewyjiang/rho/issues/1150)) ([3628bda](https://github.com/matthewyjiang/rho/commit/3628bda95035a5b13da18f1bd42404622d1a39cd))
* **openai:** send reasoning changes as configuration_update on gpt-6-astra ([#1149](https://github.com/matthewyjiang/rho/issues/1149)) ([7928476](https://github.com/matthewyjiang/rho/commit/792847602525f27743240ae9aa194c4ce9f50324))
* **rho-sdk:** run async tool calls as detached jobs ([#1151](https://github.com/matthewyjiang/rho/issues/1151)) ([ed4c276](https://github.com/matthewyjiang/rho/commit/ed4c276011a5d649b258b9583774db65ba44c4e2))

## [5.1.2](https://github.com/matthewyjiang/rho/compare/rho-sdk-v5.1.1...rho-sdk-v5.1.2) (2026-09-03)


### Bug Fixes

* **compaction:** /compact always shrinks context on large-window models ([#1132](https://github.com/matthewyjiang/rho/issues/1132)) ([d7522b6](https://github.com/matthewyjiang/rho/commit/d7522b68b9c224e11092ad16d95717156b6b7452))

## [5.1.1](https://github.com/matthewyjiang/rho/compare/rho-sdk-v5.1.0...rho-sdk-v5.1.1) (2026-08-30)


### Bug Fixes

* **sdk:** stop burst-replayed proxy streams from inflating tok/s ([#1103](https://github.com/matthewyjiang/rho/issues/1103)) ([d4e88ae](https://github.com/matthewyjiang/rho/commit/d4e88aea5d61195eb267faa49877dad11f650c29))

## [5.1.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v5.0.0...rho-sdk-v5.1.0) (2026-08-30)


### Features

* **sdk:** put the requested capability on after_tool_use ([#1090](https://github.com/matthewyjiang/rho/issues/1090)) ([90f1a0e](https://github.com/matthewyjiang/rho/commit/90f1a0ec781930f8ed98b6f7b80953ffc04a7587))
* **tui:** add /side overlay for frozen-context asides ([#1094](https://github.com/matthewyjiang/rho/issues/1094)) ([3ebbdf9](https://github.com/matthewyjiang/rho/commit/3ebbdf951f01c6a32e827d4b819bdd9441c76684))

## [5.0.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v4.2.0...rho-sdk-v5.0.0) (2026-08-27)


### ⚠ BREAKING CHANGES

* rho-sdk removes RunEvent::ProviderActivity and the PROVIDER_ACTIVITY_* constants, collapses ProviderStreamResetReason retryable variants into RetryableFailure { kind, retry_after }, removes ModelCallMetrics::output_tokens_per_second, adds revision to RunEvent::Failed, folds ContextEstimated into StepStarted, and replaces the stringly generation-output-token carriers with a typed ModelCallMetrics::generation_output_tokens metric and ModelEvent::GenerationOutputTokens variant. rho-providers adds ProviderId::OpenAiCompatible for config-defined hosts, folds CustomProviderOptions into CustomProviderSpec (removing the _with_lookup/ _with_options funnels), makes providers() include custom hosts (removing visible_providers), removes deprecated registry API-base re-exports and ProviderRuntime::same_family, and drops the CredentialStore parameter from OpenAiProvider::new_with_identity. rho-tools removes the edit_file tool-name alias, the write_file frontmatter alias, and the EditToolKind type alias.

### Code Refactoring

* pay down all NEXT_MAJOR debt for the next major, net -986 lines ([#1062](https://github.com/matthewyjiang/rho/issues/1062)) ([0e17bdb](https://github.com/matthewyjiang/rho/commit/0e17bdb5e9fa21440fffbbe00171830ac0d1d3c2))

## [4.2.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v4.1.1...rho-sdk-v4.2.0) (2026-08-21)


### Features

* **acp:** let hosts set reasoning through thought_level ([#1015](https://github.com/matthewyjiang/rho/issues/1015)) ([5cda8e8](https://github.com/matthewyjiang/rho/commit/5cda8e8308682fa13c9d6001ec12989f0d030bb4))

## [4.1.1](https://github.com/matthewyjiang/rho/compare/rho-sdk-v4.1.0...rho-sdk-v4.1.1) (2026-08-20)


### Bug Fixes

* **tui:** stop openai-compatible cost jumping on submit ([#1008](https://github.com/matthewyjiang/rho/issues/1008)) ([51f881f](https://github.com/matthewyjiang/rho/commit/51f881f68d663b1d15a0b280f0fef76cbcf9a8ba))

## [4.1.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v4.0.1...rho-sdk-v4.1.0) (2026-08-17)


### Features

* **xai:** let grok generate and edit images in the conversation ([#967](https://github.com/matthewyjiang/rho/issues/967)) ([47c03c1](https://github.com/matthewyjiang/rho/commit/47c03c1d2b13864d32a69b27c21da4db54572e0e))

## [4.0.1](https://github.com/matthewyjiang/rho/compare/rho-sdk-v4.0.0...rho-sdk-v4.0.1) (2026-08-15)


### Bug Fixes

* **session:** v1 upgrades no longer write an unloadable transcript ([#939](https://github.com/matthewyjiang/rho/issues/939)) ([1dc1002](https://github.com/matthewyjiang/rho/commit/1dc1002c5c60ddc2a2889a12d92ead905cd4b6d3))

## [4.0.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v3.1.0...rho-sdk-v4.0.0) (2026-08-12)


### ⚠ BREAKING CHANGES

* **hooks:** `AuthorizationDenialKind` and `ApprovalAuditDecision` gain a hook variant. Both are `#[non_exhaustive]`, so only exhaustive matches written before this change need updating.
* **xai:** ModelEvent::WebSearch and RunEvent::WebSearch now carry a name field so hosts can distinguish web_search from x_search.

### Features

* add advisor mode with a selectable advisor model ([#752](https://github.com/matthewyjiang/rho/issues/752)) ([13c1ebb](https://github.com/matthewyjiang/rho/commit/13c1ebb89edfde2924ee760c7621b099fd510708))
* **config:** mid-session edit tool, advisor, and auto preference ([#840](https://github.com/matthewyjiang/rho/issues/840)) ([423d026](https://github.com/matthewyjiang/rho/commit/423d02690edee36a6dc692ac25d8fd9013d33139))
* **hooks:** add typed lifecycle hooks ([#668](https://github.com/matthewyjiang/rho/issues/668)) ([4a69c3d](https://github.com/matthewyjiang/rho/commit/4a69c3dfbc2136a8c23dff515909e23886b8651f))
* **openai:** add fast mode ([#610](https://github.com/matthewyjiang/rho/issues/610)) ([8c5cd6d](https://github.com/matthewyjiang/rho/commit/8c5cd6d19e1758b85fc25c345769e49426f10ad0))
* **permission:** rename Auto to Bypass and add classifier Auto ([#870](https://github.com/matthewyjiang/rho/issues/870)) ([3192daa](https://github.com/matthewyjiang/rho/commit/3192daa713f7202f44727ec4acb83d0c646d1286))
* **providers:** add native Google Gemini support ([#430](https://github.com/matthewyjiang/rho/issues/430)) ([34ef307](https://github.com/matthewyjiang/rho/commit/34ef3076d08afb9b1261973318e2173a7d14a613))
* **providers:** add Qwen Token Plan OpenAI-compatible provider ([#738](https://github.com/matthewyjiang/rho/issues/738)) ([6aa6df2](https://github.com/matthewyjiang/rho/commit/6aa6df2e812674b721bedd3b65c7c2cdb359a1e4))
* **providers:** use OpenAI server-side compaction for codex and api-key ([#514](https://github.com/matthewyjiang/rho/issues/514)) ([b18eadd](https://github.com/matthewyjiang/rho/commit/b18eadd6752de2945361cd59a60ffc4cc7b807ad))
* **questionnaire:** add focused default selection ([#530](https://github.com/matthewyjiang/rho/issues/530)) ([47d1853](https://github.com/matthewyjiang/rho/commit/47d185377a68881c96db18ee186b3173215e39ee))
* **questionnaire:** support choice descriptions ([#510](https://github.com/matthewyjiang/rho/issues/510)) ([066899c](https://github.com/matthewyjiang/rho/commit/066899c2ad12ca23c2b7772de4b0a6a3c6161497))
* **sdk:** add embeddable Rho runtime ([#262](https://github.com/matthewyjiang/rho/issues/262)) ([6fdac81](https://github.com/matthewyjiang/rho/commit/6fdac81b2a2d68331b72ecf768ad7631dada9d72))
* **sdk:** execute independent tool calls concurrently ([#459](https://github.com/matthewyjiang/rho/issues/459)) ([0bb5a83](https://github.com/matthewyjiang/rho/commit/0bb5a830adc191d09ab40726577483c72cecf74f))
* **sessions:** add conversation tree navigation ([#474](https://github.com/matthewyjiang/rho/issues/474)) ([8abb138](https://github.com/matthewyjiang/rho/commit/8abb1387a0c96dcf3142166d27b4db108d1c5181))
* **subagents:** add parent-child plain-text messaging for Rho runtime ([#852](https://github.com/matthewyjiang/rho/issues/852)) ([dd25d8e](https://github.com/matthewyjiang/rho/commit/dd25d8e3e48fd531e777e31fcad9c948a2a9ebfe))
* **subagents:** route background questionnaires to parent ([#539](https://github.com/matthewyjiang/rho/issues/539)) ([e0cab31](https://github.com/matthewyjiang/rho/commit/e0cab3182e9fc833fbf304c7dad5714f73b89952))
* **tui:** add retractable pending input ([#334](https://github.com/matthewyjiang/rho/issues/334)) ([5f293a2](https://github.com/matthewyjiang/rho/commit/5f293a2221e0dcd5457eccbc8675eed2463d878e))
* **tui:** redesign questionnaire with tabbed question layout ([#369](https://github.com/matthewyjiang/rho/issues/369)) ([a90135a](https://github.com/matthewyjiang/rho/commit/a90135a494409cfc1c99ffd2226bee9075788d41))
* **tui:** render read file image previews ([#393](https://github.com/matthewyjiang/rho/issues/393)) ([52165ec](https://github.com/matthewyjiang/rho/commit/52165eccb9429cbfe80c6ec1390aa5e97be19df8))
* **tui:** show detailed activity stages ([#403](https://github.com/matthewyjiang/rho/issues/403)) ([267a47b](https://github.com/matthewyjiang/rho/commit/267a47bd3894f7a6ed64c82d98920a2c2d585e91))
* **tui:** show model output token rate ([#623](https://github.com/matthewyjiang/rho/issues/623)) ([a5aa688](https://github.com/matthewyjiang/rho/commit/a5aa688686d9f4f08d064462ccfa4fd542aa979d))
* **usage:** add durable request ledger ([#381](https://github.com/matthewyjiang/rho/issues/381)) ([0502b99](https://github.com/matthewyjiang/rho/commit/0502b9987be74a8922f675ab941eadb23bc88b12))
* **workflow:** add deterministic DAG workflows ([#680](https://github.com/matthewyjiang/rho/issues/680)) ([77f36f9](https://github.com/matthewyjiang/rho/commit/77f36f9cc6992f78ab59ac481a1f2dc4e00350a0))
* **xai:** support hosted x_search tool ([#647](https://github.com/matthewyjiang/rho/issues/647)) ([cd0c897](https://github.com/matthewyjiang/rho/commit/cd0c897570376cf39d2d99b40c58c55b22fc6133))


### Bug Fixes

* exclude reasoning tokens from throughput ([#819](https://github.com/matthewyjiang/rho/issues/819)) ([d261b5b](https://github.com/matthewyjiang/rho/commit/d261b5b35bfb119f49a81d83b33ca06b62b383e7))
* **kimi:** use provider-native K3 reasoning ([#402](https://github.com/matthewyjiang/rho/issues/402)) ([5453cdc](https://github.com/matthewyjiang/rho/commit/5453cdc5c78df2b11b3e5bbab4ea96c5fba635d9))
* **metrics:** include reasoning latency in output rate ([#632](https://github.com/matthewyjiang/rho/issues/632)) ([7f7fa39](https://github.com/matthewyjiang/rho/commit/7f7fa39d88e3032a4433a105e07a785989406944))
* **openai:** align Codex Responses wire contracts ([#644](https://github.com/matthewyjiang/rho/issues/644)) ([76cf855](https://github.com/matthewyjiang/rho/commit/76cf8554c390dfa112801016f2c05bd929c35eee))
* **poolside:** publish final stream usage snapshot ([#516](https://github.com/matthewyjiang/rho/issues/516)) ([d51ebab](https://github.com/matthewyjiang/rho/commit/d51ebabcc4823ef11b21b8fadecd6625956146d2))
* **providers:** show bounded error diagnostics ([#344](https://github.com/matthewyjiang/rho/issues/344)) ([e3fc489](https://github.com/matthewyjiang/rho/commit/e3fc48984590d34e19238e157e2479fa3c9d0d20))
* **providers:** surface rate-limit reset time and /limits pointer ([#733](https://github.com/matthewyjiang/rho/issues/733)) ([b9371fc](https://github.com/matthewyjiang/rho/commit/b9371fc69fb9b195f9f400d872195c91f031a6b2))
* **sdk:** commit turn history on provider failure ([#739](https://github.com/matthewyjiang/rho/issues/739)) ([b4158ab](https://github.com/matthewyjiang/rho/commit/b4158ab1a58974dd29e43f6970dbe2fd08f714b5))
* **sdk:** recover failed 1.17.1 release packaging ([#587](https://github.com/matthewyjiang/rho/issues/587)) ([224189e](https://github.com/matthewyjiang/rho/commit/224189e2d4fc2ec5f23cb88d80065d82c91ef40b))
* **sdk:** recover failed 1.32.0 release packaging ([#792](https://github.com/matthewyjiang/rho/issues/792)) ([a782145](https://github.com/matthewyjiang/rho/commit/a782145820f2924a47140f9e8cd8e3cbd13be8a3))
* **sdk:** retry retryable provider failures instead of failing the run ([#401](https://github.com/matthewyjiang/rho/issues/401)) ([b2867da](https://github.com/matthewyjiang/rho/commit/b2867da58eab9636c5e9691fe1de25e669a36dc3))
* **sdk:** serialize identical concurrent approval requests to prompt once ([#469](https://github.com/matthewyjiang/rho/issues/469)) ([45b2b0a](https://github.com/matthewyjiang/rho/commit/45b2b0a34fd3a2482f515a4a4e613fd18ffa103f))
* **sdk:** stabilize compaction release benchmark ([#561](https://github.com/matthewyjiang/rho/issues/561)) ([8364edc](https://github.com/matthewyjiang/rho/commit/8364edc7f8d1acb3967a061b0da02fd4a102a787))
* **skills:** enforce manual skill invocation ([#453](https://github.com/matthewyjiang/rho/issues/453)) ([4f6f043](https://github.com/matthewyjiang/rho/commit/4f6f043026622fc46a8d93e4ee8b743ccb2a36ea))
* **subagents:** run multi-agent batches in parallel ([#544](https://github.com/matthewyjiang/rho/issues/544)) ([7dd6706](https://github.com/matthewyjiang/rho/commit/7dd6706f6aade0a45d70336a42d259b4a3c12a4f))
* **tools:** allow file paths outside workspace ([#537](https://github.com/matthewyjiang/rho/issues/537)) ([8a3cc24](https://github.com/matthewyjiang/rho/commit/8a3cc24468e89bb509fefbefced738b706b1e43d))
* **tools:** scrub provider credential env vars from child processes ([#502](https://github.com/matthewyjiang/rho/issues/502)) ([6d66913](https://github.com/matthewyjiang/rho/commit/6d669135caa7aa160f8c81c109f0c99736b70e63))
* **tui:** open approval prompts at the start and default to deny ([#636](https://github.com/matthewyjiang/rho/issues/636)) ([59efc07](https://github.com/matthewyjiang/rho/commit/59efc07b26bf67597ebbe05551cd22f3affedc96))
* **tui:** report generation token throughput ([#803](https://github.com/matthewyjiang/rho/issues/803)) ([4772f68](https://github.com/matthewyjiang/rho/commit/4772f68ccad3fc1edf65aa666d9a49f74bfab960))
* **tui:** report herdr blocked during questionnaire ([#500](https://github.com/matthewyjiang/rho/issues/500)) ([1dcdbe9](https://github.com/matthewyjiang/rho/commit/1dcdbe9e86bb61cf0cd55a705c28941d9dfcb241))
* **tui:** show codex fast mode and report tier fallback ([#663](https://github.com/matthewyjiang/rho/issues/663)) ([177043f](https://github.com/matthewyjiang/rho/commit/177043f5022a1798ae45b0d987e6c6ceaf470d1c))
* **tui:** show hosted x_search tool cards ([#662](https://github.com/matthewyjiang/rho/issues/662)) ([4381667](https://github.com/matthewyjiang/rho/commit/438166754b79645d31b4fcefd92b3ea665567c94))
* **tui:** stabilize live stream tool cards and markdown previews ([#595](https://github.com/matthewyjiang/rho/issues/595)) ([752794f](https://github.com/matthewyjiang/rho/commit/752794f407d65533e97924d6e89ceeba443886c0))


### Performance Improvements

* optimize orchestration and session hot paths ([#603](https://github.com/matthewyjiang/rho/issues/603)) ([62aa8f5](https://github.com/matthewyjiang/rho/commit/62aa8f50358fc82f1e6bef5bf0d2348fc6c0aaac))
* reduce hot-path allocations and redundant I/O ([#280](https://github.com/matthewyjiang/rho/issues/280)) ([c18e582](https://github.com/matthewyjiang/rho/commit/c18e5823156254dccf59080864e775990c1b89cb))
* **sdk:** avoid duplicate history clone during compaction ([#276](https://github.com/matthewyjiang/rho/issues/276)) ([79e3926](https://github.com/matthewyjiang/rho/commit/79e3926f2de855860c3418baa67a3dc78aa20870))

## [3.0.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v2.1.0...rho-sdk-v3.0.0) (2026-08-11)


### ⚠ BREAKING CHANGES

* **hooks:** `AuthorizationDenialKind` and `ApprovalAuditDecision` gain a hook variant. Both are `#[non_exhaustive]`, so only exhaustive matches written before this change need updating.
* **xai:** ModelEvent::WebSearch and RunEvent::WebSearch now carry a name field so hosts can distinguish web_search from x_search.

### Features

* add advisor mode with a selectable advisor model ([#752](https://github.com/matthewyjiang/rho/issues/752)) ([13c1ebb](https://github.com/matthewyjiang/rho/commit/13c1ebb89edfde2924ee760c7621b099fd510708))
* **config:** mid-session edit tool, advisor, and auto preference ([#840](https://github.com/matthewyjiang/rho/issues/840)) ([423d026](https://github.com/matthewyjiang/rho/commit/423d02690edee36a6dc692ac25d8fd9013d33139))
* **hooks:** add typed lifecycle hooks ([#668](https://github.com/matthewyjiang/rho/issues/668)) ([4a69c3d](https://github.com/matthewyjiang/rho/commit/4a69c3dfbc2136a8c23dff515909e23886b8651f))
* **openai:** add fast mode ([#610](https://github.com/matthewyjiang/rho/issues/610)) ([8c5cd6d](https://github.com/matthewyjiang/rho/commit/8c5cd6d19e1758b85fc25c345769e49426f10ad0))
* **providers:** add native Google Gemini support ([#430](https://github.com/matthewyjiang/rho/issues/430)) ([34ef307](https://github.com/matthewyjiang/rho/commit/34ef3076d08afb9b1261973318e2173a7d14a613))
* **providers:** add Qwen Token Plan OpenAI-compatible provider ([#738](https://github.com/matthewyjiang/rho/issues/738)) ([6aa6df2](https://github.com/matthewyjiang/rho/commit/6aa6df2e812674b721bedd3b65c7c2cdb359a1e4))
* **providers:** use OpenAI server-side compaction for codex and api-key ([#514](https://github.com/matthewyjiang/rho/issues/514)) ([b18eadd](https://github.com/matthewyjiang/rho/commit/b18eadd6752de2945361cd59a60ffc4cc7b807ad))
* **questionnaire:** add focused default selection ([#530](https://github.com/matthewyjiang/rho/issues/530)) ([47d1853](https://github.com/matthewyjiang/rho/commit/47d185377a68881c96db18ee186b3173215e39ee))
* **questionnaire:** support choice descriptions ([#510](https://github.com/matthewyjiang/rho/issues/510)) ([066899c](https://github.com/matthewyjiang/rho/commit/066899c2ad12ca23c2b7772de4b0a6a3c6161497))
* **sdk:** add embeddable Rho runtime ([#262](https://github.com/matthewyjiang/rho/issues/262)) ([6fdac81](https://github.com/matthewyjiang/rho/commit/6fdac81b2a2d68331b72ecf768ad7631dada9d72))
* **sdk:** execute independent tool calls concurrently ([#459](https://github.com/matthewyjiang/rho/issues/459)) ([0bb5a83](https://github.com/matthewyjiang/rho/commit/0bb5a830adc191d09ab40726577483c72cecf74f))
* **sessions:** add conversation tree navigation ([#474](https://github.com/matthewyjiang/rho/issues/474)) ([8abb138](https://github.com/matthewyjiang/rho/commit/8abb1387a0c96dcf3142166d27b4db108d1c5181))
* **subagents:** add parent-child plain-text messaging for Rho runtime ([#852](https://github.com/matthewyjiang/rho/issues/852)) ([dd25d8e](https://github.com/matthewyjiang/rho/commit/dd25d8e3e48fd531e777e31fcad9c948a2a9ebfe))
* **subagents:** route background questionnaires to parent ([#539](https://github.com/matthewyjiang/rho/issues/539)) ([e0cab31](https://github.com/matthewyjiang/rho/commit/e0cab3182e9fc833fbf304c7dad5714f73b89952))
* **tui:** add retractable pending input ([#334](https://github.com/matthewyjiang/rho/issues/334)) ([5f293a2](https://github.com/matthewyjiang/rho/commit/5f293a2221e0dcd5457eccbc8675eed2463d878e))
* **tui:** redesign questionnaire with tabbed question layout ([#369](https://github.com/matthewyjiang/rho/issues/369)) ([a90135a](https://github.com/matthewyjiang/rho/commit/a90135a494409cfc1c99ffd2226bee9075788d41))
* **tui:** render read file image previews ([#393](https://github.com/matthewyjiang/rho/issues/393)) ([52165ec](https://github.com/matthewyjiang/rho/commit/52165eccb9429cbfe80c6ec1390aa5e97be19df8))
* **tui:** show detailed activity stages ([#403](https://github.com/matthewyjiang/rho/issues/403)) ([267a47b](https://github.com/matthewyjiang/rho/commit/267a47bd3894f7a6ed64c82d98920a2c2d585e91))
* **tui:** show model output token rate ([#623](https://github.com/matthewyjiang/rho/issues/623)) ([a5aa688](https://github.com/matthewyjiang/rho/commit/a5aa688686d9f4f08d064462ccfa4fd542aa979d))
* **usage:** add durable request ledger ([#381](https://github.com/matthewyjiang/rho/issues/381)) ([0502b99](https://github.com/matthewyjiang/rho/commit/0502b9987be74a8922f675ab941eadb23bc88b12))
* **workflow:** add deterministic DAG workflows ([#680](https://github.com/matthewyjiang/rho/issues/680)) ([77f36f9](https://github.com/matthewyjiang/rho/commit/77f36f9cc6992f78ab59ac481a1f2dc4e00350a0))
* **xai:** support hosted x_search tool ([#647](https://github.com/matthewyjiang/rho/issues/647)) ([cd0c897](https://github.com/matthewyjiang/rho/commit/cd0c897570376cf39d2d99b40c58c55b22fc6133))


### Bug Fixes

* exclude reasoning tokens from throughput ([#819](https://github.com/matthewyjiang/rho/issues/819)) ([d261b5b](https://github.com/matthewyjiang/rho/commit/d261b5b35bfb119f49a81d83b33ca06b62b383e7))
* **kimi:** use provider-native K3 reasoning ([#402](https://github.com/matthewyjiang/rho/issues/402)) ([5453cdc](https://github.com/matthewyjiang/rho/commit/5453cdc5c78df2b11b3e5bbab4ea96c5fba635d9))
* **metrics:** include reasoning latency in output rate ([#632](https://github.com/matthewyjiang/rho/issues/632)) ([7f7fa39](https://github.com/matthewyjiang/rho/commit/7f7fa39d88e3032a4433a105e07a785989406944))
* **openai:** align Codex Responses wire contracts ([#644](https://github.com/matthewyjiang/rho/issues/644)) ([76cf855](https://github.com/matthewyjiang/rho/commit/76cf8554c390dfa112801016f2c05bd929c35eee))
* **poolside:** publish final stream usage snapshot ([#516](https://github.com/matthewyjiang/rho/issues/516)) ([d51ebab](https://github.com/matthewyjiang/rho/commit/d51ebabcc4823ef11b21b8fadecd6625956146d2))
* **providers:** show bounded error diagnostics ([#344](https://github.com/matthewyjiang/rho/issues/344)) ([e3fc489](https://github.com/matthewyjiang/rho/commit/e3fc48984590d34e19238e157e2479fa3c9d0d20))
* **providers:** surface rate-limit reset time and /limits pointer ([#733](https://github.com/matthewyjiang/rho/issues/733)) ([b9371fc](https://github.com/matthewyjiang/rho/commit/b9371fc69fb9b195f9f400d872195c91f031a6b2))
* **sdk:** commit turn history on provider failure ([#739](https://github.com/matthewyjiang/rho/issues/739)) ([b4158ab](https://github.com/matthewyjiang/rho/commit/b4158ab1a58974dd29e43f6970dbe2fd08f714b5))
* **sdk:** recover failed 1.17.1 release packaging ([#587](https://github.com/matthewyjiang/rho/issues/587)) ([224189e](https://github.com/matthewyjiang/rho/commit/224189e2d4fc2ec5f23cb88d80065d82c91ef40b))
* **sdk:** recover failed 1.32.0 release packaging ([#792](https://github.com/matthewyjiang/rho/issues/792)) ([a782145](https://github.com/matthewyjiang/rho/commit/a782145820f2924a47140f9e8cd8e3cbd13be8a3))
* **sdk:** retry retryable provider failures instead of failing the run ([#401](https://github.com/matthewyjiang/rho/issues/401)) ([b2867da](https://github.com/matthewyjiang/rho/commit/b2867da58eab9636c5e9691fe1de25e669a36dc3))
* **sdk:** serialize identical concurrent approval requests to prompt once ([#469](https://github.com/matthewyjiang/rho/issues/469)) ([45b2b0a](https://github.com/matthewyjiang/rho/commit/45b2b0a34fd3a2482f515a4a4e613fd18ffa103f))
* **sdk:** stabilize compaction release benchmark ([#561](https://github.com/matthewyjiang/rho/issues/561)) ([8364edc](https://github.com/matthewyjiang/rho/commit/8364edc7f8d1acb3967a061b0da02fd4a102a787))
* **skills:** enforce manual skill invocation ([#453](https://github.com/matthewyjiang/rho/issues/453)) ([4f6f043](https://github.com/matthewyjiang/rho/commit/4f6f043026622fc46a8d93e4ee8b743ccb2a36ea))
* **subagents:** run multi-agent batches in parallel ([#544](https://github.com/matthewyjiang/rho/issues/544)) ([7dd6706](https://github.com/matthewyjiang/rho/commit/7dd6706f6aade0a45d70336a42d259b4a3c12a4f))
* **tools:** allow file paths outside workspace ([#537](https://github.com/matthewyjiang/rho/issues/537)) ([8a3cc24](https://github.com/matthewyjiang/rho/commit/8a3cc24468e89bb509fefbefced738b706b1e43d))
* **tools:** scrub provider credential env vars from child processes ([#502](https://github.com/matthewyjiang/rho/issues/502)) ([6d66913](https://github.com/matthewyjiang/rho/commit/6d669135caa7aa160f8c81c109f0c99736b70e63))
* **tui:** open approval prompts at the start and default to deny ([#636](https://github.com/matthewyjiang/rho/issues/636)) ([59efc07](https://github.com/matthewyjiang/rho/commit/59efc07b26bf67597ebbe05551cd22f3affedc96))
* **tui:** report generation token throughput ([#803](https://github.com/matthewyjiang/rho/issues/803)) ([4772f68](https://github.com/matthewyjiang/rho/commit/4772f68ccad3fc1edf65aa666d9a49f74bfab960))
* **tui:** report herdr blocked during questionnaire ([#500](https://github.com/matthewyjiang/rho/issues/500)) ([1dcdbe9](https://github.com/matthewyjiang/rho/commit/1dcdbe9e86bb61cf0cd55a705c28941d9dfcb241))
* **tui:** show codex fast mode and report tier fallback ([#663](https://github.com/matthewyjiang/rho/issues/663)) ([177043f](https://github.com/matthewyjiang/rho/commit/177043f5022a1798ae45b0d987e6c6ceaf470d1c))
* **tui:** show hosted x_search tool cards ([#662](https://github.com/matthewyjiang/rho/issues/662)) ([4381667](https://github.com/matthewyjiang/rho/commit/438166754b79645d31b4fcefd92b3ea665567c94))
* **tui:** stabilize live stream tool cards and markdown previews ([#595](https://github.com/matthewyjiang/rho/issues/595)) ([752794f](https://github.com/matthewyjiang/rho/commit/752794f407d65533e97924d6e89ceeba443886c0))


### Performance Improvements

* optimize orchestration and session hot paths ([#603](https://github.com/matthewyjiang/rho/issues/603)) ([62aa8f5](https://github.com/matthewyjiang/rho/commit/62aa8f50358fc82f1e6bef5bf0d2348fc6c0aaac))
* reduce hot-path allocations and redundant I/O ([#280](https://github.com/matthewyjiang/rho/issues/280)) ([c18e582](https://github.com/matthewyjiang/rho/commit/c18e5823156254dccf59080864e775990c1b89cb))
* **sdk:** avoid duplicate history clone during compaction ([#276](https://github.com/matthewyjiang/rho/issues/276)) ([79e3926](https://github.com/matthewyjiang/rho/commit/79e3926f2de855860c3418baa67a3dc78aa20870))

## [2.0.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v1.18.0...rho-sdk-v2.0.0) (2026-08-10)


### ⚠ BREAKING CHANGES

* **hooks:** `AuthorizationDenialKind` and `ApprovalAuditDecision` gain a hook variant. Both are `#[non_exhaustive]`, so only exhaustive matches written before this change need updating.
* **xai:** ModelEvent::WebSearch and RunEvent::WebSearch now carry a name field so hosts can distinguish web_search from x_search.

### Features

* add advisor mode with a selectable advisor model ([#752](https://github.com/matthewyjiang/rho/issues/752)) ([13c1ebb](https://github.com/matthewyjiang/rho/commit/13c1ebb89edfde2924ee760c7621b099fd510708))
* **config:** mid-session edit tool, advisor, and auto preference ([#840](https://github.com/matthewyjiang/rho/issues/840)) ([423d026](https://github.com/matthewyjiang/rho/commit/423d02690edee36a6dc692ac25d8fd9013d33139))
* **hooks:** add typed lifecycle hooks ([#668](https://github.com/matthewyjiang/rho/issues/668)) ([4a69c3d](https://github.com/matthewyjiang/rho/commit/4a69c3dfbc2136a8c23dff515909e23886b8651f))
* **openai:** add fast mode ([#610](https://github.com/matthewyjiang/rho/issues/610)) ([8c5cd6d](https://github.com/matthewyjiang/rho/commit/8c5cd6d19e1758b85fc25c345769e49426f10ad0))
* **providers:** add native Google Gemini support ([#430](https://github.com/matthewyjiang/rho/issues/430)) ([34ef307](https://github.com/matthewyjiang/rho/commit/34ef3076d08afb9b1261973318e2173a7d14a613))
* **providers:** add Qwen Token Plan OpenAI-compatible provider ([#738](https://github.com/matthewyjiang/rho/issues/738)) ([6aa6df2](https://github.com/matthewyjiang/rho/commit/6aa6df2e812674b721bedd3b65c7c2cdb359a1e4))
* **providers:** use OpenAI server-side compaction for codex and api-key ([#514](https://github.com/matthewyjiang/rho/issues/514)) ([b18eadd](https://github.com/matthewyjiang/rho/commit/b18eadd6752de2945361cd59a60ffc4cc7b807ad))
* **questionnaire:** add focused default selection ([#530](https://github.com/matthewyjiang/rho/issues/530)) ([47d1853](https://github.com/matthewyjiang/rho/commit/47d185377a68881c96db18ee186b3173215e39ee))
* **questionnaire:** support choice descriptions ([#510](https://github.com/matthewyjiang/rho/issues/510)) ([066899c](https://github.com/matthewyjiang/rho/commit/066899c2ad12ca23c2b7772de4b0a6a3c6161497))
* **sdk:** add embeddable Rho runtime ([#262](https://github.com/matthewyjiang/rho/issues/262)) ([6fdac81](https://github.com/matthewyjiang/rho/commit/6fdac81b2a2d68331b72ecf768ad7631dada9d72))
* **sdk:** execute independent tool calls concurrently ([#459](https://github.com/matthewyjiang/rho/issues/459)) ([0bb5a83](https://github.com/matthewyjiang/rho/commit/0bb5a830adc191d09ab40726577483c72cecf74f))
* **sessions:** add conversation tree navigation ([#474](https://github.com/matthewyjiang/rho/issues/474)) ([8abb138](https://github.com/matthewyjiang/rho/commit/8abb1387a0c96dcf3142166d27b4db108d1c5181))
* **subagents:** route background questionnaires to parent ([#539](https://github.com/matthewyjiang/rho/issues/539)) ([e0cab31](https://github.com/matthewyjiang/rho/commit/e0cab3182e9fc833fbf304c7dad5714f73b89952))
* **tui:** add retractable pending input ([#334](https://github.com/matthewyjiang/rho/issues/334)) ([5f293a2](https://github.com/matthewyjiang/rho/commit/5f293a2221e0dcd5457eccbc8675eed2463d878e))
* **tui:** redesign questionnaire with tabbed question layout ([#369](https://github.com/matthewyjiang/rho/issues/369)) ([a90135a](https://github.com/matthewyjiang/rho/commit/a90135a494409cfc1c99ffd2226bee9075788d41))
* **tui:** render read file image previews ([#393](https://github.com/matthewyjiang/rho/issues/393)) ([52165ec](https://github.com/matthewyjiang/rho/commit/52165eccb9429cbfe80c6ec1390aa5e97be19df8))
* **tui:** show detailed activity stages ([#403](https://github.com/matthewyjiang/rho/issues/403)) ([267a47b](https://github.com/matthewyjiang/rho/commit/267a47bd3894f7a6ed64c82d98920a2c2d585e91))
* **tui:** show model output token rate ([#623](https://github.com/matthewyjiang/rho/issues/623)) ([a5aa688](https://github.com/matthewyjiang/rho/commit/a5aa688686d9f4f08d064462ccfa4fd542aa979d))
* **usage:** add durable request ledger ([#381](https://github.com/matthewyjiang/rho/issues/381)) ([0502b99](https://github.com/matthewyjiang/rho/commit/0502b9987be74a8922f675ab941eadb23bc88b12))
* **workflow:** add deterministic DAG workflows ([#680](https://github.com/matthewyjiang/rho/issues/680)) ([77f36f9](https://github.com/matthewyjiang/rho/commit/77f36f9cc6992f78ab59ac481a1f2dc4e00350a0))
* **xai:** support hosted x_search tool ([#647](https://github.com/matthewyjiang/rho/issues/647)) ([cd0c897](https://github.com/matthewyjiang/rho/commit/cd0c897570376cf39d2d99b40c58c55b22fc6133))


### Bug Fixes

* exclude reasoning tokens from throughput ([#819](https://github.com/matthewyjiang/rho/issues/819)) ([d261b5b](https://github.com/matthewyjiang/rho/commit/d261b5b35bfb119f49a81d83b33ca06b62b383e7))
* **kimi:** use provider-native K3 reasoning ([#402](https://github.com/matthewyjiang/rho/issues/402)) ([5453cdc](https://github.com/matthewyjiang/rho/commit/5453cdc5c78df2b11b3e5bbab4ea96c5fba635d9))
* **metrics:** include reasoning latency in output rate ([#632](https://github.com/matthewyjiang/rho/issues/632)) ([7f7fa39](https://github.com/matthewyjiang/rho/commit/7f7fa39d88e3032a4433a105e07a785989406944))
* **openai:** align Codex Responses wire contracts ([#644](https://github.com/matthewyjiang/rho/issues/644)) ([76cf855](https://github.com/matthewyjiang/rho/commit/76cf8554c390dfa112801016f2c05bd929c35eee))
* **poolside:** publish final stream usage snapshot ([#516](https://github.com/matthewyjiang/rho/issues/516)) ([d51ebab](https://github.com/matthewyjiang/rho/commit/d51ebabcc4823ef11b21b8fadecd6625956146d2))
* **providers:** show bounded error diagnostics ([#344](https://github.com/matthewyjiang/rho/issues/344)) ([e3fc489](https://github.com/matthewyjiang/rho/commit/e3fc48984590d34e19238e157e2479fa3c9d0d20))
* **providers:** surface rate-limit reset time and /limits pointer ([#733](https://github.com/matthewyjiang/rho/issues/733)) ([b9371fc](https://github.com/matthewyjiang/rho/commit/b9371fc69fb9b195f9f400d872195c91f031a6b2))
* **sdk:** commit turn history on provider failure ([#739](https://github.com/matthewyjiang/rho/issues/739)) ([b4158ab](https://github.com/matthewyjiang/rho/commit/b4158ab1a58974dd29e43f6970dbe2fd08f714b5))
* **sdk:** recover failed 1.17.1 release packaging ([#587](https://github.com/matthewyjiang/rho/issues/587)) ([224189e](https://github.com/matthewyjiang/rho/commit/224189e2d4fc2ec5f23cb88d80065d82c91ef40b))
* **sdk:** recover failed 1.32.0 release packaging ([#792](https://github.com/matthewyjiang/rho/issues/792)) ([a782145](https://github.com/matthewyjiang/rho/commit/a782145820f2924a47140f9e8cd8e3cbd13be8a3))
* **sdk:** retry retryable provider failures instead of failing the run ([#401](https://github.com/matthewyjiang/rho/issues/401)) ([b2867da](https://github.com/matthewyjiang/rho/commit/b2867da58eab9636c5e9691fe1de25e669a36dc3))
* **sdk:** serialize identical concurrent approval requests to prompt once ([#469](https://github.com/matthewyjiang/rho/issues/469)) ([45b2b0a](https://github.com/matthewyjiang/rho/commit/45b2b0a34fd3a2482f515a4a4e613fd18ffa103f))
* **sdk:** stabilize compaction release benchmark ([#561](https://github.com/matthewyjiang/rho/issues/561)) ([8364edc](https://github.com/matthewyjiang/rho/commit/8364edc7f8d1acb3967a061b0da02fd4a102a787))
* **skills:** enforce manual skill invocation ([#453](https://github.com/matthewyjiang/rho/issues/453)) ([4f6f043](https://github.com/matthewyjiang/rho/commit/4f6f043026622fc46a8d93e4ee8b743ccb2a36ea))
* **subagents:** run multi-agent batches in parallel ([#544](https://github.com/matthewyjiang/rho/issues/544)) ([7dd6706](https://github.com/matthewyjiang/rho/commit/7dd6706f6aade0a45d70336a42d259b4a3c12a4f))
* **tools:** allow file paths outside workspace ([#537](https://github.com/matthewyjiang/rho/issues/537)) ([8a3cc24](https://github.com/matthewyjiang/rho/commit/8a3cc24468e89bb509fefbefced738b706b1e43d))
* **tools:** scrub provider credential env vars from child processes ([#502](https://github.com/matthewyjiang/rho/issues/502)) ([6d66913](https://github.com/matthewyjiang/rho/commit/6d669135caa7aa160f8c81c109f0c99736b70e63))
* **tui:** open approval prompts at the start and default to deny ([#636](https://github.com/matthewyjiang/rho/issues/636)) ([59efc07](https://github.com/matthewyjiang/rho/commit/59efc07b26bf67597ebbe05551cd22f3affedc96))
* **tui:** report generation token throughput ([#803](https://github.com/matthewyjiang/rho/issues/803)) ([4772f68](https://github.com/matthewyjiang/rho/commit/4772f68ccad3fc1edf65aa666d9a49f74bfab960))
* **tui:** report herdr blocked during questionnaire ([#500](https://github.com/matthewyjiang/rho/issues/500)) ([1dcdbe9](https://github.com/matthewyjiang/rho/commit/1dcdbe9e86bb61cf0cd55a705c28941d9dfcb241))
* **tui:** show codex fast mode and report tier fallback ([#663](https://github.com/matthewyjiang/rho/issues/663)) ([177043f](https://github.com/matthewyjiang/rho/commit/177043f5022a1798ae45b0d987e6c6ceaf470d1c))
* **tui:** show hosted x_search tool cards ([#662](https://github.com/matthewyjiang/rho/issues/662)) ([4381667](https://github.com/matthewyjiang/rho/commit/438166754b79645d31b4fcefd92b3ea665567c94))
* **tui:** stabilize live stream tool cards and markdown previews ([#595](https://github.com/matthewyjiang/rho/issues/595)) ([752794f](https://github.com/matthewyjiang/rho/commit/752794f407d65533e97924d6e89ceeba443886c0))


### Performance Improvements

* optimize orchestration and session hot paths ([#603](https://github.com/matthewyjiang/rho/issues/603)) ([62aa8f5](https://github.com/matthewyjiang/rho/commit/62aa8f50358fc82f1e6bef5bf0d2348fc6c0aaac))
* reduce hot-path allocations and redundant I/O ([#280](https://github.com/matthewyjiang/rho/issues/280)) ([c18e582](https://github.com/matthewyjiang/rho/commit/c18e5823156254dccf59080864e775990c1b89cb))
* **sdk:** avoid duplicate history clone during compaction ([#276](https://github.com/matthewyjiang/rho/issues/276)) ([79e3926](https://github.com/matthewyjiang/rho/commit/79e3926f2de855860c3418baa67a3dc78aa20870))

## [1.17.3](https://github.com/matthewyjiang/rho/compare/rho-sdk-v1.17.2...rho-sdk-v1.17.3) (2026-08-08)


### Bug Fixes

* exclude reasoning tokens from throughput ([#819](https://github.com/matthewyjiang/rho/issues/819)) ([d261b5b](https://github.com/matthewyjiang/rho/commit/d261b5b35bfb119f49a81d83b33ca06b62b383e7))

## [1.17.2](https://github.com/matthewyjiang/rho/compare/rho-sdk-v1.17.1...rho-sdk-v1.17.2) (2026-08-07)


### Bug Fixes

* **tui:** report generation token throughput ([#803](https://github.com/matthewyjiang/rho/issues/803)) ([4772f68](https://github.com/matthewyjiang/rho/commit/4772f68ccad3fc1edf65aa666d9a49f74bfab960))

## [1.17.1](https://github.com/matthewyjiang/rho/compare/rho-sdk-v1.17.0...rho-sdk-v1.17.1) (2026-08-07)


### Bug Fixes

* **sdk:** recover failed 1.32.0 release packaging ([#792](https://github.com/matthewyjiang/rho/issues/792)) ([a782145](https://github.com/matthewyjiang/rho/commit/a782145820f2924a47140f9e8cd8e3cbd13be8a3))

## [1.17.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v1.16.0...rho-sdk-v1.17.0) (2026-08-06)


### Features

* add advisor mode with a selectable advisor model ([#752](https://github.com/matthewyjiang/rho/issues/752)) ([13c1ebb](https://github.com/matthewyjiang/rho/commit/13c1ebb89edfde2924ee760c7621b099fd510708))

## [1.16.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v1.15.2...rho-sdk-v1.16.0) (2026-08-04)


### Features

* **providers:** add Qwen Token Plan OpenAI-compatible provider ([#738](https://github.com/matthewyjiang/rho/issues/738)) ([6aa6df2](https://github.com/matthewyjiang/rho/commit/6aa6df2e812674b721bedd3b65c7c2cdb359a1e4))

## [1.15.2](https://github.com/matthewyjiang/rho/compare/rho-sdk-v1.15.1...rho-sdk-v1.15.2) (2026-08-04)


### Bug Fixes

* **sdk:** commit turn history on provider failure ([#739](https://github.com/matthewyjiang/rho/issues/739)) ([b4158ab](https://github.com/matthewyjiang/rho/commit/b4158ab1a58974dd29e43f6970dbe2fd08f714b5))

## [1.15.1](https://github.com/matthewyjiang/rho/compare/rho-sdk-v1.15.0...rho-sdk-v1.15.1) (2026-08-03)


### Bug Fixes

* **providers:** surface rate-limit reset time and /limits pointer ([#733](https://github.com/matthewyjiang/rho/issues/733)) ([b9371fc](https://github.com/matthewyjiang/rho/commit/b9371fc69fb9b195f9f400d872195c91f031a6b2))

## [1.15.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v1.14.0...rho-sdk-v1.15.0) (2026-08-02)


### Features

* **workflow:** add deterministic DAG workflows ([#680](https://github.com/matthewyjiang/rho/issues/680)) ([77f36f9](https://github.com/matthewyjiang/rho/commit/77f36f9cc6992f78ab59ac481a1f2dc4e00350a0))

## [1.14.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v1.13.1...rho-sdk-v1.14.0) (2026-07-31)


### Features

* **hooks:** add typed lifecycle hooks ([#668](https://github.com/matthewyjiang/rho/issues/668)) ([4a69c3d](https://github.com/matthewyjiang/rho/commit/4a69c3dfbc2136a8c23dff515909e23886b8651f))

## [1.13.1](https://github.com/matthewyjiang/rho/compare/rho-sdk-v1.13.0...rho-sdk-v1.13.1) (2026-07-30)


### Bug Fixes

* **tui:** show codex fast mode and report tier fallback ([#663](https://github.com/matthewyjiang/rho/issues/663)) ([177043f](https://github.com/matthewyjiang/rho/commit/177043f5022a1798ae45b0d987e6c6ceaf470d1c))
* **tui:** show hosted x_search tool cards ([#662](https://github.com/matthewyjiang/rho/issues/662)) ([4381667](https://github.com/matthewyjiang/rho/commit/438166754b79645d31b4fcefd92b3ea665567c94))

## [1.13.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v1.12.2...rho-sdk-v1.13.0) (2026-07-30)


### Features

* **xai:** support hosted x_search tool ([#647](https://github.com/matthewyjiang/rho/issues/647)) ([cd0c897](https://github.com/matthewyjiang/rho/commit/cd0c897570376cf39d2d99b40c58c55b22fc6133))


### Bug Fixes

* **openai:** align Codex Responses wire contracts ([#644](https://github.com/matthewyjiang/rho/issues/644)) ([76cf855](https://github.com/matthewyjiang/rho/commit/76cf8554c390dfa112801016f2c05bd929c35eee))

## [1.12.2](https://github.com/matthewyjiang/rho/compare/rho-sdk-v1.12.1...rho-sdk-v1.12.2) (2026-07-29)


### Bug Fixes

* **tui:** open approval prompts at the start and default to deny ([#636](https://github.com/matthewyjiang/rho/issues/636)) ([59efc07](https://github.com/matthewyjiang/rho/commit/59efc07b26bf67597ebbe05551cd22f3affedc96))

## [1.12.1](https://github.com/matthewyjiang/rho/compare/rho-sdk-v1.12.0...rho-sdk-v1.12.1) (2026-07-28)


### Bug Fixes

* **metrics:** include reasoning latency in output rate ([#632](https://github.com/matthewyjiang/rho/issues/632)) ([7f7fa39](https://github.com/matthewyjiang/rho/commit/7f7fa39d88e3032a4433a105e07a785989406944))

## [1.12.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v1.11.0...rho-sdk-v1.12.0) (2026-07-28)


### Features

* **tui:** show model output token rate ([#623](https://github.com/matthewyjiang/rho/issues/623)) ([a5aa688](https://github.com/matthewyjiang/rho/commit/a5aa688686d9f4f08d064462ccfa4fd542aa979d))

## [1.11.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v1.10.3...rho-sdk-v1.11.0) (2026-07-28)


### Features

* **openai:** add fast mode ([#610](https://github.com/matthewyjiang/rho/issues/610)) ([8c5cd6d](https://github.com/matthewyjiang/rho/commit/8c5cd6d19e1758b85fc25c345769e49426f10ad0))


### Performance Improvements

* optimize orchestration and session hot paths ([#603](https://github.com/matthewyjiang/rho/issues/603)) ([62aa8f5](https://github.com/matthewyjiang/rho/commit/62aa8f50358fc82f1e6bef5bf0d2348fc6c0aaac))

## [1.10.3](https://github.com/matthewyjiang/rho/compare/rho-sdk-v1.10.2...rho-sdk-v1.10.3) (2026-07-27)


### Bug Fixes

* **tui:** stabilize live stream tool cards and markdown previews ([#595](https://github.com/matthewyjiang/rho/issues/595)) ([752794f](https://github.com/matthewyjiang/rho/commit/752794f407d65533e97924d6e89ceeba443886c0))

## [1.10.2](https://github.com/matthewyjiang/rho/compare/rho-sdk-v1.10.1...rho-sdk-v1.10.2) (2026-07-27)


### Bug Fixes

* **sdk:** recover failed 1.17.1 release packaging ([#587](https://github.com/matthewyjiang/rho/issues/587)) ([224189e](https://github.com/matthewyjiang/rho/commit/224189e2d4fc2ec5f23cb88d80065d82c91ef40b))

## [1.10.1](https://github.com/matthewyjiang/rho/compare/rho-sdk-v1.10.0...rho-sdk-v1.10.1) (2026-07-26)


### Bug Fixes

* **sdk:** stabilize compaction release benchmark ([#561](https://github.com/matthewyjiang/rho/issues/561)) ([8364edc](https://github.com/matthewyjiang/rho/commit/8364edc7f8d1acb3967a061b0da02fd4a102a787))

## [1.10.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v1.9.0...rho-sdk-v1.10.0) (2026-07-25)


### Features

* **subagents:** route background questionnaires to parent ([#539](https://github.com/matthewyjiang/rho/issues/539)) ([e0cab31](https://github.com/matthewyjiang/rho/commit/e0cab3182e9fc833fbf304c7dad5714f73b89952))


### Bug Fixes

* **subagents:** run multi-agent batches in parallel ([#544](https://github.com/matthewyjiang/rho/issues/544)) ([7dd6706](https://github.com/matthewyjiang/rho/commit/7dd6706f6aade0a45d70336a42d259b4a3c12a4f))
* **tools:** allow file paths outside workspace ([#537](https://github.com/matthewyjiang/rho/issues/537)) ([8a3cc24](https://github.com/matthewyjiang/rho/commit/8a3cc24468e89bb509fefbefced738b706b1e43d))

## [1.9.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v1.8.0...rho-sdk-v1.9.0) (2026-07-24)


### Features

* **questionnaire:** add focused default selection ([#530](https://github.com/matthewyjiang/rho/issues/530)) ([47d1853](https://github.com/matthewyjiang/rho/commit/47d185377a68881c96db18ee186b3173215e39ee))

## [1.8.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v1.7.2...rho-sdk-v1.8.0) (2026-07-23)


### Features

* **providers:** use OpenAI server-side compaction for codex and api-key ([#514](https://github.com/matthewyjiang/rho/issues/514)) ([b18eadd](https://github.com/matthewyjiang/rho/commit/b18eadd6752de2945361cd59a60ffc4cc7b807ad))
* **questionnaire:** support choice descriptions ([#510](https://github.com/matthewyjiang/rho/issues/510)) ([066899c](https://github.com/matthewyjiang/rho/commit/066899c2ad12ca23c2b7772de4b0a6a3c6161497))


### Bug Fixes

* **poolside:** publish final stream usage snapshot ([#516](https://github.com/matthewyjiang/rho/issues/516)) ([d51ebab](https://github.com/matthewyjiang/rho/commit/d51ebabcc4823ef11b21b8fadecd6625956146d2))

## [1.7.2](https://github.com/matthewyjiang/rho/compare/rho-sdk-v1.7.1...rho-sdk-v1.7.2) (2026-07-22)


### Bug Fixes

* **tools:** scrub provider credential env vars from child processes ([#502](https://github.com/matthewyjiang/rho/issues/502)) ([6d66913](https://github.com/matthewyjiang/rho/commit/6d669135caa7aa160f8c81c109f0c99736b70e63))
* **tui:** report herdr blocked during questionnaire ([#500](https://github.com/matthewyjiang/rho/issues/500)) ([1dcdbe9](https://github.com/matthewyjiang/rho/commit/1dcdbe9e86bb61cf0cd55a705c28941d9dfcb241))

## [1.7.1](https://github.com/matthewyjiang/rho/compare/rho-sdk-v1.7.0...rho-sdk-v1.7.1) (2026-07-22)


### Bug Fixes

* **sdk:** serialize identical concurrent approval requests to prompt once ([#469](https://github.com/matthewyjiang/rho/issues/469)) ([45b2b0a](https://github.com/matthewyjiang/rho/commit/45b2b0a34fd3a2482f515a4a4e613fd18ffa103f))

## [1.7.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v1.6.0...rho-sdk-v1.7.0) (2026-07-22)


### Features

* **sessions:** add conversation tree navigation ([#474](https://github.com/matthewyjiang/rho/issues/474)) ([8abb138](https://github.com/matthewyjiang/rho/commit/8abb1387a0c96dcf3142166d27b4db108d1c5181))

## [1.6.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v1.5.0...rho-sdk-v1.6.0) (2026-07-21)


### Features

* **sdk:** execute independent tool calls concurrently ([#459](https://github.com/matthewyjiang/rho/issues/459)) ([0bb5a83](https://github.com/matthewyjiang/rho/commit/0bb5a830adc191d09ab40726577483c72cecf74f))


### Bug Fixes

* **skills:** enforce manual skill invocation ([#453](https://github.com/matthewyjiang/rho/issues/453)) ([4f6f043](https://github.com/matthewyjiang/rho/commit/4f6f043026622fc46a8d93e4ee8b743ccb2a36ea))

## [1.5.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v1.4.0...rho-sdk-v1.5.0) (2026-07-20)


### Features

* **providers:** add native Google Gemini support ([#430](https://github.com/matthewyjiang/rho/issues/430)) ([34ef307](https://github.com/matthewyjiang/rho/commit/34ef3076d08afb9b1261973318e2173a7d14a613))

## [1.4.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v1.3.0...rho-sdk-v1.4.0) (2026-07-20)


### Features

* **tui:** show detailed activity stages ([#403](https://github.com/matthewyjiang/rho/issues/403)) ([267a47b](https://github.com/matthewyjiang/rho/commit/267a47bd3894f7a6ed64c82d98920a2c2d585e91))


### Bug Fixes

* **kimi:** use provider-native K3 reasoning ([#402](https://github.com/matthewyjiang/rho/issues/402)) ([5453cdc](https://github.com/matthewyjiang/rho/commit/5453cdc5c78df2b11b3e5bbab4ea96c5fba635d9))
* **sdk:** retry retryable provider failures instead of failing the run ([#401](https://github.com/matthewyjiang/rho/issues/401)) ([b2867da](https://github.com/matthewyjiang/rho/commit/b2867da58eab9636c5e9691fe1de25e669a36dc3))

## [1.3.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v1.2.0...rho-sdk-v1.3.0) (2026-07-18)


### Features

* **tui:** render read file image previews ([#393](https://github.com/matthewyjiang/rho/issues/393)) ([52165ec](https://github.com/matthewyjiang/rho/commit/52165eccb9429cbfe80c6ec1390aa5e97be19df8))

## [1.2.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v1.1.0...rho-sdk-v1.2.0) (2026-07-17)


### Features

* **tui:** redesign questionnaire with tabbed question layout ([#369](https://github.com/matthewyjiang/rho/issues/369)) ([a90135a](https://github.com/matthewyjiang/rho/commit/a90135a494409cfc1c99ffd2226bee9075788d41))
* **usage:** add durable request ledger ([#381](https://github.com/matthewyjiang/rho/issues/381)) ([0502b99](https://github.com/matthewyjiang/rho/commit/0502b9987be74a8922f675ab941eadb23bc88b12))

## [1.1.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v1.0.2...rho-sdk-v1.1.0) (2026-07-16)


### Features

* **tui:** add retractable pending input ([#334](https://github.com/matthewyjiang/rho/issues/334)) ([5f293a2](https://github.com/matthewyjiang/rho/commit/5f293a2221e0dcd5457eccbc8675eed2463d878e))


### Bug Fixes

* **providers:** show bounded error diagnostics ([#344](https://github.com/matthewyjiang/rho/issues/344)) ([e3fc489](https://github.com/matthewyjiang/rho/commit/e3fc48984590d34e19238e157e2479fa3c9d0d20))

## [1.0.2](https://github.com/matthewyjiang/rho/compare/rho-sdk-v1.0.1...rho-sdk-v1.0.2) (2026-07-15)


### Performance Improvements

* reduce hot-path allocations and redundant I/O ([#280](https://github.com/matthewyjiang/rho/issues/280)) ([c18e582](https://github.com/matthewyjiang/rho/commit/c18e5823156254dccf59080864e775990c1b89cb))

## [1.0.1](https://github.com/matthewyjiang/rho/compare/rho-sdk-v1.0.0...rho-sdk-v1.0.1) (2026-07-15)


### Performance Improvements

* **sdk:** avoid duplicate history clone during compaction ([#276](https://github.com/matthewyjiang/rho/issues/276)) ([79e3926](https://github.com/matthewyjiang/rho/commit/79e3926f2de855860c3418baa67a3dc78aa20870))

## [1.0.0](https://github.com/matthewyjiang/rho/compare/rho-sdk-v0.1.0...rho-sdk-v1.0.0) (2026-07-15)


### Features

* **sdk:** add embeddable Rho runtime ([#262](https://github.com/matthewyjiang/rho/issues/262)) ([6fdac81](https://github.com/matthewyjiang/rho/commit/6fdac81b2a2d68331b72ecf768ad7631dada9d72))
