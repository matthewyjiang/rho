# Changelog

## [5.0.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v4.0.0...rho-providers-v5.0.0) (2027-01-02)


### ⚠ BREAKING CHANGES

* **providers:** read Anthropic from a file ([#3603](https://github.com/matthewyjiang/rho/issues/3603))
* **providers:** read Mistral and OpenCode from files ([#3600](https://github.com/matthewyjiang/rho/issues/3600))
* **providers:** read Kimi Code from a file ([#3572](https://github.com/matthewyjiang/rho/issues/3572))
* **providers:** share setup forms between first run and login ([#3524](https://github.com/matthewyjiang/rho/issues/3524))
* **providers:** read TypeSafe, OpenRouter and Moonshot AI from files ([#3566](https://github.com/matthewyjiang/rho/issues/3566))

### Features

* **extensions:** describe what a provider's file can say in Rust types ([#3598](https://github.com/matthewyjiang/rho/issues/3598)) ([f5b54cb](https://github.com/matthewyjiang/rho/commit/f5b54cb7fc0dd9e970e56dd88e28110ab19f63de))
* keep caches, logs and plugin state in state ([#3563](https://github.com/matthewyjiang/rho/issues/3563)) ([148e443](https://github.com/matthewyjiang/rho/commit/148e44321fa1005d582fc24ab3f1d8b1e3076378))
* **providers:** read /limits of Kimi Code in its file ([#3581](https://github.com/matthewyjiang/rho/issues/3581)) ([87db9c3](https://github.com/matthewyjiang/rho/commit/87db9c3a7ab958a469f49f04c4fa89220e19bc83))
* **providers:** read Anthropic from a file ([#3603](https://github.com/matthewyjiang/rho/issues/3603)) ([545d142](https://github.com/matthewyjiang/rho/commit/545d1429c85b19b5f68f276e7cb6b99a724b26d5))
* **providers:** read Kimi Code from a file ([#3572](https://github.com/matthewyjiang/rho/issues/3572)) ([3eb63f5](https://github.com/matthewyjiang/rho/commit/3eb63f57dd1b57d59f122a81c09194613ad1eb46))
* **providers:** read Mistral and OpenCode from files ([#3600](https://github.com/matthewyjiang/rho/issues/3600)) ([b3ed741](https://github.com/matthewyjiang/rho/commit/b3ed741a0be964d0758dda6546523f43368e2503))
* **providers:** read Poolside, MiniMax and Qwen from files ([#3534](https://github.com/matthewyjiang/rho/issues/3534)) ([42dfc1c](https://github.com/matthewyjiang/rho/commit/42dfc1c853a9522ec926f300b61f00ce27d57981))
* **providers:** read TypeSafe, OpenRouter and Moonshot AI from files ([#3566](https://github.com/matthewyjiang/rho/issues/3566)) ([8103de9](https://github.com/matthewyjiang/rho/commit/8103de931f498e474a733e3bbb8db7d94a843c72))
* **providers:** share setup forms between first run and login ([#3524](https://github.com/matthewyjiang/rho/issues/3524)) ([9475bfa](https://github.com/matthewyjiang/rho/commit/9475bfa3f0089244cc0de143f16d0b30d6a01244))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.17.0 to 6.17.1
    * rho-script bumped from 0.0.0 to 0.1.0

## [4.0.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.24.2...rho-providers-v4.0.0) (2027-01-02)


### ⚠ BREAKING CHANGES

* **providers:** keep provider ids and wiring private ([#3500](https://github.com/matthewyjiang/rho/issues/3500))

### Features

* **extensions:** ask or stop before a shell command runs ([#3520](https://github.com/matthewyjiang/rho/issues/3520)) ([1fc1d13](https://github.com/matthewyjiang/rho/commit/1fc1d13d6052841af2cc1c9f41dffcf2b211b6a5))
* **extensions:** let an extension ask or stop before a shell command runs ([1fc1d13](https://github.com/matthewyjiang/rho/commit/1fc1d13d6052841af2cc1c9f41dffcf2b211b6a5))
* work on a home Rho 4.0 tidied ([#3547](https://github.com/matthewyjiang/rho/issues/3547)) ([b1606a2](https://github.com/matthewyjiang/rho/commit/b1606a27ec46f8429a079cd4b82377114e2d44a3))


### Bug Fixes

* **auth:** keep a browser sign-in waiting past stray requests ([#3551](https://github.com/matthewyjiang/rho/issues/3551)) ([2a1c386](https://github.com/matthewyjiang/rho/commit/2a1c3864e2b08df64a997030b3586fa896720aea))
* **kimi:** keep a working sign-in when an early renewal fails ([#3540](https://github.com/matthewyjiang/rho/issues/3540)) ([d27621e](https://github.com/matthewyjiang/rho/commit/d27621eaf980c9cd779d3fb39e558f3438865d4b))


### Code Refactoring

* **providers:** keep provider ids and wiring private ([#3500](https://github.com/matthewyjiang/rho/issues/3500)) ([0a0a960](https://github.com/matthewyjiang/rho/commit/0a0a960ce6f5f70a2228651c21a36daca8b64eab))

## [3.24.2](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.24.1...rho-providers-v3.24.2) (2027-01-01)


### Bug Fixes

* **providers:** reject streamed replies that end before completion ([#3489](https://github.com/matthewyjiang/rho/issues/3489)) ([81d0d65](https://github.com/matthewyjiang/rho/commit/81d0d6515a573a732d567b7b65b1e3db9c82d3cd))
* **providers:** stop retrying insufficient quota errors ([#3494](https://github.com/matthewyjiang/rho/issues/3494)) ([e92cc6b](https://github.com/matthewyjiang/rho/commit/e92cc6b11c94147b93663d1eddb46827fa08287f))
* **sessions:** hold late results after a refusal or failed turn ([#3488](https://github.com/matthewyjiang/rho/issues/3488)) ([4e353a3](https://github.com/matthewyjiang/rho/commit/4e353a30a8b6bed6fbb32bf53eb257b10a78fdf2))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.15.0 to 6.16.0

## [3.24.1](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.24.0...rho-providers-v3.24.1) (2027-01-01)


### Bug Fixes

* **models:** only select a discovered model after sign-in ([#3473](https://github.com/matthewyjiang/rho/issues/3473)) ([f4d67d8](https://github.com/matthewyjiang/rho/commit/f4d67d8292df04d35c210c0b24f902c787933ec4))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.14.0 to 6.15.0

## [3.24.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.23.3...rho-providers-v3.24.0) (2027-01-01)


### Features

* **daemon:** switch a session to claude code when its model is out of usage ([#3442](https://github.com/matthewyjiang/rho/issues/3442)) ([8a08b01](https://github.com/matthewyjiang/rho/commit/8a08b01686704bf8bb61a958cf2df3b17619e6ef))

## [3.23.3](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.23.2...rho-providers-v3.23.3) (2026-12-31)


### Bug Fixes

* **limits:** load Antigravity's unused limits and price proxied models ([#3428](https://github.com/matthewyjiang/rho/issues/3428)) ([4ebaa8f](https://github.com/matthewyjiang/rho/commit/4ebaa8f0fd2409a0874bcb8399f23d36e854d937))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.13.1 to 6.14.0

## [3.23.2](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.23.1...rho-providers-v3.23.2) (2026-12-31)


### Bug Fixes

* **providers:** keep the system prompt in the cache on newer GPT models ([#3415](https://github.com/matthewyjiang/rho/issues/3415)) ([7332063](https://github.com/matthewyjiang/rho/commit/733206322204f60200760cc21e877b1b9d643b33))

## [3.23.1](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.23.0...rho-providers-v3.23.1) (2026-12-28)


### Bug Fixes

* **providers:** say in any client how an AWS login or region went wrong ([#3058](https://github.com/matthewyjiang/rho/issues/3058)) ([b60b3e1](https://github.com/matthewyjiang/rho/commit/b60b3e107524d72efd0f59ae12198573d7d2e241))


### Performance Improvements

* **credentials:** set the mode of the file store only when it differs ([#3270](https://github.com/matthewyjiang/rho/issues/3270)) ([a17eaff](https://github.com/matthewyjiang/rho/commit/a17eafff0af45b66f32d321b600086397fa9dec3))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.13.0 to 6.13.1

## [3.23.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.22.1...rho-providers-v3.23.0) (2026-12-27)


### Features

* **sdk:** add `HostInputRefusal::Unattended`, for a question nobody is there to answer ([8ed73ad](https://github.com/matthewyjiang/rho/commit/8ed73ad3d2cff66331b9f2352690fb8396b52039))


### Bug Fixes

* **bot:** finish channel work in Auto when nobody is there ([#3175](https://github.com/matthewyjiang/rho/issues/3175)) ([8ed73ad](https://github.com/matthewyjiang/rho/commit/8ed73ad3d2cff66331b9f2352690fb8396b52039))
* **tui:** never send a steer again that the turn may have read ([#3211](https://github.com/matthewyjiang/rho/issues/3211)) ([56babff](https://github.com/matthewyjiang/rho/commit/56babffe39962ac445e054cf28fb9973986b033b))

## [3.22.1](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.22.0...rho-providers-v3.22.1) (2026-12-26)


### Bug Fixes

* **auth:** keep overlapping processes from spending a sign-in twice ([#3119](https://github.com/matthewyjiang/rho/issues/3119)) ([a99d5ce](https://github.com/matthewyjiang/rho/commit/a99d5ce707f75e45f8cb15dfdba31dc94664a151))
* **auth:** keep sign-ins when renewals overlap or a turn stops ([#3103](https://github.com/matthewyjiang/rho/issues/3103)) ([4b920c9](https://github.com/matthewyjiang/rho/commit/4b920c9e39573c953a4f81a410571bf33b5ea37a))
* **auth:** save pending sign-in renewals before shutdown ([#3113](https://github.com/matthewyjiang/rho/issues/3113)) ([2a0101d](https://github.com/matthewyjiang/rho/commit/2a0101d7d9361903baa4a09d959a4fad656a2b78))
* **auth:** stop waiting after 30 seconds without cancelling sign-in renewal ([#3107](https://github.com/matthewyjiang/rho/issues/3107)) ([45e4908](https://github.com/matthewyjiang/rho/commit/45e49080063d402b422e13a22fe6ec70e9557bcb))
* **ui:** refuse obscured fields on live surfaces ([#3088](https://github.com/matthewyjiang/rho/issues/3088)) ([c4f6fde](https://github.com/matthewyjiang/rho/commit/c4f6fdeae4f9d446cc3066496bd8204cd2a6a1dd))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.11.0 to 6.12.0

## [3.22.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.21.0...rho-providers-v3.22.0) (2026-12-25)


### Features

* **auth:** use a signed-in subscription before an API key ([#3029](https://github.com/matthewyjiang/rho/issues/3029)) ([f3850b8](https://github.com/matthewyjiang/rho/commit/f3850b84911d242264b7b44df6d248d9c25b4a98))
* **bot:** keep a bot to talk to in Rho and on Discord ([#3070](https://github.com/matthewyjiang/rho/issues/3070)) ([4a6d651](https://github.com/matthewyjiang/rho/commit/4a6d651b68ccbb5e97c3a0a2b13a151a7bb6e2a2))
* **providers:** add an opt-in AWS Bedrock provider for Claude models ([#2793](https://github.com/matthewyjiang/rho/issues/2793)) ([feeb242](https://github.com/matthewyjiang/rho/commit/feeb242aa5fd396217f7742de5aaba2d9dcddf5c))

## [3.21.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.20.0...rho-providers-v3.21.0) (2026-12-25)


### Features

* **daemon:** listen on the network itself, from a private record ([#2893](https://github.com/matthewyjiang/rho/issues/2893)) ([2005fa5](https://github.com/matthewyjiang/rho/commit/2005fa5592a0aa86e2e6f266f283650ca38ddab0))
* **tui:** make A2UI forms easier to read and navigate ([#2866](https://github.com/matthewyjiang/rho/issues/2866)) ([32e8503](https://github.com/matthewyjiang/rho/commit/32e8503f58ffc7b8c29ee2684c802a5122e682ed))
* **tui:** show how a turn ended only when it was cut short ([#2936](https://github.com/matthewyjiang/rho/issues/2936)) ([01bade4](https://github.com/matthewyjiang/rho/commit/01bade477de0a3c3103001f1fc9161bb558cebfa))
* **tui:** show the suggested next message in the empty message box ([#2928](https://github.com/matthewyjiang/rho/issues/2928)) ([99e06f6](https://github.com/matthewyjiang/rho/commit/99e06f6535c3ca3fda3d27cbfb4cac35476951a8))


### Bug Fixes

* **auth:** name the place of a damaged sign-in instead of the parser's message ([#2926](https://github.com/matthewyjiang/rho/issues/2926)) ([011c2b3](https://github.com/matthewyjiang/rho/commit/011c2b3388c10f2c03c391b511d5c4f304ef6da0))

## [3.20.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.19.0...rho-providers-v3.20.0) (2026-12-24)


### Features

* **providers:** let a custom host take its credential from a command ([#2792](https://github.com/matthewyjiang/rho/issues/2792)) ([f080f2b](https://github.com/matthewyjiang/rho/commit/f080f2b4c77db5da6d2b009f9dbbf30ca13e67f3))
* **ui:** expand details in place and keep answers on the right item ([#2808](https://github.com/matthewyjiang/rho/issues/2808)) ([52428f0](https://github.com/matthewyjiang/rho/commit/52428f0d0f25e39c1579b60cdd7f051014996b9a))


### Bug Fixes

* **daemon:** tell clients how long a retry really waits ([#2838](https://github.com/matthewyjiang/rho/issues/2838)) ([853f1de](https://github.com/matthewyjiang/rho/commit/853f1de22f3b531584a50bdd7f744694ecc33f1d))
* **forge:** keep a hanging adapter from holding up the pull request list ([#2858](https://github.com/matthewyjiang/rho/issues/2858)) ([c4be72a](https://github.com/matthewyjiang/rho/commit/c4be72a6acdc71bf02d0593b51822562555f98c7))
* **providers:** say when a content filter stopped the answer ([#2841](https://github.com/matthewyjiang/rho/issues/2841)) ([d5be836](https://github.com/matthewyjiang/rho/commit/d5be8367d246e6c7ccd56a5e31e8b98dfc21e1cc))
* **sdk:** keep a steer the model took when its response fails ([#2837](https://github.com/matthewyjiang/rho/issues/2837)) ([50da5c5](https://github.com/matthewyjiang/rho/commit/50da5c50d6a5d260d06daeec3eca399d4abcf53b))
* **tui:** send the next message after an answer and an abort ([#2855](https://github.com/matthewyjiang/rho/issues/2855)) ([fc6c564](https://github.com/matthewyjiang/rho/commit/fc6c564ee4018626938401566886498346cd0620))


### Performance Improvements

* **providers:** build model requests without copying the conversation ([#2819](https://github.com/matthewyjiang/rho/issues/2819)) ([cc74a15](https://github.com/matthewyjiang/rho/commit/cc74a1561abfa7f94faf4a4c2356a14e6ffefc09))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.10.0 to 6.10.1

## [3.19.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.18.2...rho-providers-v3.19.0) (2026-12-24)


### Features

* **agents:** run Kiro as a preview runtime ([#2641](https://github.com/matthewyjiang/rho/issues/2641)) ([d6285f7](https://github.com/matthewyjiang/rho/commit/d6285f704ec7ceb2c30b1cec997b932ce33b7a4e))
* **sdk:** report a compaction's whole context so the meter reads right ([#2737](https://github.com/matthewyjiang/rho/issues/2737)) ([2780cd5](https://github.com/matthewyjiang/rho/commit/2780cd542b3b930ee87679f0739998d9a1435041))
* **tui:** say how a turn ended and when a retry comes ([#2765](https://github.com/matthewyjiang/rho/issues/2765)) ([90a0a67](https://github.com/matthewyjiang/rho/commit/90a0a673786a919074efbf0ffa79643ccf11f410))


### Bug Fixes

* **codemode:** keep scripts running past a failed call and keep their images ([#2736](https://github.com/matthewyjiang/rho/issues/2736)) ([6d7a587](https://github.com/matthewyjiang/rho/commit/6d7a5874296176a89da74f612f70b802d3374fbd))
* **credentials:** replace secrets.json on windows while it is open ([#2752](https://github.com/matthewyjiang/rho/issues/2752)) ([feff859](https://github.com/matthewyjiang/rho/commit/feff859b2191e88a97b8e63537254a4f0cea8d7b)), refs [#2739](https://github.com/matthewyjiang/rho/issues/2739)
* **daemon:** a report to a starter is no longer replaced by a later message ([#2759](https://github.com/matthewyjiang/rho/issues/2759)) ([c2a2ece](https://github.com/matthewyjiang/rho/commit/c2a2ece7b9db5c83863e5e84ade9ee080f62a556))

## [3.18.2](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.18.1...rho-providers-v3.18.2) (2026-12-23)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.9.0 to 6.9.1

## [3.18.1](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.18.0...rho-providers-v3.18.1) (2026-12-23)


### Bug Fixes

* **tls:** open sessions on a machine without CA certificates ([#2666](https://github.com/matthewyjiang/rho/issues/2666)) ([f016cdb](https://github.com/matthewyjiang/rho/commit/f016cdb478c3aec1f5bbe46d161595229f3c40ee))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.8.0 to 6.9.0

## [3.18.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.17.0...rho-providers-v3.18.0) (2026-12-22)


### Features

* wait out provider outages with a configurable retry limit ([#2637](https://github.com/matthewyjiang/rho/issues/2637)) ([992a09f](https://github.com/matthewyjiang/rho/commit/992a09fe21ddf3a2102176a6c28c2557f9715f5e))

## [3.17.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.16.0...rho-providers-v3.17.0) (2026-12-17)


### Features

* **daemon:** let direct frontends read aggregate usage history ([#2571](https://github.com/matthewyjiang/rho/issues/2571)) ([e21e482](https://github.com/matthewyjiang/rho/commit/e21e482513f34a9f41cb1a817f23b299d7dc8050))

## [3.16.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.15.0...rho-providers-v3.16.0) (2026-12-14)


### Features

* **daemon:** let frontends configure CLIProxyAPI inference on the selected machine ([#2562](https://github.com/matthewyjiang/rho/issues/2562)) ([232ece3](https://github.com/matthewyjiang/rho/commit/232ece371bd8b73f2811db4e70810db6f066f736))
* **lead:** hand back recoverable blockers without a public reply ([#2559](https://github.com/matthewyjiang/rho/issues/2559)) ([5b90fdb](https://github.com/matthewyjiang/rho/commit/5b90fdb43ff12289e22706b2cadffb6e8e6e2504))
* **providers:** resolve metadata for account-routed CLIProxyAPI models ([#2558](https://github.com/matthewyjiang/rho/issues/2558)) ([6b4692f](https://github.com/matthewyjiang/rho/commit/6b4692fde3c5a785ff43c174fd63339284ce85cf))

## [3.15.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.14.0...rho-providers-v3.15.0) (2026-12-13)


### Features

* **protocol:** read provider limits through the daemon ([#2542](https://github.com/matthewyjiang/rho/issues/2542)) ([d52fd56](https://github.com/matthewyjiang/rho/commit/d52fd564a7ff3031ad8914267b0dd5f0a85a490a))
* **providers:** add an opt-in CLIProxyAPI profile ([#2539](https://github.com/matthewyjiang/rho/issues/2539)) ([9aa592b](https://github.com/matthewyjiang/rho/commit/9aa592beb8bc5786ca8d604c40b81f5565646216))
* **providers:** resolve CLIProxyAPI model metadata automatically ([#2540](https://github.com/matthewyjiang/rho/issues/2540)) ([419d4bb](https://github.com/matthewyjiang/rho/commit/419d4bb7aeb45899c170824dec6c9511bbea2b7a))


### Bug Fixes

* **tui:** let Esc cancel provider login before the first prompt ([#2535](https://github.com/matthewyjiang/rho/issues/2535)) ([30044e5](https://github.com/matthewyjiang/rho/commit/30044e52ab82f8dc8e1f49fafd7124b2f12e30f8))

## [3.14.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.13.0...rho-providers-v3.14.0) (2026-12-12)


### Features

* **providers:** support persistent reasoning for up to 24 hours on GPT-6.3 Astra ([#2518](https://github.com/matthewyjiang/rho/issues/2518)) ([6096b5d](https://github.com/matthewyjiang/rho/commit/6096b5d1c9b6cf3d8ea755ce20832a3199185949))

## [3.13.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.12.0...rho-providers-v3.13.0) (2026-12-11)


### Features

* **providers:** add gpt-6.3-astra ([#2511](https://github.com/matthewyjiang/rho/issues/2511)) ([ece3ada](https://github.com/matthewyjiang/rho/commit/ece3ada6805e8b8fee8fd00cd44a2ace6c611a39))

## [3.12.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.11.0...rho-providers-v3.12.0) (2026-12-10)


### Features

* **devin:** run sessions on Devin Cloud over ACP v2 ([#2439](https://github.com/matthewyjiang/rho/issues/2439)) ([e6619d2](https://github.com/matthewyjiang/rho/commit/e6619d28e0b2b4f35bee7be61e168f62f5cd467f))

## [3.11.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.10.0...rho-providers-v3.11.0) (2026-12-09)


### Features

* **daemon:** no turn starts on history its model can't read ([#2403](https://github.com/matthewyjiang/rho/issues/2403)) ([2cfe404](https://github.com/matthewyjiang/rho/commit/2cfe404c6719f0565f68d615163db201d8852950))
* **tui:** handoff card, /handoff ([#2409](https://github.com/matthewyjiang/rho/issues/2409)) ([9f1a9ce](https://github.com/matthewyjiang/rho/commit/9f1a9cefec2341a2513412f8625268c73a7991d2))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.4.0 to 6.5.0

## [3.10.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.9.0...rho-providers-v3.10.0) (2026-12-07)


### Features

* **codemode:** keep rarely used tools behind codemode so searches never break the prompt cache ([#2362](https://github.com/matthewyjiang/rho/issues/2362)) ([e3a9f9f](https://github.com/matthewyjiang/rho/commit/e3a9f9f62706cd50b5915e92d97a8280c38c03f9))

## [3.9.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.8.0...rho-providers-v3.9.0) (2026-12-06)


### Features

* **daemon:** mark messages other sessions and rho send ([#2345](https://github.com/matthewyjiang/rho/issues/2345)) ([d9fe6a6](https://github.com/matthewyjiang/rho/commit/d9fe6a6cf6752073df37ee4d2a40721d3d5dd9ea))

## [3.8.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.7.0...rho-providers-v3.8.0) (2026-12-05)


### Features

* **daemon:** pass a question its holder leaves unanswered up to the session it reports to ([#2332](https://github.com/matthewyjiang/rho/issues/2332)) ([a3c5425](https://github.com/matthewyjiang/rho/commit/a3c5425062c0ae96201b4c6085a7153ad7f7e842))
* **daemon:** report a reporting session's work to its starter ([#2329](https://github.com/matthewyjiang/rho/issues/2329)) ([7ae6041](https://github.com/matthewyjiang/rho/commit/7ae60417b47cd60f18ce585d5890e95c8cad69e4))

## [3.7.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.6.0...rho-providers-v3.7.0) (2026-12-04)


### Features

* **daemon:** steer a running turn with pasted images and files ([#2271](https://github.com/matthewyjiang/rho/issues/2271)) ([4871731](https://github.com/matthewyjiang/rho/commit/48717316801c97ea027617b39c9d109b5236ee23))


### Bug Fixes

* **credentials:** never prompt to unlock the OS keyring on reads ([#2255](https://github.com/matthewyjiang/rho/issues/2255)) ([c872281](https://github.com/matthewyjiang/rho/commit/c872281036e2bd45d624ed4d44a6a81cb57391c1))
* **credentials:** read a secret another process replaces mid-read as the new one ([#2269](https://github.com/matthewyjiang/rho/issues/2269)) ([562ef07](https://github.com/matthewyjiang/rho/commit/562ef07ae30fe3fc5c6b17de239d4db523da8e9d))
* **daemon:** title started sessions and subagents by their prompt's plain first line ([#2270](https://github.com/matthewyjiang/rho/issues/2270)) ([2e7ab47](https://github.com/matthewyjiang/rho/commit/2e7ab47522eb52e328c5b161787fa9f8b29bf309))

## [3.6.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.5.0...rho-providers-v3.6.0) (2026-12-03)


### Features

* **agent:** follow up a finished subagent ([#2137](https://github.com/matthewyjiang/rho/issues/2137)) ([76042b7](https://github.com/matthewyjiang/rho/commit/76042b7730c01aafa2f7ff60cc08b345cfdad43a))
* **agent:** run a subagent in its own worktree ([#2134](https://github.com/matthewyjiang/rho/issues/2134)) ([704f6cd](https://github.com/matthewyjiang/rho/commit/704f6cd826206e8ff2464ac94e0853691ae8debf))
* **daemon:** list the providers a setup screen offers with rho/provider/list ([#2212](https://github.com/matthewyjiang/rho/issues/2212)) ([551ffb0](https://github.com/matthewyjiang/rho/commit/551ffb0b4be5532efd5a73c169ffa843b9aa5641))
* **protocol:** add the wire shapes for setting up a machine with no conversation model ([#2210](https://github.com/matthewyjiang/rho/issues/2210)) ([647ebf9](https://github.com/matthewyjiang/rho/commit/647ebf934675fee02566dc6e7b52014a8ffcbc8f))
* **protocol:** open daemon sessions by runtime and type what each engine can't do ([#2158](https://github.com/matthewyjiang/rho/issues/2158)) ([265a3ce](https://github.com/matthewyjiang/rho/commit/265a3ce67167985df091fccf7056199dfff706b0))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.3.0 to 6.4.0

## [3.5.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.4.0...rho-providers-v3.5.0) (2026-12-01)


### Features

* **mcp:** let the agent ask the user for an MCP server's secret ([#2107](https://github.com/matthewyjiang/rho/issues/2107)) ([d40e3bf](https://github.com/matthewyjiang/rho/commit/d40e3bf95d52e7d54de18a17b1e554677aab0359))

## [3.4.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.3.1...rho-providers-v3.4.0) (2026-11-29)


### Features

* **questionnaire:** let the model choose forms that expire with its own fallback answers ([#2086](https://github.com/matthewyjiang/rho/issues/2086)) ([40c3ab6](https://github.com/matthewyjiang/rho/commit/40c3ab6e1d1bf67a9772520deac1d63c7f3dceae))
* **tui:** give sessions tool calls their own cards ([#2091](https://github.com/matthewyjiang/rho/issues/2091)) ([c8dee75](https://github.com/matthewyjiang/rho/commit/c8dee7533d3276b0d03e5f73bcc23226a74b629e))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.2.0 to 6.3.0

## [3.3.1](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.3.0...rho-providers-v3.3.1) (2026-11-27)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.1.0 to 6.2.0

## [3.3.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.2.0...rho-providers-v3.3.0) (2026-11-25)


### Features

* **daemon:** fork a saved session into a supervised side session ([#2017](https://github.com/matthewyjiang/rho/issues/2017)) ([166fa2b](https://github.com/matthewyjiang/rho/commit/166fa2bcf0899bd7f9626ef2cecff63123de32cb))
* **titles:** name sessions seconds into the first turn, from images and files too ([#2015](https://github.com/matthewyjiang/rho/issues/2015)) ([ac61f78](https://github.com/matthewyjiang/rho/commit/ac61f78aba50ea70f898ae0c3f3f4ba72faf35c4))
* **tui:** run /side in a daemon fork of the session ([#2019](https://github.com/matthewyjiang/rho/issues/2019)) ([0243687](https://github.com/matthewyjiang/rho/commit/024368762e12e5dcdef6f9dc1e51f1fddf4a5afd))


### Bug Fixes

* **providers:** stop sending fields strict chat hosts reject ([#2031](https://github.com/matthewyjiang/rho/issues/2031)) ([394e0df](https://github.com/matthewyjiang/rho/commit/394e0df2cdfa86a20ecd33cb3ca13ed9e51d73ec))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.0.1 to 6.1.0

## [3.2.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.1.0...rho-providers-v3.2.0) (2026-11-18)


### Features

* **codex:** add gpt-6.2-astra and gpt-6.2-sol, drop retired gpt-5.5 ([#1987](https://github.com/matthewyjiang/rho/issues/1987)) ([b6a50b8](https://github.com/matthewyjiang/rho/commit/b6a50b8c6e45de4d669db15f4d6655a7ae8d1651))

## [3.1.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.0.2...rho-providers-v3.1.0) (2026-11-16)


### Features

* **tui:** draw ui surfaces in the terminal and operate them from the keyboard ([#1979](https://github.com/matthewyjiang/rho/issues/1979)) ([93d243f](https://github.com/matthewyjiang/rho/commit/93d243f7ec4d8ddc221a3af25b510899d943a87c))


### Bug Fixes

* **providers:** stop interrupted turns from getting later Claude requests refused ([#1981](https://github.com/matthewyjiang/rho/issues/1981)) ([5b1435d](https://github.com/matthewyjiang/rho/commit/5b1435def36f11cd8dcb057bd64e544068aed3b4))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.0.0 to 6.0.1

## [3.0.2](https://github.com/matthewyjiang/rho/compare/rho-providers-v3.0.1...rho-providers-v3.0.2) (2026-11-14)


### Bug Fixes

* **tui:** show an aliased current model once in daemon model pickers ([#1957](https://github.com/matthewyjiang/rho/issues/1957)) ([78ff2d8](https://github.com/matthewyjiang/rho/commit/78ff2d81cee03cdf7b61bf5930d2760701121ddd))

## [3.0.1](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.27.0...rho-providers-v3.0.1) (2026-11-13)


### ⚠ BREAKING CHANGES

* **sdk:** Message::User, Message::Assistant and Message::BoundaryInput hold Arc<[ContentBlock]> instead of Vec<ContentBlock>; Message::ToolResult holds Arc<ToolResult>; Message::EnrichedAssistant and Message::AbortedAssistant hold Arc instead of Box. Build them with `.into()` and change a shared payload with Arc::make_mut.
* **tui:** `RHO_TUI_DAEMON=0` no longer keeps a session in the TUI's own process; rho ignores the variable. MCP `sampling/createMessage`, which only the in-process session answered, is no longer answered.
* **sdk:** Message gains CompactionSummary, ModelContext, BoundaryInput, and ReasoningShift variants rendered through Message::wire(); ToolCall.execution replaces async marker blocks; ModelEvent gains ToolCallAccepted, Stopped, and ProviderContext with a ReplayScope; ProviderContextBlock.replay replaces the hard-coded Codex replay exception; the session snapshot schema is now 3. Saved 5.x history loads as typed entries.
* **sdk:** ToolResult carries status: ToolResultStatus and images instead of ok: bool; the tool image supplement message API is removed; ToolCompletion::Completed replaces Success and CompletedFailure; RunEvent::ToolStarted carries execution and replaces ToolDetached; ToolProgress uses new/with_metadata with getters. Saved 2.x sessions still load.
* **sdk:** ModelProvider has one send_turn_stream(request, ProviderTurnContext) and native_compact takes ModelRequestOptions; provider_steering_channel returns ProviderSteeringSender; StepStarted carries context_estimate; SteeringRetraction gains Delivered; InvalidConfiguration, Persistence, and Interrupted errors are struct variants with an optional source; host input and tool host builders use with_* setters and unsuffixed getters; AfterToolUsePayload carries capability and process.
* **sdk:** QuestionKind, DefaultSelection, HostInputSource, CompactorCancellationMode, HookSessionFailureKind, and ScriptedToolOutcome are now #[non_exhaustive]; exhaustive matches outside rho-sdk need a wildcard arm. Decision adapters should reject unknown question kinds with InvalidRequest::UnsupportedQuestionKind.
* **tools:** the hashline edit format and its `edit` tool are gone; `edit_tool = "hashline"` (global or per custom provider) now loads as `str_replace` with a migration warning. rho-agent-tools drops `EditFormat::Hashline`, the `hashline` module, `FileViewPolicy`/`FileViewStyle`, the public `rtk` module, the `Bash::new`/`PowerShell::new` RTK argument, and the `ToolCard` match_* fields, which move into the new `ToolBody::Search` variant alongside a new `ToolBody::Code` variant.
* **providers:** rho-providers removes run_codex_oauth_flow, run_xai_oauth_flow, run_openrouter_oauth_flow, the OAuth and Ollama device Browser error variants, start_ollama_device_login's open_browser argument, InteractiveUserAction, InteractiveLogin::user_action, accept_unconfirmed_login and the image_input lookup; start_interactive_login now takes BrowserAvailability (replacing start_interactive_login_with_availability), InteractiveLoginCompletion::Unconfirmed carries an UnconfirmedAuthentication handle to accept, and ModelMetadata gains image_input and reasoning_control. ModelMetadata, ProviderId, ProviderRuntime, ModelSelectionError, CatalogSdkAdapter and the new ReasoningControl are #[non_exhaustive], so downstream code must build ModelMetadata from Default and keep wildcard match arms.

### Features

* **context:** timestamp user messages and assistant text sent to the model ([#1903](https://github.com/matthewyjiang/rho/issues/1903)) ([39a30ad](https://github.com/matthewyjiang/rho/commit/39a30ad2719f4882988b353a6100bf0f04904a34))
* **daemon:** keep a session's prompt cache warm from the daemon ([#1878](https://github.com/matthewyjiang/rho/issues/1878)) ([79a6949](https://github.com/matthewyjiang/rho/commit/79a694966933646ab6d3010d855e9eda5f9381bd))
* **daemon:** keep the daemon in step with rho update and rho uninstall ([#1912](https://github.com/matthewyjiang/rho/issues/1912)) ([656b3f3](https://github.com/matthewyjiang/rho/commit/656b3f3b51b189d6ec7211774e8c0a8e0b42f0b9))
* **daemon:** log in through the daemon and relay prompts to the client ([#1743](https://github.com/matthewyjiang/rho/issues/1743)) ([f158118](https://github.com/matthewyjiang/rho/commit/f15811877996ef7251a7afa754028677226d9d70))
* **daemon:** report the daemon's credential store and let clients choose it ([#1766](https://github.com/matthewyjiang/rho/issues/1766)) ([b9b0486](https://github.com/matthewyjiang/rho/commit/b9b0486556c39065f25d394976987263a82c72e0))
* **daemon:** run a session's commands with its client's environment ([#1733](https://github.com/matthewyjiang/rho/issues/1733)) ([0833ae2](https://github.com/matthewyjiang/rho/commit/0833ae2a9b11bf3979fb1cbbee47668c3090ed46))
* **daemon:** run a session's MCP servers, hooks, and OpenAPI sources with its client's environment ([#1734](https://github.com/matthewyjiang/rho/issues/1734)) ([20bf354](https://github.com/matthewyjiang/rho/commit/20bf354e3ef7ed09ef18f85ab0d328bc197f784c))
* **daemon:** show cost and tool calls while a response streams ([#1809](https://github.com/matthewyjiang/rho/issues/1809)) ([b15909e](https://github.com/matthewyjiang/rho/commit/b15909ed44039d95b9f7ea94493fe42dd112ca84))
* **daemon:** take a subagent's question whether or not a turn runs ([#1838](https://github.com/matthewyjiang/rho/issues/1838)) ([abb432c](https://github.com/matthewyjiang/rho/commit/abb432c89cd835401344f879ee0f70cecc4dc115))
* drop computer use ([#1738](https://github.com/matthewyjiang/rho/issues/1738)) ([4ba3648](https://github.com/matthewyjiang/rho/commit/4ba36487c5d5c2ef3b37a89f212f8ce1e7effe35))
* **mcp:** add authenticated HTTP access and service examples ([#1764](https://github.com/matthewyjiang/rho/issues/1764)) ([54817ee](https://github.com/matthewyjiang/rho/commit/54817ee3e5216a5ae36929f99ea4704d1956df08))
* **providers:** add Mistral AI, with one picker row per model across aliased ids ([#1742](https://github.com/matthewyjiang/rho/issues/1742)) ([ec15d36](https://github.com/matthewyjiang/rho/commit/ec15d36ec68ff07774de3edfb9bcc4134ea7db6c))
* **tui:** add directories, read context and hooks reports, and refresh models on the daemon ([#1798](https://github.com/matthewyjiang/rho/issues/1798)) ([679e0cf](https://github.com/matthewyjiang/rho/commit/679e0cfccede134dd20004b04c335e0ced50d369))
* **tui:** change settings and the advisor through the daemon ([#1774](https://github.com/matthewyjiang/rho/issues/1774)) ([b300283](https://github.com/matthewyjiang/rho/commit/b3002834ecbc166a01bd78e2eded3c9016201420))
* **tui:** delete the in-process TUI ([#1904](https://github.com/matthewyjiang/rho/issues/1904)) ([933854d](https://github.com/matthewyjiang/rho/commit/933854d5d01916818312d8d9478ee33bedd296f9))
* **tui:** end a daemon turn while its subagents run and deliver their results when idle ([#1836](https://github.com/matthewyjiang/rho/issues/1836)) ([3134b0d](https://github.com/matthewyjiang/rho/commit/3134b0db9ac5769c0e375fef964d9a067b003f57))
* **tui:** make the daemon-backed TUI the default on Linux and macOS ([#1890](https://github.com/matthewyjiang/rho/issues/1890)) ([f27fe2b](https://github.com/matthewyjiang/rho/commit/f27fe2b28b4819835a710107313f6127b9082a8c))
* **tui:** name models by their catalog display name in TUI chrome ([#1832](https://github.com/matthewyjiang/rho/issues/1832)) ([6fbc42c](https://github.com/matthewyjiang/rho/commit/6fbc42cfc33a2b532e8341efa122e13576b52a00))
* **tui:** reattach a lagged daemon session, and offer to resume a new one on exit ([#1761](https://github.com/matthewyjiang/rho/issues/1761)) ([7494490](https://github.com/matthewyjiang/rho/commit/7494490fc4243b05c0af5aa413ae33658d2c3d93))
* **tui:** show provider retries, hosted searches and diagnostics on a daemon session ([#1829](https://github.com/matthewyjiang/rho/issues/1829)) ([6c21ce7](https://github.com/matthewyjiang/rho/commit/6c21ce72e4f89f43b9e0e44d9b475350fa1c4a57))


### Bug Fixes

* **compaction:** collect follow-up metrics in daemon sessions ([#1914](https://github.com/matthewyjiang/rho/issues/1914)) ([8c5d9a9](https://github.com/matthewyjiang/rho/commit/8c5d9a950c776edd09e02234899da69595f67961))
* **context:** stamp user messages with only their own send time ([#1906](https://github.com/matthewyjiang/rho/issues/1906)) ([bf3af5b](https://github.com/matthewyjiang/rho/commit/bf3af5b787bcd5753479e655303eaeb4d9c55645)), closes [#1903](https://github.com/matthewyjiang/rho/issues/1903)
* **daemon:** end an unreachable provider's turn with one clear error ([#1913](https://github.com/matthewyjiang/rho/issues/1913)) ([5a2f4c7](https://github.com/matthewyjiang/rho/commit/5a2f4c7503b79fece7646a8f3d29b7e10d801bbf))
* **daemon:** give each session its own client's credentials ([#1787](https://github.com/matthewyjiang/rho/issues/1787)) ([517312a](https://github.com/matthewyjiang/rho/commit/517312ac71c9571c8e9ae61afe718191e1ef0dd8)), closes [#1779](https://github.com/matthewyjiang/rho/issues/1779)
* **daemon:** keep each client's Ollama device key in its own directory ([#1800](https://github.com/matthewyjiang/rho/issues/1800)) ([ac7f33e](https://github.com/matthewyjiang/rho/commit/ac7f33e14a713f6415636afcb6393a444fbac2a3)), closes [#1789](https://github.com/matthewyjiang/rho/issues/1789)
* **tui:** dismiss only a subagent's question on Esc while the parent turn runs ([#1860](https://github.com/matthewyjiang/rho/issues/1860)) ([7daaefc](https://github.com/matthewyjiang/rho/commit/7daaefc30b286831a360280accd3e3053216f2ee))
* **tui:** start a daemon session signed out when its saved model has no login ([#1835](https://github.com/matthewyjiang/rho/issues/1835)) ([71db3f0](https://github.com/matthewyjiang/rho/commit/71db3f078ae0f3e8b0ae5d18f15b57876ba54d11))


### Performance Improvements

* **sdk:** share message content between copies of a history ([#1934](https://github.com/matthewyjiang/rho/issues/1934)) ([b80ba7c](https://github.com/matthewyjiang/rho/commit/b80ba7c3d42494d385ee677cf56c5f4ad120f14e))


### Code Refactoring

* **providers:** remove legacy login apis and fold model metadata sidecars ([#1689](https://github.com/matthewyjiang/rho/issues/1689)) ([01d1f07](https://github.com/matthewyjiang/rho/commit/01d1f079f002a47295267bcd8609977dee2d8d90)), closes [#1683](https://github.com/matthewyjiang/rho/issues/1683)
* **sdk:** carry tool outcomes and images on tool results ([#1693](https://github.com/matthewyjiang/rho/issues/1693)) ([4d52a30](https://github.com/matthewyjiang/rho/commit/4d52a30c553665ebeeeff61a70906afd206fc413))
* **sdk:** collapse provider turn methods and finish builder renames ([#1691](https://github.com/matthewyjiang/rho/issues/1691)) ([233e1f9](https://github.com/matthewyjiang/rho/commit/233e1f92be1f556c3469b9f8ead1447ee9e10579))
* **sdk:** mark host-facing sdk enums non-exhaustive ([#1687](https://github.com/matthewyjiang/rho/issues/1687)) ([3bac6f5](https://github.com/matthewyjiang/rho/commit/3bac6f582ffbce71703e66b176163d5017ff92ab))
* **sdk:** type compaction summaries, model context, and stop reasons in history ([#1695](https://github.com/matthewyjiang/rho/issues/1695)) ([4f44921](https://github.com/matthewyjiang/rho/commit/4f4492157a2835077b131a1ec719faae79f51bc8))
* **tools:** remove the hashline edit format and the legacy rtk api ([#1692](https://github.com/matthewyjiang/rho/issues/1692)) ([f766d90](https://github.com/matthewyjiang/rho/commit/f766d90d46a7c614b2fc49d097e4ec9ef33680f1)), closes [#1684](https://github.com/matthewyjiang/rho/issues/1684)

## [2.28.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.27.0...rho-providers-v2.28.0) (2026-11-10)


### Features

* **providers:** add Mistral AI, with one picker row per model across aliased ids ([#1742](https://github.com/matthewyjiang/rho/issues/1742)) ([ec15d36](https://github.com/matthewyjiang/rho/commit/ec15d36ec68ff07774de3edfb9bcc4134ea7db6c))

## [2.27.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.26.2...rho-providers-v2.27.0) (2026-11-05)


### Features

* **acp:** sign in with oauth and api keys from the host, no terminal needed ([#1653](https://github.com/matthewyjiang/rho/issues/1653)) ([87913a6](https://github.com/matthewyjiang/rho/commit/87913a685e4c6f6b417a3cc6234357d01bc41c2b))
* **antigravity:** run delegated agents on agy 1.5's built-in acp server ([#1645](https://github.com/matthewyjiang/rho/issues/1645)) ([c73a5ff](https://github.com/matthewyjiang/rho/commit/c73a5ff2d801649e8b721cbd2850b42287c4e117))
* **claude:** run claude code through claude-agent-acp, dropping 8k lines of stream-json plumbing ([#1652](https://github.com/matthewyjiang/rho/issues/1652)) ([74a62c0](https://github.com/matthewyjiang/rho/commit/74a62c032069700d74410b2fdeedae6cbc9eabd1))


### Bug Fixes

* **providers:** only refresh and list ollama after you log in to it ([#1654](https://github.com/matthewyjiang/rho/issues/1654)) ([4af08af](https://github.com/matthewyjiang/rho/commit/4af08afced8255e37a27d853751d08c777b469c2))

## [2.26.2](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.26.1...rho-providers-v2.26.2) (2026-10-31)


### Bug Fixes

* **deps:** bump rusqlite to 0.41.0, sse-stream to 0.2.6, and similar to 3.2.1 ([#1640](https://github.com/matthewyjiang/rho/issues/1640)) ([2197e98](https://github.com/matthewyjiang/rho/commit/2197e9808059b8f89a2f81a2e3654ea44a584db4))

## [2.26.1](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.26.0...rho-providers-v2.26.1) (2026-10-31)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 5.15.1 to 5.15.2

## [2.26.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.25.0...rho-providers-v2.26.0) (2026-10-30)


### Features

* **codex:** add gpt-6.1-terra with fast mode ([#1620](https://github.com/matthewyjiang/rho/issues/1620)) ([be86c14](https://github.com/matthewyjiang/rho/commit/be86c142e9845d3c35fbe51ec8bcecc83a995012))
* **openai:** extend async tools and cache-safe reasoning changes to all gpt-6 models ([#1621](https://github.com/matthewyjiang/rho/issues/1621)) ([7b37c39](https://github.com/matthewyjiang/rho/commit/7b37c3932aef0ddf3fa0e9db9b4d8e02c163b410))


### Bug Fixes

* **sdk:** stop reporting recorded reasoning effort as dropped context on model switches ([#1622](https://github.com/matthewyjiang/rho/issues/1622)) ([1190306](https://github.com/matthewyjiang/rho/commit/119030640c78c5d9be490dbccff9cc724745133f))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 5.16.0 to 5.15.1

## [2.25.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.24.0...rho-providers-v2.25.0) (2026-10-25)


### Features

* **acp:** speak ACP v2 with hosts that ask for it, such as T3 Code ([#1608](https://github.com/matthewyjiang/rho/issues/1608)) ([762fe4c](https://github.com/matthewyjiang/rho/commit/762fe4cb666a8bacb84f919ddd498e8c1c3da8a3))

## [2.24.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.23.0...rho-providers-v2.24.0) (2026-10-22)


### Features

* **acp:** let hosts log out of rho without reconnecting ([#1595](https://github.com/matthewyjiang/rho/issues/1595)) ([e28656f](https://github.com/matthewyjiang/rho/commit/e28656ff888593c4656786a01e217546efabad27))
* **acp:** report max_tokens and refusal stop reasons from provider finishes ([#1599](https://github.com/matthewyjiang/rho/issues/1599)) ([20c3f91](https://github.com/matthewyjiang/rho/commit/20c3f913f7a739855a3ea344b54c1c2023883c11))

## [2.23.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.22.0...rho-providers-v2.23.0) (2026-10-21)


### Features

* **acp:** show grep and glob as searches, not file reads ([#1583](https://github.com/matthewyjiang/rho/issues/1583)) ([20b23ed](https://github.com/matthewyjiang/rho/commit/20b23ede2c94e11c45344611aa4a795c09fbba66))

## [2.22.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.21.0...rho-providers-v2.22.0) (2026-10-20)


### Features

* **tools:** default auto edit tool to str_replace and mark hashline legacy ([#1575](https://github.com/matthewyjiang/rho/issues/1575)) ([d5c2f77](https://github.com/matthewyjiang/rho/commit/d5c2f772284ec8a7365d2ee1a2340ed88274407d))


### Bug Fixes

* **acp:** show the running shell command in Zed tool cards ([#1577](https://github.com/matthewyjiang/rho/issues/1577)) ([bf62172](https://github.com/matthewyjiang/rho/commit/bf621725bb3aaff02127dc41d044505b7bbf90d4))
* **providers:** fill metadata for lab ids that only canonical models.dev rows describe ([#1574](https://github.com/matthewyjiang/rho/issues/1574)) ([7d8c5aa](https://github.com/matthewyjiang/rho/commit/7d8c5aab954735dff8ec61c63d4b2a6193415895))


### Performance Improvements

* **tui-pty:** cut PTY suite wall time by 40%, move CI to nextest, fix exposed races ([#1568](https://github.com/matthewyjiang/rho/issues/1568)) ([a42ff2d](https://github.com/matthewyjiang/rho/commit/a42ff2d98842e67cdca28ac6ed8992947467eef0))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 5.13.0 to 5.12.2

## [2.21.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.20.0...rho-providers-v2.21.0) (2026-10-19)


### Features

* **providers:** add OpenCode Zen with a shared key across Zen and Go logins ([#1555](https://github.com/matthewyjiang/rho/issues/1555)) ([26f310c](https://github.com/matthewyjiang/rho/commit/26f310cc93a8a6dac69a9cb9f8ab2146fd33e82e))
* **providers:** compress long conversation uploads to custom hosts ([#1559](https://github.com/matthewyjiang/rho/issues/1559)) ([e6275fc](https://github.com/matthewyjiang/rho/commit/e6275fc9c41982e2b4f1ef96bd18eb9cb9d41f42))
* **providers:** run opencode go's gemini models through google's own api ([#1554](https://github.com/matthewyjiang/rho/issues/1554)) ([9dd4f11](https://github.com/matthewyjiang/rho/commit/9dd4f11f7b44ad0f891e903050a304c0a3dd59ef))


### Bug Fixes

* **auth:** require /login for ollama cloud device keys and make /logout sign out ([#1549](https://github.com/matthewyjiang/rho/issues/1549)) ([4ce06ec](https://github.com/matthewyjiang/rho/commit/4ce06ec6bad14436d99c7bc2a0a09580d738a1af))


### Performance Improvements

* **providers:** avoid deep copies on request and stream paths ([#1561](https://github.com/matthewyjiang/rho/issues/1561)) ([319e5a0](https://github.com/matthewyjiang/rho/commit/319e5a09a9da968374f07459a353fe5073b85716))
* **providers:** open model catalog cache once per path ([#1562](https://github.com/matthewyjiang/rho/issues/1562)) ([c296cd2](https://github.com/matthewyjiang/rho/commit/c296cd226679cbedcf230048e4b7a56080e13273))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 5.12.0 to 5.12.1

## [2.20.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.19.0...rho-providers-v2.20.0) (2026-10-18)


### Features

* **acp:** let editors answer rho's questions and approve plans to leave plan mode ([#1546](https://github.com/matthewyjiang/rho/issues/1546)) ([7183e5f](https://github.com/matthewyjiang/rho/commit/7183e5f0229a7f5021c8c785eb04114df205a5d7))
* **acp:** show cumulative session cost in editors ([#1545](https://github.com/matthewyjiang/rho/issues/1545)) ([40dc0ec](https://github.com/matthewyjiang/rho/commit/40dc0ecbd65474e54859e99076b9251dabb86356))


### Bug Fixes

* **acp:** ask editors to sign in when provider credentials are missing or revoked ([#1547](https://github.com/matthewyjiang/rho/issues/1547)) ([78236fc](https://github.com/matthewyjiang/rho/commit/78236fc6de38ea88dd9f94faea792f456d88b014))
* **attach:** stop retaining growing tool argument previews ([#1541](https://github.com/matthewyjiang/rho/issues/1541)) ([9c8ff8a](https://github.com/matthewyjiang/rho/commit/9c8ff8ae08f316f7f6971c62a360ff4ad10636f0))
* **tui:** keep the ctrl-c quit armed when a turn ends after leaving attach ([#1533](https://github.com/matthewyjiang/rho/issues/1533)) ([299dcc5](https://github.com/matthewyjiang/rho/commit/299dcc57bd7c4887df89046a29ecbec8aec706dd))

## [2.19.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.18.0...rho-providers-v2.19.0) (2026-10-17)


### Features

* **plugins:** load rho agents from plugin extension directory ([#1528](https://github.com/matthewyjiang/rho/issues/1528)) ([f83a899](https://github.com/matthewyjiang/rho/commit/f83a8994bac8f560abc48afe720884eb464a5a0c))


### Bug Fixes

* **acp:** show file diffs for edit and write calls ([e528ee3](https://github.com/matthewyjiang/rho/commit/e528ee3e297581341b387c4e01c55ddbd04d523b))


### Performance Improvements

* **providers:** shrink long conversation uploads with gzip ([#1524](https://github.com/matthewyjiang/rho/issues/1524)) ([2cb78f1](https://github.com/matthewyjiang/rho/commit/2cb78f13261651a0080051bdaa8f63a5b4db01d8))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 5.12.0 to 5.11.1

## [2.18.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.17.0...rho-providers-v2.18.0) (2026-10-16)


### Features

* **acp:** load every mentioned skill in one host batch ([#1496](https://github.com/matthewyjiang/rho/issues/1496)) ([2cd6c5f](https://github.com/matthewyjiang/rho/commit/2cd6c5f107c4e607bc4fa547ce805ea6966475e3))

## [2.17.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.16.1...rho-providers-v2.17.0) (2026-10-15)


### Features

* **tui:** let the model keep the prompt cache warm during long processes ([#1474](https://github.com/matthewyjiang/rho/issues/1474)) ([e45b48b](https://github.com/matthewyjiang/rho/commit/e45b48b8271d2c92a7514ea9078408a81524dfc4))

## [2.16.1](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.16.0...rho-providers-v2.16.1) (2026-10-13)


### Bug Fixes

* **providers:** avoid unsupported effort for toggle-only reasoning ([#1471](https://github.com/matthewyjiang/rho/issues/1471)) ([df2e463](https://github.com/matthewyjiang/rho/commit/df2e463e70206ab5f1f8dbb37d23d344c1b68c53))

## [2.16.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.15.0...rho-providers-v2.16.0) (2026-10-10)


### Features

* **todo:** keep task progress accessible across compaction ([#1441](https://github.com/matthewyjiang/rho/issues/1441)) ([77b31cc](https://github.com/matthewyjiang/rho/commit/77b31cc86882ecee3823661e31ed8197d6517302))
* **workflows:** show live runs and streamline workflow launches ([#1445](https://github.com/matthewyjiang/rho/issues/1445)) ([1ab4619](https://github.com/matthewyjiang/rho/commit/1ab4619eaf4ff1676b78bb7d6ffc125488cd9ac3))

## [2.15.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.14.0...rho-providers-v2.15.0) (2026-10-07)


### Features

* **antigravity:** delegate subagents to google antigravity over acp ([#1419](https://github.com/matthewyjiang/rho/issues/1419)) ([8e9c866](https://github.com/matthewyjiang/rho/commit/8e9c86610f756931bb210b96eabf6d859a3339a0))
* **cursor:** fence and steer cursor subagents over acp ([#1414](https://github.com/matthewyjiang/rho/issues/1414)) ([fc006ac](https://github.com/matthewyjiang/rho/commit/fc006ac14718fe2f941c4daafcfe7c0b3b82a0ba))
* **hooks:** give after_tool_use hooks the real exit code and output of shell calls ([#1395](https://github.com/matthewyjiang/rho/issues/1395)) ([fad8ab5](https://github.com/matthewyjiang/rho/commit/fad8ab5aeb99891ff09bb294fb3d2f808c4c6866))
* **permissions:** hand off from plan mode with exit_plan_mode ([#1412](https://github.com/matthewyjiang/rho/issues/1412)) ([582ecae](https://github.com/matthewyjiang/rho/commit/582ecae623646d364bbfe30ce2ccf6ecf7754755))
* **providers:** add OpenAI's Decisions API as a decision-model host for the permission screen ([#1433](https://github.com/matthewyjiang/rho/issues/1433)) ([14688fe](https://github.com/matthewyjiang/rho/commit/14688fe1cb20a93c4869a4053500549e51b622b5))
* **tools:** add a todo checklist tool ([#1411](https://github.com/matthewyjiang/rho/issues/1411)) ([293ceaa](https://github.com/matthewyjiang/rho/commit/293ceaae516ead32bc690beeb1d9f580a6d70647))
* **tui:** add /init to create or update project AGENTS.md ([#1409](https://github.com/matthewyjiang/rho/issues/1409)) ([929ffa6](https://github.com/matthewyjiang/rho/commit/929ffa615efba9dc4f371ee05ac3b41ec509ffdd))
* **tui:** add /remember to append standing instructions to AGENTS.md ([#1406](https://github.com/matthewyjiang/rho/issues/1406)) ([a9df3b3](https://github.com/matthewyjiang/rho/commit/a9df3b3291bcdba500addf68b6cd7b56508cd4d5))
* **tui:** nest delegated runtimes under their vendor in /login ([#1428](https://github.com/matthewyjiang/rho/issues/1428)) ([8cd019f](https://github.com/matthewyjiang/rho/commit/8cd019fa1bb261b905437b1f2a1f71af8136d305))


### Bug Fixes

* **providers:** codex parents no longer die when they end a turn empty ([#1426](https://github.com/matthewyjiang/rho/issues/1426)) ([e97ac1e](https://github.com/matthewyjiang/rho/commit/e97ac1e72175d14432c9a0eef41f981056ced7ca))
* **session:** keep the system prompt after /new ([#1408](https://github.com/matthewyjiang/rho/issues/1408)) ([e904053](https://github.com/matthewyjiang/rho/commit/e90405365ca84b59f6ad48c89ab18d0d5f757d49))

## [2.14.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.13.1...rho-providers-v2.14.0) (2026-10-04)


### Features

* **agents:** pick fast mode per subagent instead of inheriting /fast ([#1355](https://github.com/matthewyjiang/rho/issues/1355)) ([89fe6ae](https://github.com/matthewyjiang/rho/commit/89fe6ae36ab3dcd6efcb2db1a1244409eba620b0))
* **auth:** add Meta Muse subscription login ([#1354](https://github.com/matthewyjiang/rho/issues/1354)) ([611b568](https://github.com/matthewyjiang/rho/commit/611b568454fa9a9606652aa3e85c2c8a0647c494))
* **permissions:** pick the permission screen model, including discovered decision models and text models ([#1389](https://github.com/matthewyjiang/rho/issues/1389)) ([0f687b4](https://github.com/matthewyjiang/rho/commit/0f687b46e526ae1853533dfce5c98aeb984d5d70))
* **providers:** add TypeSafe as a decision-model host for the permission screen ([#1388](https://github.com/matthewyjiang/rho/issues/1388)) ([40fe589](https://github.com/matthewyjiang/rho/commit/40fe58917f4195d0a60a299cdfdc0990c0375e1c))
* **sdk:** add a public decision protocol with noul, choice, and score questions ([#1387](https://github.com/matthewyjiang/rho/issues/1387)) ([7199e39](https://github.com/matthewyjiang/rho/commit/7199e3937b62407c2b128da737e65c302b7100ae))
* **sessions:** let the agent recover turns lost to compaction ([#1386](https://github.com/matthewyjiang/rho/issues/1386)) ([d4ced42](https://github.com/matthewyjiang/rho/commit/d4ced427b726158a601f408b7587da9eb9cd1803))
* **tools:** Starlark code_mode scaffold (ToolHost + MCP path) ([#1365](https://github.com/matthewyjiang/rho/issues/1365)) ([c2d6771](https://github.com/matthewyjiang/rho/commit/c2d6771920172b03f957de762d316927b1282f8c))
* **tui:** let skill cards expand to show what the model loaded ([#1356](https://github.com/matthewyjiang/rho/issues/1356)) ([532bc12](https://github.com/matthewyjiang/rho/commit/532bc12b070296d5ffdbc16e62e4ac339fb5cfe0))
* **tui:** show live progress in codemode cards ([#1369](https://github.com/matthewyjiang/rho/issues/1369)) ([683892c](https://github.com/matthewyjiang/rho/commit/683892cf4f1e7f3402039be75886a16ef95a7195))
* **tui:** show what computer use is doing on its tool cards ([#1364](https://github.com/matthewyjiang/rho/issues/1364)) ([a5d75cc](https://github.com/matthewyjiang/rho/commit/a5d75cc6dafe89540dc16d7087a33dd64f79e268))


### Bug Fixes

* **agents:** notify the parent of advertised catalog changes after /agents edits ([#1367](https://github.com/matthewyjiang/rho/issues/1367)) ([070ff7a](https://github.com/matthewyjiang/rho/commit/070ff7a4075b8ef11cba888447c9ed156faae695))
* **tui:** keep codemode script generation visible ([#1373](https://github.com/matthewyjiang/rho/issues/1373)) ([793b0b8](https://github.com/matthewyjiang/rho/commit/793b0b82e37e646ecb146d4d4a036befa0d19bfa))
* **tui:** preserve highlighting for long codemode lines ([#1370](https://github.com/matthewyjiang/rho/issues/1370)) ([c821748](https://github.com/matthewyjiang/rho/commit/c8217481e5c2f3fc9316e65cffe12f9ac78005fd))


### Reverts

* **tui:** remove codemode execution progress ([#1371](https://github.com/matthewyjiang/rho/issues/1371)) ([425ece3](https://github.com/matthewyjiang/rho/commit/425ece3663873698539ac98744398b6dc1fa4879))

## [2.13.1](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.13.0...rho-providers-v2.13.1) (2026-09-30)


### Bug Fixes

* **tui:** keep delegated prompts readable and expandable ([#1339](https://github.com/matthewyjiang/rho/issues/1339)) ([cd1ea74](https://github.com/matthewyjiang/rho/commit/cd1ea74b34c4d815a9312fbf3cdc3755e994d2cc))
* **tui:** keep streamed text on unfinished rows ([#1340](https://github.com/matthewyjiang/rho/issues/1340)) ([8a2eeea](https://github.com/matthewyjiang/rho/commit/8a2eeea0012a5675d8f9045902a0ed9de4796e48))
* **tui:** preview streamed write content ([#1342](https://github.com/matthewyjiang/rho/issues/1342)) ([a9eca8c](https://github.com/matthewyjiang/rho/commit/a9eca8cc9278a807607bdf14ec1a70be2c97164f))

## [2.13.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.12.0...rho-providers-v2.13.0) (2026-09-29)


### Features

* **codex:** add gpt-6.1-sol with fast mode ([#1335](https://github.com/matthewyjiang/rho/issues/1335)) ([5ece39d](https://github.com/matthewyjiang/rho/commit/5ece39da6a935b600cd4c9ae0a595c6732bc14c4))


### Bug Fixes

* **tests:** stop test runs from leaking dirs and files into /tmp ([#1336](https://github.com/matthewyjiang/rho/issues/1336)) ([415ce61](https://github.com/matthewyjiang/rho/commit/415ce61ac57af9b8fde8cd4a0609e414dca581ab))

## [2.12.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.11.0...rho-providers-v2.12.0) (2026-09-29)


### Features

* **compaction:** cut summary cost by reusing the session prompt cache, and allow a cheaper summarizer ([#1313](https://github.com/matthewyjiang/rho/issues/1313)) ([07a5780](https://github.com/matthewyjiang/rho/commit/07a5780c6f1f2fc491284a766ce383c14078690b))
* **compaction:** recover from context-window overflows instead of failing the run ([#1282](https://github.com/matthewyjiang/rho/issues/1282)) ([7e614a7](https://github.com/matthewyjiang/rho/commit/7e614a7c04b29acafb057d273d14955fe8e6357d))


### Bug Fixes

* **providers:** keep fractional models.dev prices ([#1306](https://github.com/matthewyjiang/rho/issues/1306)) ([c0f3987](https://github.com/matthewyjiang/rho/commit/c0f3987f0484b05f4f764c6290fe40b475030768))

## [2.11.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.10.0...rho-providers-v2.11.0) (2026-09-24)


### Features

* **tools:** let the model actually see images from read_file, skipping text-only models ([#1267](https://github.com/matthewyjiang/rho/issues/1267)) ([c6e5005](https://github.com/matthewyjiang/rho/commit/c6e50052f5e50d55fa54e6514d9848197939405b))


### Bug Fixes

* **anthropic:** stop Opus 5.5 reasoning-off requests from 400ing and clean up dated prompts ([#1259](https://github.com/matthewyjiang/rho/issues/1259)) ([feefb38](https://github.com/matthewyjiang/rho/commit/feefb38d31e18097b4be2bd48734592975f98f8b))
* **build:** clear release and windows compile warnings ([#1250](https://github.com/matthewyjiang/rho/issues/1250)) ([1a6a7bd](https://github.com/matthewyjiang/rho/commit/1a6a7bd85dd53eb045441a3ea5b305182e3e2fe4))
* **openai:** restore native codex compaction via compaction_trigger ([#1254](https://github.com/matthewyjiang/rho/issues/1254)) ([7eb2ee9](https://github.com/matthewyjiang/rho/commit/7eb2ee90ade51ffbda23737f87de266c12426074))

## [2.10.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.9.0...rho-providers-v2.10.0) (2026-09-22)


### Features

* **openai:** support GPT-6 Sol and Luna on Codex OAuth ([#1246](https://github.com/matthewyjiang/rho/issues/1246)) ([8807fdc](https://github.com/matthewyjiang/rho/commit/8807fdc7862f5042a39a0e2c550592fe6135713c))

## [2.9.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.8.0...rho-providers-v2.9.0) (2026-09-21)


### Features

* **xai:** add grok-4.7 and toggle fast serving with /fast ([#1237](https://github.com/matthewyjiang/rho/issues/1237)) ([b45f01c](https://github.com/matthewyjiang/rho/commit/b45f01c86b6bbdcdfd5e29b2acadcfaf3467d50a))

## [2.8.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.7.0...rho-providers-v2.8.0) (2026-09-21)


### Features

* **tui:** add configurable output streaming modes ([#1221](https://github.com/matthewyjiang/rho/issues/1221)) ([d50f357](https://github.com/matthewyjiang/rho/commit/d50f357f62bc9a8857add4648cbfffff3f83b234))
* **tui:** choose device-code login even when a browser is available ([#1229](https://github.com/matthewyjiang/rho/issues/1229)) ([d9cef1d](https://github.com/matthewyjiang/rho/commit/d9cef1d9a2faffecfe40756548fcbeb0b76c7f3c))
* **tui:** keep session tool cards compact ([#1225](https://github.com/matthewyjiang/rho/issues/1225)) ([678c789](https://github.com/matthewyjiang/rho/commit/678c789f43f2a0a06da9142c45d5535fa493e1cd))


### Bug Fixes

* **compaction:** honor provider usage at automatic thresholds ([#1224](https://github.com/matthewyjiang/rho/issues/1224)) ([2b0fdf5](https://github.com/matthewyjiang/rho/commit/2b0fdf5e6f2fc97c8a00c41994fc7656bdab594e))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 5.5.0 to 5.4.1

## [2.7.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.6.0...rho-providers-v2.7.0) (2026-09-12)


### Features

* **agents:** make delegation background-only ([#1217](https://github.com/matthewyjiang/rho/issues/1217)) ([4e74c0c](https://github.com/matthewyjiang/rho/commit/4e74c0ccdd1ebe29ad3f3b138b67e33d873ad285))
* **cli:** choose a model before editing its prompt ([#1216](https://github.com/matthewyjiang/rho/issues/1216)) ([d725f93](https://github.com/matthewyjiang/rho/commit/d725f93092aef6eeff1bbeb1bc15b8f203586f3b))

## [2.6.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.5.1...rho-providers-v2.6.0) (2026-09-10)


### Features

* **computer:** add opt-in desktop control through Cua Driver ([#1200](https://github.com/matthewyjiang/rho/issues/1200)) ([8fb622a](https://github.com/matthewyjiang/rho/commit/8fb622a7b3f5db7b756ee27892bad8723fbb4827))
* **web:** add firecrawl and explicit search routing ([#1206](https://github.com/matthewyjiang/rho/issues/1206)) ([8428898](https://github.com/matthewyjiang/rho/commit/84288982b1cc0e94b1fbb57e392f6331820a566c))


### Bug Fixes

* **codex:** preserve encrypted reasoning across model switches ([#1198](https://github.com/matthewyjiang/rho/issues/1198)) ([2a37242](https://github.com/matthewyjiang/rho/commit/2a3724211531c6d7aedb09c5253ee0759cde983c))
* **codex:** remove retired gpt-5.4 models ([#1207](https://github.com/matthewyjiang/rho/issues/1207)) ([349e4df](https://github.com/matthewyjiang/rho/commit/349e4df645960d3b356e252b6abf5232d780b6a8))
* **providers:** prevent opencode-go missing session errors ([#1204](https://github.com/matthewyjiang/rho/issues/1204)) ([ecac1e6](https://github.com/matthewyjiang/rho/commit/ecac1e6dd28598b868725c146496117ab96e536a))

## [2.5.1](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.5.0...rho-providers-v2.5.1) (2026-09-07)


### Bug Fixes

* **attach:** show parent messages in subagent cards ([#1192](https://github.com/matthewyjiang/rho/issues/1192)) ([fea16f2](https://github.com/matthewyjiang/rho/commit/fea16f275874d76cd7ea829cdfc59b302d525752))
* **tui:** preserve markdown formatting in agent message cards ([#1190](https://github.com/matthewyjiang/rho/issues/1190)) ([99b7e5c](https://github.com/matthewyjiang/rho/commit/99b7e5c963801c01bef174866ee5de1ae66d8dd4))

## [2.5.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.4.0...rho-providers-v2.5.0) (2026-09-06)


### Features

* **questionnaire:** allow explicit timed fallback answers ([#1184](https://github.com/matthewyjiang/rho/issues/1184)) ([3f66de5](https://github.com/matthewyjiang/rho/commit/3f66de57ad35b82847a7e43d98eea6c667bebf30))


### Bug Fixes

* **codex:** preserve compaction summaries across model switches ([#1181](https://github.com/matthewyjiang/rho/issues/1181)) ([af9e72e](https://github.com/matthewyjiang/rho/commit/af9e72eeac7949363a36adfd5245798d86c951f8))
* **titles:** stop sub-agent labels from answering task instructions ([#1187](https://github.com/matthewyjiang/rho/issues/1187)) ([07af55a](https://github.com/matthewyjiang/rho/commit/07af55a88758be5feb98a635b6177cc19db385a8))
* **tui:** keep side chat running when dismissed ([#1183](https://github.com/matthewyjiang/rho/issues/1183)) ([27625e8](https://github.com/matthewyjiang/rho/commit/27625e804f39f3a8afb3dc2d2b7edf7f69216839))
* **tui:** prevent notifications from splitting assistant messages ([#1186](https://github.com/matthewyjiang/rho/issues/1186)) ([0354440](https://github.com/matthewyjiang/rho/commit/0354440458f1ce3060a7be80bac19d6a00b39222))

## [2.4.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.3.0...rho-providers-v2.4.0) (2026-09-05)


### Features

* **tui:** show task-first agent message previews ([#1162](https://github.com/matthewyjiang/rho/issues/1162)) ([ead555d](https://github.com/matthewyjiang/rho/commit/ead555dd976b62f7fd1d7ec1350da97c44c3dbcb))


### Bug Fixes

* **agents:** resolve host auth for the target provider ([#1170](https://github.com/matthewyjiang/rho/issues/1170)) ([66bd205](https://github.com/matthewyjiang/rho/commit/66bd2051fec65bb8ce4ee9b6add1814dbfc4e2fa))
* **openai:** route Codex fast mode at connection time ([#1158](https://github.com/matthewyjiang/rho/issues/1158)) ([0013cb1](https://github.com/matthewyjiang/rho/commit/0013cb1b0a7c0b0cd7b42cb8a0e33b7f95c04b06))
* **runtime:** reconcile background notifications before completion ([#1166](https://github.com/matthewyjiang/rho/issues/1166)) ([b5630f6](https://github.com/matthewyjiang/rho/commit/b5630f671233519a3036608534f52d8ea8a51ac7))
* **subagents:** deliver completions after starting a new session ([#1171](https://github.com/matthewyjiang/rho/issues/1171)) ([0304725](https://github.com/matthewyjiang/rho/commit/03047257ff640c2d6bb9907853c8129a9cb74685))
* **tui:** apply reasoning visibility to the whole transcript ([#1168](https://github.com/matthewyjiang/rho/issues/1168)) ([f4c3708](https://github.com/matthewyjiang/rho/commit/f4c3708c9328de1af575775ffc3ee8a22a11bb1b))
* **tui:** render side chat like the main transcript ([#1172](https://github.com/matthewyjiang/rho/issues/1172)) ([827c746](https://github.com/matthewyjiang/rho/commit/827c74612d220341eab75cf50d2215746f06a2e0))


### Performance Improvements

* **runtime:** speed up session replay and streamed rendering ([#1163](https://github.com/matthewyjiang/rho/issues/1163)) ([242460c](https://github.com/matthewyjiang/rho/commit/242460c7d7e84c7c11d3503d0c027ca409284922))
* **subagents:** stop routine notices from waking parents ([#1167](https://github.com/matthewyjiang/rho/issues/1167)) ([1990b25](https://github.com/matthewyjiang/rho/commit/1990b25802e21b24abd494c87b07eed3cdf32d16))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 5.3.0 to 5.2.1

## [2.3.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.2.0...rho-providers-v2.3.0) (2026-09-04)


### Features

* **openai:** forward mid-turn steering over the Codex websocket on gpt-6-astra ([#1150](https://github.com/matthewyjiang/rho/issues/1150)) ([3628bda](https://github.com/matthewyjiang/rho/commit/3628bda95035a5b13da18f1bd42404622d1a39cd))
* **openai:** send reasoning changes as configuration_update on gpt-6-astra ([#1149](https://github.com/matthewyjiang/rho/issues/1149)) ([7928476](https://github.com/matthewyjiang/rho/commit/792847602525f27743240ae9aa194c4ce9f50324))
* **openai:** support GPT-6 Astra on Codex OAuth ([#1146](https://github.com/matthewyjiang/rho/issues/1146)) ([2efb33e](https://github.com/matthewyjiang/rho/commit/2efb33eb4c217a5f8601f516e3fd0ba2c9148147))
* **openai:** wire async tool calling for gpt-6-astra ([#1152](https://github.com/matthewyjiang/rho/issues/1152)) ([9fcc988](https://github.com/matthewyjiang/rho/commit/9fcc9886d9905745b14dd86d36bde690648e145b))

## [2.2.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.1.2...rho-providers-v2.2.0) (2026-09-03)


### Features

* **subagents:** delegate to Cursor Agent with runtime: cursor ([#1144](https://github.com/matthewyjiang/rho/issues/1144)) ([0a1c586](https://github.com/matthewyjiang/rho/commit/0a1c58631f3bf97902dbfae48e8415c3fad4d6f7))


### Bug Fixes

* **compaction:** /compact always shrinks context on large-window models ([#1132](https://github.com/matthewyjiang/rho/issues/1132)) ([d7522b6](https://github.com/matthewyjiang/rho/commit/d7522b68b9c224e11092ad16d95717156b6b7452))


### Performance Improvements

* **providers:** keep Anthropic prompt cache when reasoning changes mid-session ([#1129](https://github.com/matthewyjiang/rho/issues/1129)) ([b84a9dc](https://github.com/matthewyjiang/rho/commit/b84a9dc5524c9224c908bcda140f7ed6466b77da))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 5.2.0 to 5.1.2

## [2.1.2](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.1.1...rho-providers-v2.1.2) (2026-08-31)


### Bug Fixes

* **tui:** keep enter on the bare command after tab completion ([#1109](https://github.com/matthewyjiang/rho/issues/1109)) ([f6b47c4](https://github.com/matthewyjiang/rho/commit/f6b47c4398ee8f7a9cc299a40f27d148e7085f16))

## [2.1.1](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.1.0...rho-providers-v2.1.1) (2026-08-30)


### Bug Fixes

* **providers:** stop 500s on muse-spark tool loops by replaying Responses items in original order ([#1106](https://github.com/matthewyjiang/rho/issues/1106)) ([e1d6d0f](https://github.com/matthewyjiang/rho/commit/e1d6d0f472df933836f85c55ba3d4abd9b1bfdb9))
* **providers:** surface terminal failures on Responses SSE streams ([#1105](https://github.com/matthewyjiang/rho/issues/1105)) ([ac3c2c4](https://github.com/matthewyjiang/rho/commit/ac3c2c48c3ff8bcba011770afc3496ad9cc0d5da))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 5.1.0 to 5.1.1

## [2.1.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.0.0...rho-providers-v2.1.0) (2026-08-30)


### Features

* **auth:** always show a copyable login URL across every provider ([#1095](https://github.com/matthewyjiang/rho/issues/1095)) ([9e2670b](https://github.com/matthewyjiang/rho/commit/9e2670bd0892c579cad5f1d916046c16632ec9e1))
* **tui:** stream mermaid diagrams as they arrive instead of popping in at fence close ([#1085](https://github.com/matthewyjiang/rho/issues/1085)) ([29c70cc](https://github.com/matthewyjiang/rho/commit/29c70cc5a0b28f66b13006dac8d3d6e4b01a31fa))


### Bug Fixes

* **release:** recover provider 2.1.0 ([#1099](https://github.com/matthewyjiang/rho/issues/1099)) ([15f9403](https://github.com/matthewyjiang/rho/commit/15f9403a38c9edf62f7bd46900b05299e99a48ea))

## [3.0.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v2.1.0...rho-providers-v3.0.0) (2026-08-30)


### ⚠ BREAKING CHANGES

* rho-sdk removes RunEvent::ProviderActivity and the PROVIDER_ACTIVITY_* constants, collapses ProviderStreamResetReason retryable variants into RetryableFailure { kind, retry_after }, removes ModelCallMetrics::output_tokens_per_second, adds revision to RunEvent::Failed, folds ContextEstimated into StepStarted, and replaces the stringly generation-output-token carriers with a typed ModelCallMetrics::generation_output_tokens metric and ModelEvent::GenerationOutputTokens variant. rho-providers adds ProviderId::OpenAiCompatible for config-defined hosts, folds CustomProviderOptions into CustomProviderSpec (removing the _with_lookup/ _with_options funnels), makes providers() include custom hosts (removing visible_providers), removes deprecated registry API-base re-exports and ProviderRuntime::same_family, and drops the CredentialStore parameter from OpenAiProvider::new_with_identity. rho-tools removes the edit_file tool-name alias, the write_file frontmatter alias, and the EditToolKind type alias.
* **providers:** own HTTP transport errors and collapse reqwest onto 0.13 ([#1060](https://github.com/matthewyjiang/rho/issues/1060))
* **xai:** ModelEvent::WebSearch and RunEvent::WebSearch now carry a name field so hosts can distinguish web_search from x_search.

### Features

* add advisor mode with a selectable advisor model ([#752](https://github.com/matthewyjiang/rho/issues/752)) ([13c1ebb](https://github.com/matthewyjiang/rho/commit/13c1ebb89edfde2924ee760c7621b099fd510708))
* **agents:** add Claude Code subagent runtime ([#541](https://github.com/matthewyjiang/rho/issues/541)) ([c1385ec](https://github.com/matthewyjiang/rho/commit/c1385ecae9b2eb967ae73ecc09c20cc80bc63479))
* **agents:** allow pinning auth profiles on rho agents ([#781](https://github.com/matthewyjiang/rho/issues/781)) ([3e1f691](https://github.com/matthewyjiang/rho/commit/3e1f691e693dd93bf888cb5c3eb3093a7169525a))
* **attach:** show reasoning level next to model and provider ([#1044](https://github.com/matthewyjiang/rho/issues/1044)) ([2b1f912](https://github.com/matthewyjiang/rho/commit/2b1f912e1233b5769e250a4bf53538661afa9126))
* **auth:** add active auth mode switcher ([#609](https://github.com/matthewyjiang/rho/issues/609)) ([a2b0f68](https://github.com/matthewyjiang/rho/commit/a2b0f68f71033ca6f8594a35368a79b2388916ca))
* **auth:** always show a copyable login URL across every provider ([#1095](https://github.com/matthewyjiang/rho/issues/1095)) ([9e2670b](https://github.com/matthewyjiang/rho/commit/9e2670bd0892c579cad5f1d916046c16632ec9e1))
* **config:** mid-session edit tool, advisor, and auto preference ([#840](https://github.com/matthewyjiang/rho/issues/840)) ([423d026](https://github.com/matthewyjiang/rho/commit/423d02690edee36a6dc692ac25d8fd9013d33139))
* **openai:** add fast mode ([#610](https://github.com/matthewyjiang/rho/issues/610)) ([8c5cd6d](https://github.com/matthewyjiang/rho/commit/8c5cd6d19e1758b85fc25c345769e49426f10ad0))
* **permission:** rename Auto to Bypass and add classifier Auto ([#870](https://github.com/matthewyjiang/rho/issues/870)) ([3192daa](https://github.com/matthewyjiang/rho/commit/3192daa713f7202f44727ec4acb83d0c646d1286))
* **permission:** screen Auto requests with a two-stage classifier ([#893](https://github.com/matthewyjiang/rho/issues/893)) ([4149f11](https://github.com/matthewyjiang/rho/commit/4149f1157aa2c8ee10561a21a919a0e530b8f3cc))
* **prompt:** tell the agent which model runs it, its subagents, and the advisor ([#860](https://github.com/matthewyjiang/rho/issues/860)) ([d18c377](https://github.com/matthewyjiang/rho/commit/d18c3774a20657cc1214e2936251cc993b69dd14))
* **providers:** add Meta Model API and collapse provider registration ([#755](https://github.com/matthewyjiang/rho/issues/755)) ([b41ef92](https://github.com/matthewyjiang/rho/commit/b41ef92dcbeeba12351df4711f4817761fda0a79))
* **providers:** add MiniMax as a first-party Anthropic-compatible host ([#1059](https://github.com/matthewyjiang/rho/issues/1059)) ([aa71132](https://github.com/matthewyjiang/rho/commit/aa7113215ed9601dd9bf74241a031febd9ee2c85))
* **providers:** add Ollama Cloud API provider ([#597](https://github.com/matthewyjiang/rho/issues/597)) ([f6a62dd](https://github.com/matthewyjiang/rho/commit/f6a62ddb8c77bae1f6ba386328b79db625ec1e5d))
* **providers:** add Qwen Token Plan OpenAI-compatible provider ([#738](https://github.com/matthewyjiang/rho/issues/738)) ([6aa6df2](https://github.com/matthewyjiang/rho/commit/6aa6df2e812674b721bedd3b65c7c2cdb359a1e4))
* **providers:** add xAI server-side context compaction ([#542](https://github.com/matthewyjiang/rho/issues/542)) ([2d43f13](https://github.com/matthewyjiang/rho/commit/2d43f134669414b3d9b7332a4c9d17aaa1346d9f))
* **providers:** let /login add custom hosts that work with CLIProxyAPI ([#984](https://github.com/matthewyjiang/rho/issues/984)) ([5ec9a44](https://github.com/matthewyjiang/rho/commit/5ec9a445db5ff9c47cc814d2cbd282172c827a5a))
* **providers:** let config name openai-compatible hosts ([#888](https://github.com/matthewyjiang/rho/issues/888)) ([a87649a](https://github.com/matthewyjiang/rho/commit/a87649a9e76332f53f125c52e7eccd8a14bc14f1))
* **providers:** let custom hosts speak OpenAI Responses ([#1041](https://github.com/matthewyjiang/rho/issues/1041)) ([381383d](https://github.com/matthewyjiang/rho/commit/381383d9f5f5d13746e23518d152075b63e6128d))
* **providers:** look up models.dev from custom host model ids ([#1004](https://github.com/matthewyjiang/rho/issues/1004)) ([da477da](https://github.com/matthewyjiang/rho/commit/da477da84b401f3bc2b299e481851dfd5278aded))
* **providers:** read Ollama context and thinking from native tags ([#993](https://github.com/matthewyjiang/rho/issues/993)) ([dfd0f01](https://github.com/matthewyjiang/rho/commit/dfd0f0145ac26a34365f16446bc924ef1de125b5))
* **providers:** set up ollama through /login instead of first-run defaults ([#994](https://github.com/matthewyjiang/rho/issues/994)) ([1fbe5f8](https://github.com/matthewyjiang/rho/commit/1fbe5f853d9f9b8f02251b5e9dbad2258e82a20c))
* **providers:** sign in to OpenCode Go and use its models ([#913](https://github.com/matthewyjiang/rho/issues/913)) ([db501a6](https://github.com/matthewyjiang/rho/commit/db501a6ab5b64c44114d6ecf1a1bf3a75ac597b6))
* **providers:** use OpenAI server-side compaction for codex and api-key ([#514](https://github.com/matthewyjiang/rho/issues/514)) ([b18eadd](https://github.com/matthewyjiang/rho/commit/b18eadd6752de2945361cd59a60ffc4cc7b807ad))
* **questionnaire:** support choice descriptions ([#510](https://github.com/matthewyjiang/rho/issues/510)) ([066899c](https://github.com/matthewyjiang/rho/commit/066899c2ad12ca23c2b7772de4b0a6a3c6161497))
* **subagents:** add parent-child plain-text messaging for Rho runtime ([#852](https://github.com/matthewyjiang/rho/issues/852)) ([dd25d8e](https://github.com/matthewyjiang/rho/commit/dd25d8e3e48fd531e777e31fcad9c948a2a9ebfe))
* **subagents:** route background questionnaires to parent ([#539](https://github.com/matthewyjiang/rho/issues/539)) ([e0cab31](https://github.com/matthewyjiang/rho/commit/e0cab3182e9fc833fbf304c7dad5714f73b89952))
* **tools:** replace edit_file with codex-style apply_patch ([#653](https://github.com/matthewyjiang/rho/issues/653)) ([eef1555](https://github.com/matthewyjiang/rho/commit/eef155521c5492b9c7f34507e82b6b7f46b896a8))
* **tui:** cycle pinned models without opening the catalogue ([#988](https://github.com/matthewyjiang/rho/issues/988)) ([c0d0292](https://github.com/matthewyjiang/rho/commit/c0d029261852a91ae24ec5ced355de8ef7c876f9))
* **tui:** include subagent costs in status and info ([#548](https://github.com/matthewyjiang/rho/issues/548)) ([9517f00](https://github.com/matthewyjiang/rho/commit/9517f0012dd2001213fd10294287f8a0739e5d2c))
* **tui:** lift tool-card text on hover in main TUI and attach ([#928](https://github.com/matthewyjiang/rho/issues/928)) ([344f79a](https://github.com/matthewyjiang/rho/commit/344f79a49cf5c4fa754c87a18d6b53b34bcffe5d))
* **tui:** open or copy subagent attach from the activity rail ([#552](https://github.com/matthewyjiang/rho/issues/552)) ([95e4ca6](https://github.com/matthewyjiang/rho/commit/95e4ca698ab92f858587356ba16e29476bcfd972))
* **tui:** pick running subagents by title instead of run id ([#950](https://github.com/matthewyjiang/rho/issues/950)) ([dffd205](https://github.com/matthewyjiang/rho/commit/dffd2053eb4d22bc0b86d364c31fc44c8317667d))
* **tui:** show live background processes in the activity rail ([#935](https://github.com/matthewyjiang/rho/issues/935)) ([f396b72](https://github.com/matthewyjiang/rho/commit/f396b72542abf17c2ef108c91bfa04351125031a))
* **tui:** show model output token rate ([#623](https://github.com/matthewyjiang/rho/issues/623)) ([a5aa688](https://github.com/matthewyjiang/rho/commit/a5aa688686d9f4f08d064462ccfa4fd542aa979d))
* **tui:** stream apply_patch diff cards ([#657](https://github.com/matthewyjiang/rho/issues/657)) ([e2c932e](https://github.com/matthewyjiang/rho/commit/e2c932e377f15ddfaab1e4700aa7d6f4e8ed0417))
* **tui:** stream mermaid diagrams as they arrive instead of popping in at fence close ([#1085](https://github.com/matthewyjiang/rho/issues/1085)) ([29c70cc](https://github.com/matthewyjiang/rho/commit/29c70cc5a0b28f66b13006dac8d3d6e4b01a31fa))
* **tui:** unify tool transcript cards as Call + Children ([#586](https://github.com/matthewyjiang/rho/issues/586)) ([ce52cdd](https://github.com/matthewyjiang/rho/commit/ce52cddb6dbf0ac1b2878b6f3bd468a87547f8fa))
* **tui:** watch subagents in the same terminal ([#1002](https://github.com/matthewyjiang/rho/issues/1002)) ([966f3e8](https://github.com/matthewyjiang/rho/commit/966f3e8315f8d2c39f91ef31577aa4b81f3a1e80))
* **web:** prefer hosted search with backup provider config ([#649](https://github.com/matthewyjiang/rho/issues/649)) ([2e136e9](https://github.com/matthewyjiang/rho/commit/2e136e9025ebc318f7fac5da8e45a3134d785430))
* **xai:** let grok generate and edit images in the conversation ([#967](https://github.com/matthewyjiang/rho/issues/967)) ([47c03c1](https://github.com/matthewyjiang/rho/commit/47c03c1d2b13864d32a69b27c21da4db54572e0e))
* **xai:** support hosted x_search tool ([#647](https://github.com/matthewyjiang/rho/issues/647)) ([cd0c897](https://github.com/matthewyjiang/rho/commit/cd0c897570376cf39d2d99b40c58c55b22fc6133))


### Bug Fixes

* **anthropic:** derive reasoning levels from models api capabilities ([#907](https://github.com/matthewyjiang/rho/issues/907)) ([f057529](https://github.com/matthewyjiang/rho/commit/f057529128be880c640e5dd9b5d5e42071eed792))
* **anthropic:** stop opus 5 from sending thinking.type.enabled ([#904](https://github.com/matthewyjiang/rho/issues/904)) ([d76a398](https://github.com/matthewyjiang/rho/commit/d76a3984d37d299850de6fabf9d7135c047c137c))
* **auth:** prefer credential-backed auth and fix Ollama Cloud reasoning ([#619](https://github.com/matthewyjiang/rho/issues/619)) ([1a57f6f](https://github.com/matthewyjiang/rho/commit/1a57f6f24292b63a6ba4ba314843c2fb308792cf))
* **auth:** restore ollama device test key dir on unwind and isolate temp dir ([#621](https://github.com/matthewyjiang/rho/issues/621)) ([d2a345d](https://github.com/matthewyjiang/rho/commit/d2a345df56b1ae815007829a04cc21172500530d))
* **auth:** stop waiting for Ollama device callback ([#616](https://github.com/matthewyjiang/rho/issues/616)) ([54288d2](https://github.com/matthewyjiang/rho/commit/54288d28f7bcc68a36f0424e5de6c28e470fb479))
* **ci:** repair macOS stdin guard and supervised approval PTY smoke ([#1055](https://github.com/matthewyjiang/rho/issues/1055)) ([8b6654f](https://github.com/matthewyjiang/rho/commit/8b6654ff86b34cd4f2a41d11520085f0a1ea5c01))
* **claude-cli:** keep Auto dontAsk on the bound tool set ([#903](https://github.com/matthewyjiang/rho/issues/903)) ([fb2de07](https://github.com/matthewyjiang/rho/commit/fb2de0793939ce4034303718efadb03fba858ab9))
* exclude reasoning tokens from throughput ([#819](https://github.com/matthewyjiang/rho/issues/819)) ([d261b5b](https://github.com/matthewyjiang/rho/commit/d261b5b35bfb119f49a81d83b33ca06b62b383e7))
* **models:** stop clamping GPT-5.5 and GPT-5.6 context to 272k ([#966](https://github.com/matthewyjiang/rho/issues/966)) ([c5984e5](https://github.com/matthewyjiang/rho/commit/c5984e5d04d6f4ab1d24c250cb6b2e74c4362187))
* **openai:** align Codex Responses wire contracts ([#644](https://github.com/matthewyjiang/rho/issues/644)) ([76cf855](https://github.com/matthewyjiang/rho/commit/76cf8554c390dfa112801016f2c05bd929c35eee))
* **openai:** route gpt-5.6 Codex models through standard Responses ([#651](https://github.com/matthewyjiang/rho/issues/651)) ([219b9f5](https://github.com/matthewyjiang/rho/commit/219b9f593a42858bdbd47cac7d23ce224b81b84c))
* **poolside:** publish final stream usage snapshot ([#516](https://github.com/matthewyjiang/rho/issues/516)) ([d51ebab](https://github.com/matthewyjiang/rho/commit/d51ebabcc4823ef11b21b8fadecd6625956146d2))
* **prompt:** wait for catalog names before model labels ([#863](https://github.com/matthewyjiang/rho/issues/863)) ([71fa544](https://github.com/matthewyjiang/rho/commit/71fa544e86e5dd046b898be76632996d92915c19))
* **providers:** compile openai-compatible hosts in release builds ([#917](https://github.com/matthewyjiang/rho/issues/917)) ([4625ab8](https://github.com/matthewyjiang/rho/commit/4625ab8151b348575bdc951af3ac08190ed868d5))
* **providers:** disable parallel tools on codex responses lite ([#583](https://github.com/matthewyjiang/rho/issues/583)) ([84ca3f5](https://github.com/matthewyjiang/rho/commit/84ca3f5ff0e6d535f40ebf92594e5c60df70a711))
* **providers:** drop flaky catalog invalidate readiness test ([#1006](https://github.com/matthewyjiang/rho/issues/1006)) ([8ba4f27](https://github.com/matthewyjiang/rho/commit/8ba4f27b203c268797f82eb0bd79845b0b412a08))
* **providers:** enrich empty SSE content diagnostic ([#684](https://github.com/matthewyjiang/rho/issues/684)) ([79e4d48](https://github.com/matthewyjiang/rho/commit/79e4d48c735de05e1ceccde7cd3ae72a8e31e62f))
* **providers:** keep anthropic tool schemas typed after composition strip ([#753](https://github.com/matthewyjiang/rho/issues/753)) ([207e74c](https://github.com/matthewyjiang/rho/commit/207e74cc577d4c7c905f9bcf6b6b49e7153c9db5))
* **providers:** keep prompt-cache hits across tool turns ([#1040](https://github.com/matthewyjiang/rho/issues/1040)) ([e139d99](https://github.com/matthewyjiang/rho/commit/e139d99e6abb4e0ee9315305958e357da3afe715))
* **providers:** restore models.dev metadata for catalog = "openrouter" ([#987](https://github.com/matthewyjiang/rho/issues/987)) ([e8fb9f1](https://github.com/matthewyjiang/rho/commit/e8fb9f16d17038168fcae7701c13fa03123722d4))
* **providers:** retry codex server_is_overloaded as unavailable ([#641](https://github.com/matthewyjiang/rho/issues/641)) ([9bb2c12](https://github.com/matthewyjiang/rho/commit/9bb2c124c758a2ee6bc4b8deb8d8b502f6145ff7)), closes [#639](https://github.com/matthewyjiang/rho/issues/639)
* **providers:** retry empty assistant completions ([b50aa7b](https://github.com/matthewyjiang/rho/commit/b50aa7b5968cf9ab38fa1c10d1a26666f48332ac))
* **providers:** say why a transport request failed ([#1036](https://github.com/matthewyjiang/rho/issues/1036)) ([79fd9c1](https://github.com/matthewyjiang/rho/commit/79fd9c1d2c72fd76fab03dc5f41ac9342f5b2028))
* **providers:** send prompt_cache_key on openai-compatible chat ([#1007](https://github.com/matthewyjiang/rho/issues/1007)) ([5c10feb](https://github.com/matthewyjiang/rho/commit/5c10feb8331e20543967128200ce5f4c09ae271b))
* **providers:** source Meta Muse Spark reasoning from models.dev ([#758](https://github.com/matthewyjiang/rho/issues/758)) ([a11eea0](https://github.com/matthewyjiang/rho/commit/a11eea0756cedfd2f1bb879603355c28a9c4a037))
* **providers:** stop inflated and deflated TPS for reasoning models ([#890](https://github.com/matthewyjiang/rho/issues/890)) ([a2c673d](https://github.com/matthewyjiang/rho/commit/a2c673dc48743e77689a67e4852fb6d3d094bc47))
* **providers:** stop model-id hosts inheriting builtin reasoning ([#1018](https://github.com/matthewyjiang/rho/issues/1018)) ([05acadd](https://github.com/matthewyjiang/rho/commit/05acadd28fc9058d10d13b029785f6fa53dfe36e))
* **providers:** surface rate-limit reset time and /limits pointer ([#733](https://github.com/matthewyjiang/rho/issues/733)) ([b9371fc](https://github.com/matthewyjiang/rho/commit/b9371fc69fb9b195f9f400d872195c91f031a6b2))
* **sdk:** recover failed 1.17.1 release packaging ([#587](https://github.com/matthewyjiang/rho/issues/587)) ([224189e](https://github.com/matthewyjiang/rho/commit/224189e2d4fc2ec5f23cb88d80065d82c91ef40b))
* **sdk:** recover failed 1.32.0 release packaging ([#792](https://github.com/matthewyjiang/rho/issues/792)) ([a782145](https://github.com/matthewyjiang/rho/commit/a782145820f2924a47140f9e8cd8e3cbd13be8a3))
* **tools:** allow file paths outside workspace ([#537](https://github.com/matthewyjiang/rho/issues/537)) ([8a3cc24](https://github.com/matthewyjiang/rho/commit/8a3cc24468e89bb509fefbefced738b706b1e43d))
* **tools:** scrub provider credential env vars from child processes ([#502](https://github.com/matthewyjiang/rho/issues/502)) ([6d66913](https://github.com/matthewyjiang/rho/commit/6d669135caa7aa160f8c81c109f0c99736b70e63))
* **tui:** lead approval prompts with the command ([#846](https://github.com/matthewyjiang/rho/issues/846)) ([413063c](https://github.com/matthewyjiang/rho/commit/413063c9d169e10ca369d83172fbbb952619f07c))
* **tui:** let you type while compact runs on the main loop ([#957](https://github.com/matthewyjiang/rho/issues/957)) ([07ef7c1](https://github.com/matthewyjiang/rho/commit/07ef7c14719427e4a77a23056761ca6f7532954f))
* **tui:** render narrow mermaid flowcharts and explain fallbacks ([#565](https://github.com/matthewyjiang/rho/issues/565)) ([0bf7ad7](https://github.com/matthewyjiang/rho/commit/0bf7ad719fa32d00bc6d1bc7857307032fd9f1f6))
* **tui:** reuse tool stream previews and allow codex parallel tools ([#566](https://github.com/matthewyjiang/rho/issues/566)) ([fa0074a](https://github.com/matthewyjiang/rho/commit/fa0074ae125972ac533ae09b30915f7e479674bd))
* **tui:** show codex fast mode and report tier fallback ([#663](https://github.com/matthewyjiang/rho/issues/663)) ([177043f](https://github.com/matthewyjiang/rho/commit/177043f5022a1798ae45b0d987e6c6ceaf470d1c))
* **tui:** show hosted x_search tool cards ([#662](https://github.com/matthewyjiang/rho/issues/662)) ([4381667](https://github.com/matthewyjiang/rho/commit/438166754b79645d31b4fcefd92b3ea665567c94))
* **tui:** sort slash commands and provider pickers alphabetically ([#498](https://github.com/matthewyjiang/rho/issues/498)) ([0e2c16c](https://github.com/matthewyjiang/rho/commit/0e2c16cd9b5ac6b5c9c28259a09c0428f64a72ab))
* **tui:** stop openai-compatible cost jumping on submit ([#1008](https://github.com/matthewyjiang/rho/issues/1008)) ([51f881f](https://github.com/matthewyjiang/rho/commit/51f881f68d663b1d15a0b280f0fef76cbcf9a8ba))
* **usage:** normalize cache write token accounting ([#511](https://github.com/matthewyjiang/rho/issues/511)) ([4e15982](https://github.com/matthewyjiang/rho/commit/4e15982a1e6f4738d40611d77c721ac26051bfda))
* **xai:** add grok-4.6 to the static model allowlist ([#882](https://github.com/matthewyjiang/rho/issues/882)) ([52ebd71](https://github.com/matthewyjiang/rho/commit/52ebd716456edcd9bd41d44d35afc7fc283cb31c))
* **xai:** keep optional grok Off as wire none ([#883](https://github.com/matthewyjiang/rho/issues/883)) ([e92f0a9](https://github.com/matthewyjiang/rho/commit/e92f0a96d5d53e61d295f8ac5be4a887fcb0a8f5))


### Performance Improvements

* cut hot-path costs in grep, session persistence, and live TUI rendering ([#1027](https://github.com/matthewyjiang/rho/issues/1027)) ([9cf4ad7](https://github.com/matthewyjiang/rho/commit/9cf4ad73149ebcaffbe760481618cac9bb02a061))
* **providers:** avoid cloning message history and batch SQLite model metadata caching ([#929](https://github.com/matthewyjiang/rho/issues/929)) ([e40926c](https://github.com/matthewyjiang/rho/commit/e40926c4449051c23340dca5fd9afe436d22d3dc))
* **providers:** eliminate LineDecoder per-chunk compaction, SIMD-accelerate newlines, and optimize Gemini SSE decoder ([#931](https://github.com/matthewyjiang/rho/issues/931)) ([76957a5](https://github.com/matthewyjiang/rho/commit/76957a55b4d475a718d78f3c109893d1bd6d6cce))
* **providers:** stop building a 40 MB JSON tree on catalog hydrate ([#971](https://github.com/matthewyjiang/rho/issues/971)) ([611fb08](https://github.com/matthewyjiang/rho/commit/611fb08bbfd93031135b35f0cd26cd0919e4032e))
* **tls:** drop OpenSSL and run rustls+ring everywhere ([#1061](https://github.com/matthewyjiang/rho/issues/1061)) ([3ab2016](https://github.com/matthewyjiang/rho/commit/3ab20166d06d805a9554786904dc16ec2544a2c7))
* **tui:** paint the first frame before MCP connect and other startup tails ([#948](https://github.com/matthewyjiang/rho/issues/948)) ([cdc1bbf](https://github.com/matthewyjiang/rho/commit/cdc1bbfeabd93bf2bf5b615911048a2eebb6a947))
* **tui:** stop keeping a second transcript after resume ([#965](https://github.com/matthewyjiang/rho/issues/965)) ([52fd5c6](https://github.com/matthewyjiang/rho/commit/52fd5c68457c9114d258148c2ea8c10e86b70e4e))


### Code Refactoring

* pay down all NEXT_MAJOR debt for the next major, net -986 lines ([#1062](https://github.com/matthewyjiang/rho/issues/1062)) ([0e17bdb](https://github.com/matthewyjiang/rho/commit/0e17bdb5e9fa21440fffbbe00171830ac0d1d3c2))
* **providers:** own HTTP transport errors and collapse reqwest onto 0.13 ([#1060](https://github.com/matthewyjiang/rho/issues/1060)) ([701dd29](https://github.com/matthewyjiang/rho/commit/701dd297d1b3e17df55f9dbf6f13e9c2a1d0ccb5))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 5.0.0 to 5.1.0

## [2.0.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v1.10.0...rho-providers-v2.0.0) (2026-08-27)


### ⚠ BREAKING CHANGES

* rho-sdk removes RunEvent::ProviderActivity and the PROVIDER_ACTIVITY_* constants, collapses ProviderStreamResetReason retryable variants into RetryableFailure { kind, retry_after }, removes ModelCallMetrics::output_tokens_per_second, adds revision to RunEvent::Failed, folds ContextEstimated into StepStarted, and replaces the stringly generation-output-token carriers with a typed ModelCallMetrics::generation_output_tokens metric and ModelEvent::GenerationOutputTokens variant. rho-providers adds ProviderId::OpenAiCompatible for config-defined hosts, folds CustomProviderOptions into CustomProviderSpec (removing the _with_lookup/ _with_options funnels), makes providers() include custom hosts (removing visible_providers), removes deprecated registry API-base re-exports and ProviderRuntime::same_family, and drops the CredentialStore parameter from OpenAiProvider::new_with_identity. rho-tools removes the edit_file tool-name alias, the write_file frontmatter alias, and the EditToolKind type alias.
* **providers:** own HTTP transport errors and collapse reqwest onto 0.13 ([#1060](https://github.com/matthewyjiang/rho/issues/1060))

### Features

* **providers:** add MiniMax as a first-party Anthropic-compatible host ([#1059](https://github.com/matthewyjiang/rho/issues/1059)) ([aa71132](https://github.com/matthewyjiang/rho/commit/aa7113215ed9601dd9bf74241a031febd9ee2c85))


### Bug Fixes

* **ci:** repair macOS stdin guard and supervised approval PTY smoke ([#1055](https://github.com/matthewyjiang/rho/issues/1055)) ([8b6654f](https://github.com/matthewyjiang/rho/commit/8b6654ff86b34cd4f2a41d11520085f0a1ea5c01))


### Performance Improvements

* **tls:** drop OpenSSL and run rustls+ring everywhere ([#1061](https://github.com/matthewyjiang/rho/issues/1061)) ([3ab2016](https://github.com/matthewyjiang/rho/commit/3ab20166d06d805a9554786904dc16ec2544a2c7))


### Code Refactoring

* pay down all NEXT_MAJOR debt for the next major, net -986 lines ([#1062](https://github.com/matthewyjiang/rho/issues/1062)) ([0e17bdb](https://github.com/matthewyjiang/rho/commit/0e17bdb5e9fa21440fffbbe00171830ac0d1d3c2))
* **providers:** own HTTP transport errors and collapse reqwest onto 0.13 ([#1060](https://github.com/matthewyjiang/rho/issues/1060)) ([701dd29](https://github.com/matthewyjiang/rho/commit/701dd297d1b3e17df55f9dbf6f13e9c2a1d0ccb5))

## [1.10.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v1.9.1...rho-providers-v1.10.0) (2026-08-25)


### Features

* **attach:** show reasoning level next to model and provider ([#1044](https://github.com/matthewyjiang/rho/issues/1044)) ([2b1f912](https://github.com/matthewyjiang/rho/commit/2b1f912e1233b5769e250a4bf53538661afa9126))
* **providers:** let custom hosts speak OpenAI Responses ([#1041](https://github.com/matthewyjiang/rho/issues/1041)) ([381383d](https://github.com/matthewyjiang/rho/commit/381383d9f5f5d13746e23518d152075b63e6128d))


### Bug Fixes

* **providers:** keep prompt-cache hits across tool turns ([#1040](https://github.com/matthewyjiang/rho/issues/1040)) ([e139d99](https://github.com/matthewyjiang/rho/commit/e139d99e6abb4e0ee9315305958e357da3afe715))
* **providers:** say why a transport request failed ([#1036](https://github.com/matthewyjiang/rho/issues/1036)) ([79fd9c1](https://github.com/matthewyjiang/rho/commit/79fd9c1d2c72fd76fab03dc5f41ac9342f5b2028))


### Performance Improvements

* cut hot-path costs in grep, session persistence, and live TUI rendering ([#1027](https://github.com/matthewyjiang/rho/issues/1027)) ([9cf4ad7](https://github.com/matthewyjiang/rho/commit/9cf4ad73149ebcaffbe760481618cac9bb02a061))

## [1.9.1](https://github.com/matthewyjiang/rho/compare/rho-providers-v1.9.0...rho-providers-v1.9.1) (2026-08-21)


### Bug Fixes

* **providers:** stop model-id hosts inheriting builtin reasoning ([#1018](https://github.com/matthewyjiang/rho/issues/1018)) ([05acadd](https://github.com/matthewyjiang/rho/commit/05acadd28fc9058d10d13b029785f6fa53dfe36e))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 4.1.1 to 4.2.0

## [1.9.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v1.8.0...rho-providers-v1.9.0) (2026-08-20)


### Features

* **providers:** look up models.dev from custom host model ids ([#1004](https://github.com/matthewyjiang/rho/issues/1004)) ([da477da](https://github.com/matthewyjiang/rho/commit/da477da84b401f3bc2b299e481851dfd5278aded))
* **tui:** watch subagents in the same terminal ([#1002](https://github.com/matthewyjiang/rho/issues/1002)) ([966f3e8](https://github.com/matthewyjiang/rho/commit/966f3e8315f8d2c39f91ef31577aa4b81f3a1e80))


### Bug Fixes

* **providers:** drop flaky catalog invalidate readiness test ([#1006](https://github.com/matthewyjiang/rho/issues/1006)) ([8ba4f27](https://github.com/matthewyjiang/rho/commit/8ba4f27b203c268797f82eb0bd79845b0b412a08))
* **providers:** send prompt_cache_key on openai-compatible chat ([#1007](https://github.com/matthewyjiang/rho/issues/1007)) ([5c10feb](https://github.com/matthewyjiang/rho/commit/5c10feb8331e20543967128200ce5f4c09ae271b))
* **tui:** stop openai-compatible cost jumping on submit ([#1008](https://github.com/matthewyjiang/rho/issues/1008)) ([51f881f](https://github.com/matthewyjiang/rho/commit/51f881f68d663b1d15a0b280f0fef76cbcf9a8ba))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 4.1.0 to 4.1.1

## [1.8.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v1.7.0...rho-providers-v1.8.0) (2026-08-18)


### Features

* **providers:** read Ollama context and thinking from native tags ([#993](https://github.com/matthewyjiang/rho/issues/993)) ([dfd0f01](https://github.com/matthewyjiang/rho/commit/dfd0f0145ac26a34365f16446bc924ef1de125b5))
* **providers:** set up ollama through /login instead of first-run defaults ([#994](https://github.com/matthewyjiang/rho/issues/994)) ([1fbe5f8](https://github.com/matthewyjiang/rho/commit/1fbe5f853d9f9b8f02251b5e9dbad2258e82a20c))
* **tui:** cycle pinned models without opening the catalogue ([#988](https://github.com/matthewyjiang/rho/issues/988)) ([c0d0292](https://github.com/matthewyjiang/rho/commit/c0d029261852a91ae24ec5ced355de8ef7c876f9))


### Bug Fixes

* **providers:** restore models.dev metadata for catalog = "openrouter" ([#987](https://github.com/matthewyjiang/rho/issues/987)) ([e8fb9f1](https://github.com/matthewyjiang/rho/commit/e8fb9f16d17038168fcae7701c13fa03123722d4))

## [1.7.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v1.6.1...rho-providers-v1.7.0) (2026-08-18)


### Features

* **providers:** let /login add custom hosts that work with CLIProxyAPI ([#984](https://github.com/matthewyjiang/rho/issues/984)) ([5ec9a44](https://github.com/matthewyjiang/rho/commit/5ec9a445db5ff9c47cc814d2cbd282172c827a5a))

## [1.6.1](https://github.com/matthewyjiang/rho/compare/rho-providers-v1.6.0...rho-providers-v1.6.1) (2026-08-17)


### Performance Improvements

* **providers:** stop building a 40 MB JSON tree on catalog hydrate ([#971](https://github.com/matthewyjiang/rho/issues/971)) ([611fb08](https://github.com/matthewyjiang/rho/commit/611fb08bbfd93031135b35f0cd26cd0919e4032e))

## [1.6.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v1.5.0...rho-providers-v1.6.0) (2026-08-17)


### Features

* **xai:** let grok generate and edit images in the conversation ([#967](https://github.com/matthewyjiang/rho/issues/967)) ([47c03c1](https://github.com/matthewyjiang/rho/commit/47c03c1d2b13864d32a69b27c21da4db54572e0e))


### Bug Fixes

* **models:** stop clamping GPT-5.5 and GPT-5.6 context to 272k ([#966](https://github.com/matthewyjiang/rho/issues/966)) ([c5984e5](https://github.com/matthewyjiang/rho/commit/c5984e5d04d6f4ab1d24c250cb6b2e74c4362187))


### Performance Improvements

* **tui:** stop keeping a second transcript after resume ([#965](https://github.com/matthewyjiang/rho/issues/965)) ([52fd5c6](https://github.com/matthewyjiang/rho/commit/52fd5c68457c9114d258148c2ea8c10e86b70e4e))

## [1.5.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v1.4.0...rho-providers-v1.5.0) (2026-08-16)


### Features

* **tui:** pick running subagents by title instead of run id ([#950](https://github.com/matthewyjiang/rho/issues/950)) ([dffd205](https://github.com/matthewyjiang/rho/commit/dffd2053eb4d22bc0b86d364c31fc44c8317667d))


### Bug Fixes

* **tui:** let you type while compact runs on the main loop ([#957](https://github.com/matthewyjiang/rho/issues/957)) ([07ef7c1](https://github.com/matthewyjiang/rho/commit/07ef7c14719427e4a77a23056761ca6f7532954f))


### Performance Improvements

* **tui:** paint the first frame before MCP connect and other startup tails ([#948](https://github.com/matthewyjiang/rho/issues/948)) ([cdc1bbf](https://github.com/matthewyjiang/rho/commit/cdc1bbfeabd93bf2bf5b615911048a2eebb6a947))

## [1.4.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v1.3.1...rho-providers-v1.4.0) (2026-08-15)


### Features

* **tui:** lift tool-card text on hover in main TUI and attach ([#928](https://github.com/matthewyjiang/rho/issues/928)) ([344f79a](https://github.com/matthewyjiang/rho/commit/344f79a49cf5c4fa754c87a18d6b53b34bcffe5d))
* **tui:** show live background processes in the activity rail ([#935](https://github.com/matthewyjiang/rho/issues/935)) ([f396b72](https://github.com/matthewyjiang/rho/commit/f396b72542abf17c2ef108c91bfa04351125031a))


### Performance Improvements

* **providers:** avoid cloning message history and batch SQLite model metadata caching ([#929](https://github.com/matthewyjiang/rho/issues/929)) ([e40926c](https://github.com/matthewyjiang/rho/commit/e40926c4449051c23340dca5fd9afe436d22d3dc))
* **providers:** eliminate LineDecoder per-chunk compaction, SIMD-accelerate newlines, and optimize Gemini SSE decoder ([#931](https://github.com/matthewyjiang/rho/issues/931)) ([76957a5](https://github.com/matthewyjiang/rho/commit/76957a55b4d475a718d78f3c109893d1bd6d6cce))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 4.0.0 to 4.0.1

## [1.3.1](https://github.com/matthewyjiang/rho/compare/rho-providers-v1.3.0...rho-providers-v1.3.1) (2026-08-14)


### Bug Fixes

* **providers:** compile openai-compatible hosts in release builds ([#917](https://github.com/matthewyjiang/rho/issues/917)) ([4625ab8](https://github.com/matthewyjiang/rho/commit/4625ab8151b348575bdc951af3ac08190ed868d5))

## [1.3.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v1.2.1...rho-providers-v1.3.0) (2026-08-14)


### Features

* **providers:** sign in to OpenCode Go and use its models ([#913](https://github.com/matthewyjiang/rho/issues/913)) ([db501a6](https://github.com/matthewyjiang/rho/commit/db501a6ab5b64c44114d6ecf1a1bf3a75ac597b6))


### Bug Fixes

* **anthropic:** derive reasoning levels from models api capabilities ([#907](https://github.com/matthewyjiang/rho/issues/907)) ([f057529](https://github.com/matthewyjiang/rho/commit/f057529128be880c640e5dd9b5d5e42071eed792))
* **providers:** retry empty assistant completions ([b50aa7b](https://github.com/matthewyjiang/rho/commit/b50aa7b5968cf9ab38fa1c10d1a26666f48332ac))

## [1.2.1](https://github.com/matthewyjiang/rho/compare/rho-providers-v1.2.0...rho-providers-v1.2.1) (2026-08-14)


### Bug Fixes

* **anthropic:** stop opus 5 from sending thinking.type.enabled ([#904](https://github.com/matthewyjiang/rho/issues/904)) ([d76a398](https://github.com/matthewyjiang/rho/commit/d76a3984d37d299850de6fabf9d7135c047c137c))
* **claude-cli:** keep Auto dontAsk on the bound tool set ([#903](https://github.com/matthewyjiang/rho/issues/903)) ([fb2de07](https://github.com/matthewyjiang/rho/commit/fb2de0793939ce4034303718efadb03fba858ab9))

## [1.2.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v1.1.1...rho-providers-v1.2.0) (2026-08-13)


### Features

* **permission:** screen Auto requests with a two-stage classifier ([#893](https://github.com/matthewyjiang/rho/issues/893)) ([4149f11](https://github.com/matthewyjiang/rho/commit/4149f1157aa2c8ee10561a21a919a0e530b8f3cc))
* **providers:** let config name openai-compatible hosts ([#888](https://github.com/matthewyjiang/rho/issues/888)) ([a87649a](https://github.com/matthewyjiang/rho/commit/a87649a9e76332f53f125c52e7eccd8a14bc14f1))


### Bug Fixes

* **providers:** stop inflated and deflated TPS for reasoning models ([#890](https://github.com/matthewyjiang/rho/issues/890)) ([a2c673d](https://github.com/matthewyjiang/rho/commit/a2c673dc48743e77689a67e4852fb6d3d094bc47))

## [1.1.1](https://github.com/matthewyjiang/rho/compare/rho-providers-v1.1.0...rho-providers-v1.1.1) (2026-08-12)


### Bug Fixes

* **xai:** add grok-4.6 to the static model allowlist ([#882](https://github.com/matthewyjiang/rho/issues/882)) ([52ebd71](https://github.com/matthewyjiang/rho/commit/52ebd716456edcd9bd41d44d35afc7fc283cb31c))
* **xai:** keep optional grok Off as wire none ([#883](https://github.com/matthewyjiang/rho/issues/883)) ([e92f0a9](https://github.com/matthewyjiang/rho/commit/e92f0a96d5d53e61d295f8ac5be4a887fcb0a8f5))

## [1.1.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v1.0.0...rho-providers-v1.1.0) (2026-08-12)


### Features

* **permission:** rename Auto to Bypass and add classifier Auto ([#870](https://github.com/matthewyjiang/rho/issues/870)) ([3192daa](https://github.com/matthewyjiang/rho/commit/3192daa713f7202f44727ec4acb83d0c646d1286))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 3.1.0 to 4.0.0

## [1.0.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.21.0...rho-providers-v1.0.0) (2026-08-11)


### ⚠ BREAKING CHANGES

* **xai:** ModelEvent::WebSearch and RunEvent::WebSearch now carry a name field so hosts can distinguish web_search from x_search.

### Features

* add advisor mode with a selectable advisor model ([#752](https://github.com/matthewyjiang/rho/issues/752)) ([13c1ebb](https://github.com/matthewyjiang/rho/commit/13c1ebb89edfde2924ee760c7621b099fd510708))
* **agents:** add Claude Code subagent runtime ([#541](https://github.com/matthewyjiang/rho/issues/541)) ([c1385ec](https://github.com/matthewyjiang/rho/commit/c1385ecae9b2eb967ae73ecc09c20cc80bc63479))
* **agents:** allow pinning auth profiles on rho agents ([#781](https://github.com/matthewyjiang/rho/issues/781)) ([3e1f691](https://github.com/matthewyjiang/rho/commit/3e1f691e693dd93bf888cb5c3eb3093a7169525a))
* **agents:** move background-run contract into tool descriptions ([#405](https://github.com/matthewyjiang/rho/issues/405)) ([b75d0fa](https://github.com/matthewyjiang/rho/commit/b75d0fac659cd85a5469ce962e2bd026c673e288))
* **auth:** add active auth mode switcher ([#609](https://github.com/matthewyjiang/rho/issues/609)) ([a2b0f68](https://github.com/matthewyjiang/rho/commit/a2b0f68f71033ca6f8594a35368a79b2388916ca))
* **auth:** add configurable credential storage ([#478](https://github.com/matthewyjiang/rho/issues/478)) ([e778eda](https://github.com/matthewyjiang/rho/commit/e778edab71ec7e3c2f21137760f53bd0b8089469))
* **auth:** add OpenRouter OAuth login ([#472](https://github.com/matthewyjiang/rho/issues/472)) ([42af8e7](https://github.com/matthewyjiang/rho/commit/42af8e7a95bc1d16245f89dd1ebe74e6c4f56b7b))
* **cli:** add structured run output ([#467](https://github.com/matthewyjiang/rho/issues/467)) ([c4088bb](https://github.com/matthewyjiang/rho/commit/c4088bb03ef0e7e1b69de5e671773399755fe07b))
* **config:** mid-session edit tool, advisor, and auto preference ([#840](https://github.com/matthewyjiang/rho/issues/840)) ([423d026](https://github.com/matthewyjiang/rho/commit/423d02690edee36a6dc692ac25d8fd9013d33139))
* **openai:** add fast mode ([#610](https://github.com/matthewyjiang/rho/issues/610)) ([8c5cd6d](https://github.com/matthewyjiang/rho/commit/8c5cd6d19e1758b85fc25c345769e49426f10ad0))
* **prompt:** tell the agent which model runs it, its subagents, and the advisor ([#860](https://github.com/matthewyjiang/rho/issues/860)) ([d18c377](https://github.com/matthewyjiang/rho/commit/d18c3774a20657cc1214e2936251cc993b69dd14))
* **providers:** add Meta Model API and collapse provider registration ([#755](https://github.com/matthewyjiang/rho/issues/755)) ([b41ef92](https://github.com/matthewyjiang/rho/commit/b41ef92dcbeeba12351df4711f4817761fda0a79))
* **providers:** add native Google Gemini support ([#430](https://github.com/matthewyjiang/rho/issues/430)) ([34ef307](https://github.com/matthewyjiang/rho/commit/34ef3076d08afb9b1261973318e2173a7d14a613))
* **providers:** add Ollama Cloud API provider ([#597](https://github.com/matthewyjiang/rho/issues/597)) ([f6a62dd](https://github.com/matthewyjiang/rho/commit/f6a62ddb8c77bae1f6ba386328b79db625ec1e5d))
* **providers:** add Ollama support ([#466](https://github.com/matthewyjiang/rho/issues/466)) ([3a5a6d2](https://github.com/matthewyjiang/rho/commit/3a5a6d2fbf9fddcd87fbbb996e22438436a87823))
* **providers:** add Poolside API platform ([#483](https://github.com/matthewyjiang/rho/issues/483)) ([4684de7](https://github.com/matthewyjiang/rho/commit/4684de700f4312a90fa6d3173343a1dcfe7ef44d))
* **providers:** add Qwen Token Plan OpenAI-compatible provider ([#738](https://github.com/matthewyjiang/rho/issues/738)) ([6aa6df2](https://github.com/matthewyjiang/rho/commit/6aa6df2e812674b721bedd3b65c7c2cdb359a1e4))
* **providers:** add xAI server-side context compaction ([#542](https://github.com/matthewyjiang/rho/issues/542)) ([2d43f13](https://github.com/matthewyjiang/rho/commit/2d43f134669414b3d9b7332a4c9d17aaa1346d9f))
* **providers:** use OpenAI server-side compaction for codex and api-key ([#514](https://github.com/matthewyjiang/rho/issues/514)) ([b18eadd](https://github.com/matthewyjiang/rho/commit/b18eadd6752de2945361cd59a60ffc4cc7b807ad))
* **providers:** use provider-reported costs ([#455](https://github.com/matthewyjiang/rho/issues/455)) ([27a8c27](https://github.com/matthewyjiang/rho/commit/27a8c277b56a36a5c3da4e77041978db601f7a44))
* **questionnaire:** support choice descriptions ([#510](https://github.com/matthewyjiang/rho/issues/510)) ([066899c](https://github.com/matthewyjiang/rho/commit/066899c2ad12ca23c2b7772de4b0a6a3c6161497))
* readmes for extracted library crates ([#388](https://github.com/matthewyjiang/rho/issues/388)) ([92c234d](https://github.com/matthewyjiang/rho/commit/92c234d6ef15ff85f7b68cb31ebdb479cb81f022))
* **sdk:** execute independent tool calls concurrently ([#459](https://github.com/matthewyjiang/rho/issues/459)) ([0bb5a83](https://github.com/matthewyjiang/rho/commit/0bb5a830adc191d09ab40726577483c72cecf74f))
* **subagents:** add parent-child plain-text messaging for Rho runtime ([#852](https://github.com/matthewyjiang/rho/issues/852)) ([dd25d8e](https://github.com/matthewyjiang/rho/commit/dd25d8e3e48fd531e777e31fcad9c948a2a9ebfe))
* **subagents:** route background questionnaires to parent ([#539](https://github.com/matthewyjiang/rho/issues/539)) ([e0cab31](https://github.com/matthewyjiang/rho/commit/e0cab3182e9fc833fbf304c7dad5714f73b89952))
* **tools:** replace edit_file with codex-style apply_patch ([#653](https://github.com/matthewyjiang/rho/issues/653)) ([eef1555](https://github.com/matthewyjiang/rho/commit/eef155521c5492b9c7f34507e82b6b7f46b896a8))
* **tui:** include subagent costs in status and info ([#548](https://github.com/matthewyjiang/rho/issues/548)) ([9517f00](https://github.com/matthewyjiang/rho/commit/9517f0012dd2001213fd10294287f8a0739e5d2c))
* **tui:** open or copy subagent attach from the activity rail ([#552](https://github.com/matthewyjiang/rho/issues/552)) ([95e4ca6](https://github.com/matthewyjiang/rho/commit/95e4ca698ab92f858587356ba16e29476bcfd972))
* **tui:** show model output token rate ([#623](https://github.com/matthewyjiang/rho/issues/623)) ([a5aa688](https://github.com/matthewyjiang/rho/commit/a5aa688686d9f4f08d064462ccfa4fd542aa979d))
* **tui:** stream apply_patch diff cards ([#657](https://github.com/matthewyjiang/rho/issues/657)) ([e2c932e](https://github.com/matthewyjiang/rho/commit/e2c932e377f15ddfaab1e4700aa7d6f4e8ed0417))
* **tui:** unify tool transcript cards as Call + Children ([#586](https://github.com/matthewyjiang/rho/issues/586)) ([ce52cdd](https://github.com/matthewyjiang/rho/commit/ce52cddb6dbf0ac1b2878b6f3bd468a87547f8fa))
* **web:** prefer hosted search with backup provider config ([#649](https://github.com/matthewyjiang/rho/issues/649)) ([2e136e9](https://github.com/matthewyjiang/rho/commit/2e136e9025ebc318f7fac5da8e45a3134d785430))
* **xai:** support hosted x_search tool ([#647](https://github.com/matthewyjiang/rho/issues/647)) ([cd0c897](https://github.com/matthewyjiang/rho/commit/cd0c897570376cf39d2d99b40c58c55b22fc6133))


### Bug Fixes

* **agents:** yield while background work completes ([#396](https://github.com/matthewyjiang/rho/issues/396)) ([d54e9f3](https://github.com/matthewyjiang/rho/commit/d54e9f34d794f33bb493a3f0077582c6d37c4148))
* **auth:** prefer credential-backed auth and fix Ollama Cloud reasoning ([#619](https://github.com/matthewyjiang/rho/issues/619)) ([1a57f6f](https://github.com/matthewyjiang/rho/commit/1a57f6f24292b63a6ba4ba314843c2fb308792cf))
* **auth:** restore ollama device test key dir on unwind and isolate temp dir ([#621](https://github.com/matthewyjiang/rho/issues/621)) ([d2a345d](https://github.com/matthewyjiang/rho/commit/d2a345df56b1ae815007829a04cc21172500530d))
* **auth:** stop waiting for Ollama device callback ([#616](https://github.com/matthewyjiang/rho/issues/616)) ([54288d2](https://github.com/matthewyjiang/rho/commit/54288d28f7bcc68a36f0424e5de6c28e470fb479))
* **ci:** sync released tool dependency versions ([#391](https://github.com/matthewyjiang/rho/issues/391)) ([fc78948](https://github.com/matthewyjiang/rho/commit/fc78948953a790dcf6a8f783e67748cae0dd61dc))
* exclude reasoning tokens from throughput ([#819](https://github.com/matthewyjiang/rho/issues/819)) ([d261b5b](https://github.com/matthewyjiang/rho/commit/d261b5b35bfb119f49a81d83b33ca06b62b383e7))
* **kimi:** use provider-native K3 reasoning ([#402](https://github.com/matthewyjiang/rho/issues/402)) ([5453cdc](https://github.com/matthewyjiang/rho/commit/5453cdc5c78df2b11b3e5bbab4ea96c5fba635d9))
* **models:** reduce GPT-5.6 Codex context window ([#470](https://github.com/matthewyjiang/rho/issues/470)) ([2cf9cd6](https://github.com/matthewyjiang/rho/commit/2cf9cd6a74a1ab28798e08340b7ec2c731aab4f0))
* **openai:** align Codex Responses wire contracts ([#644](https://github.com/matthewyjiang/rho/issues/644)) ([76cf855](https://github.com/matthewyjiang/rho/commit/76cf8554c390dfa112801016f2c05bd929c35eee))
* **openai:** handle terminal Codex websocket events ([#421](https://github.com/matthewyjiang/rho/issues/421)) ([c7fb4cd](https://github.com/matthewyjiang/rho/commit/c7fb4cdc1ae5db0ddb78589f03878643fa3df79d))
* **openai:** retry empty websocket responses ([#476](https://github.com/matthewyjiang/rho/issues/476)) ([04f3844](https://github.com/matthewyjiang/rho/commit/04f3844c79118e227b28bfee39b7af3f7c55b45e))
* **openai:** route gpt-5.6 Codex models through standard Responses ([#651](https://github.com/matthewyjiang/rho/issues/651)) ([219b9f5](https://github.com/matthewyjiang/rho/commit/219b9f593a42858bdbd47cac7d23ce224b81b84c))
* **poolside:** publish final stream usage snapshot ([#516](https://github.com/matthewyjiang/rho/issues/516)) ([d51ebab](https://github.com/matthewyjiang/rho/commit/d51ebabcc4823ef11b21b8fadecd6625956146d2))
* **prompt:** wait for catalog names before model labels ([#863](https://github.com/matthewyjiang/rho/issues/863)) ([71fa544](https://github.com/matthewyjiang/rho/commit/71fa544e86e5dd046b898be76632996d92915c19))
* **providers:** disable parallel tools on codex responses lite ([#583](https://github.com/matthewyjiang/rho/issues/583)) ([84ca3f5](https://github.com/matthewyjiang/rho/commit/84ca3f5ff0e6d535f40ebf92594e5c60df70a711))
* **providers:** enrich empty SSE content diagnostic ([#684](https://github.com/matthewyjiang/rho/issues/684)) ([79e4d48](https://github.com/matthewyjiang/rho/commit/79e4d48c735de05e1ceccde7cd3ae72a8e31e62f))
* **providers:** keep anthropic tool schemas typed after composition strip ([#753](https://github.com/matthewyjiang/rho/issues/753)) ([207e74c](https://github.com/matthewyjiang/rho/commit/207e74cc577d4c7c905f9bcf6b6b49e7153c9db5))
* **providers:** retry codex server_is_overloaded as unavailable ([#641](https://github.com/matthewyjiang/rho/issues/641)) ([9bb2c12](https://github.com/matthewyjiang/rho/commit/9bb2c124c758a2ee6bc4b8deb8d8b502f6145ff7)), closes [#639](https://github.com/matthewyjiang/rho/issues/639)
* **providers:** retry transient Gemini finish reasons instead of failing permanently ([#449](https://github.com/matthewyjiang/rho/issues/449)) ([041ea9d](https://github.com/matthewyjiang/rho/commit/041ea9deb6a98f4b1181d63f246d8ecc6b117609))
* **providers:** source Meta Muse Spark reasoning from models.dev ([#758](https://github.com/matthewyjiang/rho/issues/758)) ([a11eea0](https://github.com/matthewyjiang/rho/commit/a11eea0756cedfd2f1bb879603355c28a9c4a037))
* **providers:** surface rate-limit reset time and /limits pointer ([#733](https://github.com/matthewyjiang/rho/issues/733)) ([b9371fc](https://github.com/matthewyjiang/rho/commit/b9371fc69fb9b195f9f400d872195c91f031a6b2))
* **release:** align agent tools dependencies ([#408](https://github.com/matthewyjiang/rho/issues/408)) ([ba07a4f](https://github.com/matthewyjiang/rho/commit/ba07a4ff95a19abef4898b8c9e410811f4ca9fcc))
* **release:** align dependent tool versions ([#426](https://github.com/matthewyjiang/rho/issues/426)) ([7b9ea52](https://github.com/matthewyjiang/rho/commit/7b9ea5211419bd600000466a0aab2d3d0405cda8))
* **release:** validate internal crate versions ([#395](https://github.com/matthewyjiang/rho/issues/395)) ([8f90461](https://github.com/matthewyjiang/rho/commit/8f90461f705ac57f1a53370c4f5de3711320c0e6))
* **sdk:** recover failed 1.17.1 release packaging ([#587](https://github.com/matthewyjiang/rho/issues/587)) ([224189e](https://github.com/matthewyjiang/rho/commit/224189e2d4fc2ec5f23cb88d80065d82c91ef40b))
* **sdk:** recover failed 1.32.0 release packaging ([#792](https://github.com/matthewyjiang/rho/issues/792)) ([a782145](https://github.com/matthewyjiang/rho/commit/a782145820f2924a47140f9e8cd8e3cbd13be8a3))
* **sdk:** retry retryable provider failures instead of failing the run ([#401](https://github.com/matthewyjiang/rho/issues/401)) ([b2867da](https://github.com/matthewyjiang/rho/commit/b2867da58eab9636c5e9691fe1de25e669a36dc3))
* **skills:** enforce manual skill invocation ([#453](https://github.com/matthewyjiang/rho/issues/453)) ([4f6f043](https://github.com/matthewyjiang/rho/commit/4f6f043026622fc46a8d93e4ee8b743ccb2a36ea))
* **tools:** allow file paths outside workspace ([#537](https://github.com/matthewyjiang/rho/issues/537)) ([8a3cc24](https://github.com/matthewyjiang/rho/commit/8a3cc24468e89bb509fefbefced738b706b1e43d))
* **tools:** scrub provider credential env vars from child processes ([#502](https://github.com/matthewyjiang/rho/issues/502)) ([6d66913](https://github.com/matthewyjiang/rho/commit/6d669135caa7aa160f8c81c109f0c99736b70e63))
* **tui:** improve agent tool displays ([#413](https://github.com/matthewyjiang/rho/issues/413)) ([062edd0](https://github.com/matthewyjiang/rho/commit/062edd0851848c4fbd7754b47ec5dd588605989f))
* **tui:** lead approval prompts with the command ([#846](https://github.com/matthewyjiang/rho/issues/846)) ([413063c](https://github.com/matthewyjiang/rho/commit/413063c9d169e10ca369d83172fbbb952619f07c))
* **tui:** render narrow mermaid flowcharts and explain fallbacks ([#565](https://github.com/matthewyjiang/rho/issues/565)) ([0bf7ad7](https://github.com/matthewyjiang/rho/commit/0bf7ad719fa32d00bc6d1bc7857307032fd9f1f6))
* **tui:** reuse tool stream previews and allow codex parallel tools ([#566](https://github.com/matthewyjiang/rho/issues/566)) ([fa0074a](https://github.com/matthewyjiang/rho/commit/fa0074ae125972ac533ae09b30915f7e479674bd))
* **tui:** show codex fast mode and report tier fallback ([#663](https://github.com/matthewyjiang/rho/issues/663)) ([177043f](https://github.com/matthewyjiang/rho/commit/177043f5022a1798ae45b0d987e6c6ceaf470d1c))
* **tui:** show hosted x_search tool cards ([#662](https://github.com/matthewyjiang/rho/issues/662)) ([4381667](https://github.com/matthewyjiang/rho/commit/438166754b79645d31b4fcefd92b3ea665567c94))
* **tui:** sort slash commands and provider pickers alphabetically ([#498](https://github.com/matthewyjiang/rho/issues/498)) ([0e2c16c](https://github.com/matthewyjiang/rho/commit/0e2c16cd9b5ac6b5c9c28259a09c0428f64a72ab))
* **tui:** wait for delegated goal work ([#457](https://github.com/matthewyjiang/rho/issues/457)) ([fc6087d](https://github.com/matthewyjiang/rho/commit/fc6087d4dfcbba2f3b82c5c9c0387dc31a59ab0b))
* **usage:** normalize cache write token accounting ([#511](https://github.com/matthewyjiang/rho/issues/511)) ([4e15982](https://github.com/matthewyjiang/rho/commit/4e15982a1e6f4738d40611d77c721ac26051bfda))

## [0.20.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.19.1...rho-providers-v0.20.0) (2026-08-11)


### Features

* **subagents:** add parent-child plain-text messaging for Rho runtime ([#852](https://github.com/matthewyjiang/rho/issues/852)) ([dd25d8e](https://github.com/matthewyjiang/rho/commit/dd25d8e3e48fd531e777e31fcad9c948a2a9ebfe))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 2.1.0 to 3.0.0

## [0.19.1](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.19.0...rho-providers-v0.19.1) (2026-08-10)


### Bug Fixes

* **tui:** lead approval prompts with the command ([#846](https://github.com/matthewyjiang/rho/issues/846)) ([413063c](https://github.com/matthewyjiang/rho/commit/413063c9d169e10ca369d83172fbbb952619f07c))

## [0.19.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.18.2...rho-providers-v0.19.0) (2026-08-10)


### Features

* **config:** mid-session edit tool, advisor, and auto preference ([#840](https://github.com/matthewyjiang/rho/issues/840)) ([423d026](https://github.com/matthewyjiang/rho/commit/423d02690edee36a6dc692ac25d8fd9013d33139))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.18.0 to 2.0.0

## [0.18.2](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.18.1...rho-providers-v0.18.2) (2026-08-08)


### Bug Fixes

* exclude reasoning tokens from throughput ([#819](https://github.com/matthewyjiang/rho/issues/819)) ([d261b5b](https://github.com/matthewyjiang/rho/commit/d261b5b35bfb119f49a81d83b33ca06b62b383e7))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.17.2 to 1.17.3

## [0.18.1](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.18.0...rho-providers-v0.18.1) (2026-08-07)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.17.1 to 1.17.2

## [0.18.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.17.1...rho-providers-v0.18.0) (2026-08-07)


### Features

* **agents:** allow pinning auth profiles on rho agents ([#781](https://github.com/matthewyjiang/rho/issues/781)) ([3e1f691](https://github.com/matthewyjiang/rho/commit/3e1f691e693dd93bf888cb5c3eb3093a7169525a))


### Bug Fixes

* **sdk:** recover failed 1.32.0 release packaging ([#792](https://github.com/matthewyjiang/rho/issues/792)) ([a782145](https://github.com/matthewyjiang/rho/commit/a782145820f2924a47140f9e8cd8e3cbd13be8a3))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.17.0 to 1.17.1

## [0.17.1](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.17.0...rho-providers-v0.17.1) (2026-08-06)


### Bug Fixes

* **providers:** source Meta Muse Spark reasoning from models.dev ([#758](https://github.com/matthewyjiang/rho/issues/758)) ([a11eea0](https://github.com/matthewyjiang/rho/commit/a11eea0756cedfd2f1bb879603355c28a9c4a037))

## [0.17.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.16.1...rho-providers-v0.17.0) (2026-08-06)


### Features

* add advisor mode with a selectable advisor model ([#752](https://github.com/matthewyjiang/rho/issues/752)) ([13c1ebb](https://github.com/matthewyjiang/rho/commit/13c1ebb89edfde2924ee760c7621b099fd510708))
* **providers:** add Meta Model API and collapse provider registration ([#755](https://github.com/matthewyjiang/rho/issues/755)) ([b41ef92](https://github.com/matthewyjiang/rho/commit/b41ef92dcbeeba12351df4711f4817761fda0a79))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.16.0 to 1.17.0

## [0.16.1](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.16.0...rho-providers-v0.16.1) (2026-08-05)


### Bug Fixes

* **providers:** keep anthropic tool schemas typed after composition strip ([#753](https://github.com/matthewyjiang/rho/issues/753)) ([207e74c](https://github.com/matthewyjiang/rho/commit/207e74cc577d4c7c905f9bcf6b6b49e7153c9db5))

## [0.16.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.15.5...rho-providers-v0.16.0) (2026-08-04)


### Features

* **providers:** add Qwen Token Plan OpenAI-compatible provider ([#738](https://github.com/matthewyjiang/rho/issues/738)) ([6aa6df2](https://github.com/matthewyjiang/rho/commit/6aa6df2e812674b721bedd3b65c7c2cdb359a1e4))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.15.2 to 1.16.0

## [0.15.5](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.15.4...rho-providers-v0.15.5) (2026-08-04)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.15.1 to 1.15.2

## [0.15.4](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.15.3...rho-providers-v0.15.4) (2026-08-03)


### Bug Fixes

* **providers:** surface rate-limit reset time and /limits pointer ([#733](https://github.com/matthewyjiang/rho/issues/733)) ([b9371fc](https://github.com/matthewyjiang/rho/commit/b9371fc69fb9b195f9f400d872195c91f031a6b2))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.15.0 to 1.15.1

## [0.15.3](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.15.2...rho-providers-v0.15.3) (2026-08-02)


### Bug Fixes

* **providers:** enrich empty SSE content diagnostic ([#684](https://github.com/matthewyjiang/rho/issues/684)) ([79e4d48](https://github.com/matthewyjiang/rho/commit/79e4d48c735de05e1ceccde7cd3ae72a8e31e62f))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.14.0 to 1.15.0

## [0.15.2](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.15.1...rho-providers-v0.15.2) (2026-07-31)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.13.1 to 1.14.0

## [0.15.1](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.15.0...rho-providers-v0.15.1) (2026-07-30)


### Bug Fixes

* **tui:** show codex fast mode and report tier fallback ([#663](https://github.com/matthewyjiang/rho/issues/663)) ([177043f](https://github.com/matthewyjiang/rho/commit/177043f5022a1798ae45b0d987e6c6ceaf470d1c))
* **tui:** show hosted x_search tool cards ([#662](https://github.com/matthewyjiang/rho/issues/662)) ([4381667](https://github.com/matthewyjiang/rho/commit/438166754b79645d31b4fcefd92b3ea665567c94))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.13.0 to 1.13.1

## [0.15.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.14.0...rho-providers-v0.15.0) (2026-07-30)


### Features

* **tui:** stream apply_patch diff cards ([#657](https://github.com/matthewyjiang/rho/issues/657)) ([e2c932e](https://github.com/matthewyjiang/rho/commit/e2c932e377f15ddfaab1e4700aa7d6f4e8ed0417))

## [0.14.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.13.3...rho-providers-v0.14.0) (2026-07-30)


### Features

* **tools:** replace edit_file with codex-style apply_patch ([#653](https://github.com/matthewyjiang/rho/issues/653)) ([eef1555](https://github.com/matthewyjiang/rho/commit/eef155521c5492b9c7f34507e82b6b7f46b896a8))
* **web:** prefer hosted search with backup provider config ([#649](https://github.com/matthewyjiang/rho/issues/649)) ([2e136e9](https://github.com/matthewyjiang/rho/commit/2e136e9025ebc318f7fac5da8e45a3134d785430))
* **xai:** support hosted x_search tool ([#647](https://github.com/matthewyjiang/rho/issues/647)) ([cd0c897](https://github.com/matthewyjiang/rho/commit/cd0c897570376cf39d2d99b40c58c55b22fc6133))


### Bug Fixes

* **openai:** align Codex Responses wire contracts ([#644](https://github.com/matthewyjiang/rho/issues/644)) ([76cf855](https://github.com/matthewyjiang/rho/commit/76cf8554c390dfa112801016f2c05bd929c35eee))
* **openai:** route gpt-5.6 Codex models through standard Responses ([#651](https://github.com/matthewyjiang/rho/issues/651)) ([219b9f5](https://github.com/matthewyjiang/rho/commit/219b9f593a42858bdbd47cac7d23ce224b81b84c))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.12.2 to 1.13.0

## [0.13.3](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.13.2...rho-providers-v0.13.3) (2026-07-29)


### Bug Fixes

* **providers:** retry codex server_is_overloaded as unavailable ([#641](https://github.com/matthewyjiang/rho/issues/641)) ([9bb2c12](https://github.com/matthewyjiang/rho/commit/9bb2c124c758a2ee6bc4b8deb8d8b502f6145ff7)), closes [#639](https://github.com/matthewyjiang/rho/issues/639)

## [0.13.2](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.13.1...rho-providers-v0.13.2) (2026-07-29)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.12.1 to 1.12.2

## [0.13.1](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.13.0...rho-providers-v0.13.1) (2026-07-28)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.12.0 to 1.12.1

## [0.13.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.12.2...rho-providers-v0.13.0) (2026-07-28)


### Features

* **tui:** show model output token rate ([#623](https://github.com/matthewyjiang/rho/issues/623)) ([a5aa688](https://github.com/matthewyjiang/rho/commit/a5aa688686d9f4f08d064462ccfa4fd542aa979d))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.11.0 to 1.12.0

## [0.12.2](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.12.1...rho-providers-v0.12.2) (2026-07-28)


### Bug Fixes

* **auth:** prefer credential-backed auth and fix Ollama Cloud reasoning ([#619](https://github.com/matthewyjiang/rho/issues/619)) ([1a57f6f](https://github.com/matthewyjiang/rho/commit/1a57f6f24292b63a6ba4ba314843c2fb308792cf))
* **auth:** restore ollama device test key dir on unwind and isolate temp dir ([#621](https://github.com/matthewyjiang/rho/issues/621)) ([d2a345d](https://github.com/matthewyjiang/rho/commit/d2a345df56b1ae815007829a04cc21172500530d))

## [0.12.1](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.12.0...rho-providers-v0.12.1) (2026-07-28)


### Bug Fixes

* **auth:** stop waiting for Ollama device callback ([#616](https://github.com/matthewyjiang/rho/issues/616)) ([54288d2](https://github.com/matthewyjiang/rho/commit/54288d28f7bcc68a36f0424e5de6c28e470fb479))

## [0.12.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.11.1...rho-providers-v0.12.0) (2026-07-28)


### Features

* **auth:** add active auth mode switcher ([#609](https://github.com/matthewyjiang/rho/issues/609)) ([a2b0f68](https://github.com/matthewyjiang/rho/commit/a2b0f68f71033ca6f8594a35368a79b2388916ca))
* **openai:** add fast mode ([#610](https://github.com/matthewyjiang/rho/issues/610)) ([8c5cd6d](https://github.com/matthewyjiang/rho/commit/8c5cd6d19e1758b85fc25c345769e49426f10ad0))
* **providers:** add Ollama Cloud API provider ([#597](https://github.com/matthewyjiang/rho/issues/597)) ([f6a62dd](https://github.com/matthewyjiang/rho/commit/f6a62ddb8c77bae1f6ba386328b79db625ec1e5d))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.10.3 to 1.11.0

## [0.11.1](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.11.0...rho-providers-v0.11.1) (2026-07-27)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.10.2 to 1.10.3

## [0.11.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.10.2...rho-providers-v0.11.0) (2026-07-27)


### Features

* **tui:** unify tool transcript cards as Call + Children ([#586](https://github.com/matthewyjiang/rho/issues/586)) ([ce52cdd](https://github.com/matthewyjiang/rho/commit/ce52cddb6dbf0ac1b2878b6f3bd468a87547f8fa))

## [0.10.2](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.10.1...rho-providers-v0.10.2) (2026-07-27)


### Bug Fixes

* **providers:** disable parallel tools on codex responses lite ([#583](https://github.com/matthewyjiang/rho/issues/583)) ([84ca3f5](https://github.com/matthewyjiang/rho/commit/84ca3f5ff0e6d535f40ebf92594e5c60df70a711))
* **sdk:** recover failed 1.17.1 release packaging ([#587](https://github.com/matthewyjiang/rho/issues/587)) ([224189e](https://github.com/matthewyjiang/rho/commit/224189e2d4fc2ec5f23cb88d80065d82c91ef40b))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.10.1 to 1.10.2

## [0.10.1](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.10.0...rho-providers-v0.10.1) (2026-07-26)


### Bug Fixes

* **tui:** render narrow mermaid flowcharts and explain fallbacks ([#565](https://github.com/matthewyjiang/rho/issues/565)) ([0bf7ad7](https://github.com/matthewyjiang/rho/commit/0bf7ad719fa32d00bc6d1bc7857307032fd9f1f6))
* **tui:** reuse tool stream previews and allow codex parallel tools ([#566](https://github.com/matthewyjiang/rho/issues/566)) ([fa0074a](https://github.com/matthewyjiang/rho/commit/fa0074ae125972ac533ae09b30915f7e479674bd))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.10.0 to 1.10.1

## [0.10.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.9.0...rho-providers-v0.10.0) (2026-07-26)


### Features

* **tui:** open or copy subagent attach from the activity rail ([#552](https://github.com/matthewyjiang/rho/issues/552)) ([95e4ca6](https://github.com/matthewyjiang/rho/commit/95e4ca698ab92f858587356ba16e29476bcfd972))

## [0.9.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.8.1...rho-providers-v0.9.0) (2026-07-25)


### Features

* **agents:** add Claude Code subagent runtime ([#541](https://github.com/matthewyjiang/rho/issues/541)) ([c1385ec](https://github.com/matthewyjiang/rho/commit/c1385ecae9b2eb967ae73ecc09c20cc80bc63479))
* **providers:** add xAI server-side context compaction ([#542](https://github.com/matthewyjiang/rho/issues/542)) ([2d43f13](https://github.com/matthewyjiang/rho/commit/2d43f134669414b3d9b7332a4c9d17aaa1346d9f))
* **subagents:** route background questionnaires to parent ([#539](https://github.com/matthewyjiang/rho/issues/539)) ([e0cab31](https://github.com/matthewyjiang/rho/commit/e0cab3182e9fc833fbf304c7dad5714f73b89952))
* **tui:** include subagent costs in status and info ([#548](https://github.com/matthewyjiang/rho/issues/548)) ([9517f00](https://github.com/matthewyjiang/rho/commit/9517f0012dd2001213fd10294287f8a0739e5d2c))


### Bug Fixes

* **tools:** allow file paths outside workspace ([#537](https://github.com/matthewyjiang/rho/issues/537)) ([8a3cc24](https://github.com/matthewyjiang/rho/commit/8a3cc24468e89bb509fefbefced738b706b1e43d))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.9.0 to 1.10.0

## [0.8.1](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.8.0...rho-providers-v0.8.1) (2026-07-24)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.8.0 to 1.9.0

## [0.8.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.7.1...rho-providers-v0.8.0) (2026-07-23)


### Features

* **providers:** use OpenAI server-side compaction for codex and api-key ([#514](https://github.com/matthewyjiang/rho/issues/514)) ([b18eadd](https://github.com/matthewyjiang/rho/commit/b18eadd6752de2945361cd59a60ffc4cc7b807ad))
* **questionnaire:** support choice descriptions ([#510](https://github.com/matthewyjiang/rho/issues/510)) ([066899c](https://github.com/matthewyjiang/rho/commit/066899c2ad12ca23c2b7772de4b0a6a3c6161497))


### Bug Fixes

* **poolside:** publish final stream usage snapshot ([#516](https://github.com/matthewyjiang/rho/issues/516)) ([d51ebab](https://github.com/matthewyjiang/rho/commit/d51ebabcc4823ef11b21b8fadecd6625956146d2))
* **usage:** normalize cache write token accounting ([#511](https://github.com/matthewyjiang/rho/issues/511)) ([4e15982](https://github.com/matthewyjiang/rho/commit/4e15982a1e6f4738d40611d77c721ac26051bfda))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.7.2 to 1.8.0

## [0.7.1](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.7.0...rho-providers-v0.7.1) (2026-07-22)


### Bug Fixes

* **tools:** scrub provider credential env vars from child processes ([#502](https://github.com/matthewyjiang/rho/issues/502)) ([6d66913](https://github.com/matthewyjiang/rho/commit/6d669135caa7aa160f8c81c109f0c99736b70e63))
* **tui:** sort slash commands and provider pickers alphabetically ([#498](https://github.com/matthewyjiang/rho/issues/498)) ([0e2c16c](https://github.com/matthewyjiang/rho/commit/0e2c16cd9b5ac6b5c9c28259a09c0428f64a72ab))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.7.1 to 1.7.2

## [0.7.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.6.0...rho-providers-v0.7.0) (2026-07-22)


### Features

* **providers:** add Poolside API platform ([#483](https://github.com/matthewyjiang/rho/issues/483)) ([4684de7](https://github.com/matthewyjiang/rho/commit/4684de700f4312a90fa6d3173343a1dcfe7ef44d))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.7.0 to 1.7.1

## [0.6.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.5.0...rho-providers-v0.6.0) (2026-07-22)


### Features

* **auth:** add configurable credential storage ([#478](https://github.com/matthewyjiang/rho/issues/478)) ([e778eda](https://github.com/matthewyjiang/rho/commit/e778edab71ec7e3c2f21137760f53bd0b8089469))
* **auth:** add OpenRouter OAuth login ([#472](https://github.com/matthewyjiang/rho/issues/472)) ([42af8e7](https://github.com/matthewyjiang/rho/commit/42af8e7a95bc1d16245f89dd1ebe74e6c4f56b7b))
* **cli:** add structured run output ([#467](https://github.com/matthewyjiang/rho/issues/467)) ([c4088bb](https://github.com/matthewyjiang/rho/commit/c4088bb03ef0e7e1b69de5e671773399755fe07b))
* **providers:** add Ollama support ([#466](https://github.com/matthewyjiang/rho/issues/466)) ([3a5a6d2](https://github.com/matthewyjiang/rho/commit/3a5a6d2fbf9fddcd87fbbb996e22438436a87823))


### Bug Fixes

* **models:** reduce GPT-5.6 Codex context window ([#470](https://github.com/matthewyjiang/rho/issues/470)) ([2cf9cd6](https://github.com/matthewyjiang/rho/commit/2cf9cd6a74a1ab28798e08340b7ec2c731aab4f0))
* **openai:** retry empty websocket responses ([#476](https://github.com/matthewyjiang/rho/issues/476)) ([04f3844](https://github.com/matthewyjiang/rho/commit/04f3844c79118e227b28bfee39b7af3f7c55b45e))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.6.0 to 1.7.0

## [0.5.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.4.0...rho-providers-v0.5.0) (2026-07-21)


### Features

* **providers:** use provider-reported costs ([#455](https://github.com/matthewyjiang/rho/issues/455)) ([27a8c27](https://github.com/matthewyjiang/rho/commit/27a8c277b56a36a5c3da4e77041978db601f7a44))
* **sdk:** execute independent tool calls concurrently ([#459](https://github.com/matthewyjiang/rho/issues/459)) ([0bb5a83](https://github.com/matthewyjiang/rho/commit/0bb5a830adc191d09ab40726577483c72cecf74f))


### Bug Fixes

* **providers:** retry transient Gemini finish reasons instead of failing permanently ([#449](https://github.com/matthewyjiang/rho/issues/449)) ([041ea9d](https://github.com/matthewyjiang/rho/commit/041ea9deb6a98f4b1181d63f246d8ecc6b117609))
* **skills:** enforce manual skill invocation ([#453](https://github.com/matthewyjiang/rho/issues/453)) ([4f6f043](https://github.com/matthewyjiang/rho/commit/4f6f043026622fc46a8d93e4ee8b743ccb2a36ea))
* **tui:** wait for delegated goal work ([#457](https://github.com/matthewyjiang/rho/issues/457)) ([fc6087d](https://github.com/matthewyjiang/rho/commit/fc6087d4dfcbba2f3b82c5c9c0387dc31a59ab0b))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.5.0 to 1.6.0

## [0.4.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.3.2...rho-providers-v0.4.0) (2026-07-20)


### Features

* **providers:** add native Google Gemini support ([#430](https://github.com/matthewyjiang/rho/issues/430)) ([34ef307](https://github.com/matthewyjiang/rho/commit/34ef3076d08afb9b1261973318e2173a7d14a613))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.4.0 to 1.5.0

## [0.3.2](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.3.1...rho-providers-v0.3.2) (2026-07-20)


### Bug Fixes

* **release:** align dependent tool versions ([#426](https://github.com/matthewyjiang/rho/issues/426)) ([7b9ea52](https://github.com/matthewyjiang/rho/commit/7b9ea5211419bd600000466a0aab2d3d0405cda8))

## [0.3.1](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.3.0...rho-providers-v0.3.1) (2026-07-20)


### Bug Fixes

* **openai:** handle terminal Codex websocket events ([#421](https://github.com/matthewyjiang/rho/issues/421)) ([c7fb4cd](https://github.com/matthewyjiang/rho/commit/c7fb4cdc1ae5db0ddb78589f03878643fa3df79d))
* **tui:** improve agent tool displays ([#413](https://github.com/matthewyjiang/rho/issues/413)) ([062edd0](https://github.com/matthewyjiang/rho/commit/062edd0851848c4fbd7754b47ec5dd588605989f))

## [0.3.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.2.1...rho-providers-v0.3.0) (2026-07-20)


### Features

* **agents:** move background-run contract into tool descriptions ([#405](https://github.com/matthewyjiang/rho/issues/405)) ([b75d0fa](https://github.com/matthewyjiang/rho/commit/b75d0fac659cd85a5469ce962e2bd026c673e288))


### Bug Fixes

* **agents:** yield while background work completes ([#396](https://github.com/matthewyjiang/rho/issues/396)) ([d54e9f3](https://github.com/matthewyjiang/rho/commit/d54e9f34d794f33bb493a3f0077582c6d37c4148))
* **kimi:** use provider-native K3 reasoning ([#402](https://github.com/matthewyjiang/rho/issues/402)) ([5453cdc](https://github.com/matthewyjiang/rho/commit/5453cdc5c78df2b11b3e5bbab4ea96c5fba635d9))
* **sdk:** retry retryable provider failures instead of failing the run ([#401](https://github.com/matthewyjiang/rho/issues/401)) ([b2867da](https://github.com/matthewyjiang/rho/commit/b2867da58eab9636c5e9691fe1de25e669a36dc3))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.3.0 to 1.4.0

## [0.2.1](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.2.0...rho-providers-v0.2.1) (2026-07-18)


### Bug Fixes

* **ci:** sync released tool dependency versions ([#391](https://github.com/matthewyjiang/rho/issues/391)) ([fc78948](https://github.com/matthewyjiang/rho/commit/fc78948953a790dcf6a8f783e67748cae0dd61dc))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.1.0 to 1.3.0

## [0.2.0](https://github.com/matthewyjiang/rho/compare/rho-providers-v0.1.0...rho-providers-v0.2.0) (2026-07-18)


### Features

* readmes for extracted library crates ([#388](https://github.com/matthewyjiang/rho/issues/388)) ([92c234d](https://github.com/matthewyjiang/rho/commit/92c234d6ef15ff85f7b68cb31ebdb479cb81f022))
