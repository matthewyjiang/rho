# Changelog

## [2.42.1](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.42.0...rho-agent-tools-v2.42.1) (2027-01-02)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.17.0 to 6.17.1
    * rho-protocol bumped from 1.45.0 to 2.0.0

## [2.42.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.41.0...rho-agent-tools-v2.42.0) (2027-01-02)


### Features

* **extensions:** ask or stop before a shell command runs ([#3520](https://github.com/matthewyjiang/rho/issues/3520)) ([1fc1d13](https://github.com/matthewyjiang/rho/commit/1fc1d13d6052841af2cc1c9f41dffcf2b211b6a5))
* **extensions:** let an extension ask or stop before a shell command runs ([1fc1d13](https://github.com/matthewyjiang/rho/commit/1fc1d13d6052841af2cc1c9f41dffcf2b211b6a5))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-protocol bumped from 1.44.0 to 1.45.0

## [2.41.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.40.0...rho-agent-tools-v2.41.0) (2027-01-01)


### Features

* **daemon:** background running shell commands for a staged steer ([#3463](https://github.com/matthewyjiang/rho/issues/3463)) ([d312a30](https://github.com/matthewyjiang/rho/commit/d312a30906aff98a1376503681637e114810afc2))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.15.0 to 6.16.0
    * rho-protocol bumped from 1.43.0 to 1.44.0

## [2.40.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.39.2...rho-agent-tools-v2.40.0) (2027-01-01)


### Features

* **extensions:** let trusted Starlark scripts change shell commands before approval ([#3461](https://github.com/matthewyjiang/rho/issues/3461)) ([30ec3ee](https://github.com/matthewyjiang/rho/commit/30ec3ee918080461b1233d53e041254dd5b4c6b9))
* **extensions:** move RTK out of the built-in shell tools ([#3469](https://github.com/matthewyjiang/rho/issues/3469)) ([2b73d38](https://github.com/matthewyjiang/rho/commit/2b73d38dc6c841e6ce00a46d024559850b523594))
* **process:** give background commands names and show their last output line ([#3456](https://github.com/matthewyjiang/rho/issues/3456)) ([84fb09e](https://github.com/matthewyjiang/rho/commit/84fb09ec702cf597874124ed7dfb6a0e32ee5239))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.14.0 to 6.15.0
    * rho-protocol bumped from 1.42.0 to 1.43.0

## [2.39.2](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.39.1...rho-agent-tools-v2.39.2) (2027-01-01)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-protocol bumped from 1.41.0 to 1.42.0

## [2.39.1](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.39.0...rho-agent-tools-v2.39.1) (2026-12-31)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.13.1 to 6.14.0
    * rho-protocol bumped from 1.40.0 to 1.41.0

## [2.39.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.38.0...rho-agent-tools-v2.39.0) (2026-12-30)


### Features

* **bot:** react and reply in the private chat ([#3410](https://github.com/matthewyjiang/rho/issues/3410)) ([769fcd9](https://github.com/matthewyjiang/rho/commit/769fcd91996c68f297ea24669d825169c5be5798))


### Bug Fixes

* **tools:** lower Linux command priority before descendants can change groups ([#3343](https://github.com/matthewyjiang/rho/issues/3343)) ([8b602c4](https://github.com/matthewyjiang/rho/commit/8b602c425113553494d32c26d0bab447a93bacb5))
* **windows:** search PowerShell output and restore open files during rewind ([00a1a36](https://github.com/matthewyjiang/rho/commit/00a1a36370f60cfd23606b1e077dc895e915f8fa)), refs [#2941](https://github.com/matthewyjiang/rho/issues/2941) [#2753](https://github.com/matthewyjiang/rho/issues/2753)

## [2.38.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.37.0...rho-agent-tools-v2.38.0) (2026-12-29)


### Features

* **protocol:** list only the worktrees named, so deleting one checks no other ([#3295](https://github.com/matthewyjiang/rho/issues/3295)) ([3d96c95](https://github.com/matthewyjiang/rho/commit/3d96c953964c5814952082ac77babdad42955b20))

## [2.37.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.36.0...rho-agent-tools-v2.37.0) (2026-12-28)


### Features

* **bot:** mark the owner's own Discord messages ([#3235](https://github.com/matthewyjiang/rho/issues/3235)) ([6a872b1](https://github.com/matthewyjiang/rho/commit/6a872b1250c05d24a400936cd66386ea7701aff7))
* **bot:** run channel commands on macOS too, in one sandbox for both systems ([#3230](https://github.com/matthewyjiang/rho/issues/3230)) ([435db11](https://github.com/matthewyjiang/rho/commit/435db1157ce6bf28d7e56b6eb9cdee0399c1d735))
* **bot:** run channel commands on Windows 11 too ([#3247](https://github.com/matthewyjiang/rho/issues/3247)) ([2070380](https://github.com/matthewyjiang/rho/commit/207038079fa9bc0f62cda04589ce86f01456d016))
* **tools:** let the commands agents run give way to rho ([#3200](https://github.com/matthewyjiang/rho/issues/3200)) ([ba1df8b](https://github.com/matthewyjiang/rho/commit/ba1df8bd20fbd65c45e465fe0a1ff1dd9d60d08f))


### Bug Fixes

* **process:** end what a tool moved to another process group ([#3066](https://github.com/matthewyjiang/rho/issues/3066)) ([59212bc](https://github.com/matthewyjiang/rho/commit/59212bcc890eadeb0396316651fbb7aa5faae5c8))
* **tui:** keep stderr and exit status in long inline shell results ([#3080](https://github.com/matthewyjiang/rho/issues/3080)) ([7d7f33a](https://github.com/matthewyjiang/rho/commit/7d7f33a00d9791ae0e681356098a0e83aeec7469))


### Performance Improvements

* **triggers:** start a trigger's check without forking the daemon ([#3222](https://github.com/matthewyjiang/rho/issues/3222)) ([89243c8](https://github.com/matthewyjiang/rho/commit/89243c88246b6a60c857fa3b99e4c3d54c7db08d))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.13.0 to 6.13.1

## [2.36.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.35.0...rho-agent-tools-v2.36.0) (2026-12-27)


### Features

* **bot:** let the bot run commands in a channel, in a sandbox ([#3178](https://github.com/matthewyjiang/rho/issues/3178)) ([21930a7](https://github.com/matthewyjiang/rho/commit/21930a719584c9d0bc11efd73e71ae27bddb083a))
* **bot:** let the owner turn off approval for posts to a channel ([#3166](https://github.com/matthewyjiang/rho/issues/3166)) ([507bf37](https://github.com/matthewyjiang/rho/commit/507bf373b86e1583f282ebfe9dfb89973c2f4e68))
* **sdk:** add `HostInputRefusal::Unattended`, for a question nobody is there to answer ([8ed73ad](https://github.com/matthewyjiang/rho/commit/8ed73ad3d2cff66331b9f2352690fb8396b52039))
* **tools:** run commands in an offline sandbox ([#3172](https://github.com/matthewyjiang/rho/issues/3172)) ([ec80d55](https://github.com/matthewyjiang/rho/commit/ec80d553194813724871256a95d07c01b534a83d))


### Bug Fixes

* **bot:** finish channel work in Auto when nobody is there ([#3175](https://github.com/matthewyjiang/rho/issues/3175)) ([8ed73ad](https://github.com/matthewyjiang/rho/commit/8ed73ad3d2cff66331b9f2352690fb8396b52039))
* **tools:** keep a command's output when the runtime is too busy to read it ([#3182](https://github.com/matthewyjiang/rho/issues/3182)) ([7683371](https://github.com/matthewyjiang/rho/commit/7683371000a38ea68b38f2a828a2a5e7d5163e7a))

## [2.35.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.34.0...rho-agent-tools-v2.35.0) (2026-12-26)


### Features

* **tools:** let a long command go on in the background instead of blocking the agent ([#3054](https://github.com/matthewyjiang/rho/issues/3054)) ([49f6c9a](https://github.com/matthewyjiang/rho/commit/49f6c9ab882755833a1b26df870a907a3f12bffb))


### Bug Fixes

* **grep:** report why a named file could not be searched ([#3087](https://github.com/matthewyjiang/rho/issues/3087)) ([71de2fc](https://github.com/matthewyjiang/rho/commit/71de2fcae920efcd44ba366912caa349f78866ab))
* **sessions:** hold steers and joined prompts to the sender's permission mode ([#3079](https://github.com/matthewyjiang/rho/issues/3079)) ([9fc86a0](https://github.com/matthewyjiang/rho/commit/9fc86a0560d86f3c2d118bfbb0a2ea234249597a))


### Performance Improvements

* **daemon:** let a client count the time of running turns itself ([#3073](https://github.com/matthewyjiang/rho/issues/3073)) ([c534fd2](https://github.com/matthewyjiang/rho/commit/c534fd2bc85819d0252c1a2877a1ee0ee060b7d5))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.11.0 to 6.12.0

## [2.34.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.33.0...rho-agent-tools-v2.34.0) (2026-12-25)


### Features

* **daemon:** say when something on a session's surfaces waits for the person ([#2828](https://github.com/matthewyjiang/rho/issues/2828)) ([3014cf4](https://github.com/matthewyjiang/rho/commit/3014cf4860d52567919ac9ded64931b1f9a598c3))
* **providers:** add an opt-in AWS Bedrock provider for Claude models ([#2793](https://github.com/matthewyjiang/rho/issues/2793)) ([feeb242](https://github.com/matthewyjiang/rho/commit/feeb242aa5fd396217f7742de5aaba2d9dcddf5c))


### Bug Fixes

* **tools:** keep the end and exit code of long command output ([#2953](https://github.com/matthewyjiang/rho/issues/2953)) ([08edcc1](https://github.com/matthewyjiang/rho/commit/08edcc1d86fb0feb307835bf4fc42d8ef55eb4cf))
* **tools:** say when rtk shortened a command's output ([#3013](https://github.com/matthewyjiang/rho/issues/3013)) ([0f82d4e](https://github.com/matthewyjiang/rho/commit/0f82d4e28b129764cc606587d44f7bc0f784d362))


### Performance Improvements

* **process:** start no fork for a program that is not installed ([#2955](https://github.com/matthewyjiang/rho/issues/2955)) ([869dfb6](https://github.com/matthewyjiang/rho/commit/869dfb6ec8ba02cdf588cbe0f623e3697254eb77))
* **tools:** show only the changed lines after a file edit ([#2952](https://github.com/matthewyjiang/rho/issues/2952)) ([e08eed5](https://github.com/matthewyjiang/rho/commit/e08eed507d1fa974094dd7f009d7114c4631aed6))

## [2.33.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.32.0...rho-agent-tools-v2.33.0) (2026-12-25)


### Features

* **compaction:** choose when to compact from the model's context window ([#2918](https://github.com/matthewyjiang/rho/issues/2918)) ([14b7324](https://github.com/matthewyjiang/rho/commit/14b7324188d837290f8c01d2259b9b254230e04f))

## [2.32.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.31.0...rho-agent-tools-v2.32.0) (2026-12-24)


### Features

* **sessions:** apply child settings to the next start across the session tree ([#2727](https://github.com/matthewyjiang/rho/issues/2727)) ([8e7d924](https://github.com/matthewyjiang/rho/commit/8e7d924c961b1ae174fa64b854efc0fa655d5dd8))


### Bug Fixes

* **tools:** keep recording what an agent saw after a failed write ([#2823](https://github.com/matthewyjiang/rho/issues/2823)) ([35e1a19](https://github.com/matthewyjiang/rho/commit/35e1a1938f262830d7e1a2757348bf86889981f9))
* **tui:** make tool cards say what happened ([#2728](https://github.com/matthewyjiang/rho/issues/2728)) ([f67fcc9](https://github.com/matthewyjiang/rho/commit/f67fcc93166116cef31a43f595b9b5da3f828827))


### Performance Improvements

* **process:** start children without forking a host that has no terminal ([#2796](https://github.com/matthewyjiang/rho/issues/2796)) ([3676372](https://github.com/matthewyjiang/rho/commit/367637242ae8fec0987d21634b7e394414bf2669))
* **tools:** start rtk and process tool children without forking ([#2836](https://github.com/matthewyjiang/rho/issues/2836)) ([e23dd21](https://github.com/matthewyjiang/rho/commit/e23dd219ce65f9317b274639b3153ce03ae332d7))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.10.0 to 6.10.1

## [2.31.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.30.0...rho-agent-tools-v2.31.0) (2026-12-24)


### Features

* **protocol:** write a file's text on the daemon's machine ([#2705](https://github.com/matthewyjiang/rho/issues/2705)) ([b21fe29](https://github.com/matthewyjiang/rho/commit/b21fe2929690747cfe0878694449757acd3d1ce7))
* **sdk:** report a compaction's whole context so the meter reads right ([#2737](https://github.com/matthewyjiang/rho/issues/2737)) ([2780cd5](https://github.com/matthewyjiang/rho/commit/2780cd542b3b930ee87679f0739998d9a1435041))
* **tools:** refuse to overwrite a file that changed since the agent read it ([#2779](https://github.com/matthewyjiang/rho/issues/2779)) ([57d5b5a](https://github.com/matthewyjiang/rho/commit/57d5b5ab282b41c6624d9f035a45f0549524f3ea))

## [2.30.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.29.0...rho-agent-tools-v2.30.0) (2026-12-23)


### Features

* **daemon:** list, edit and delete per-model prompts from a frontend ([#2685](https://github.com/matthewyjiang/rho/issues/2685)) ([e2352fd](https://github.com/matthewyjiang/rho/commit/e2352fdfc55349189bb095344d45a7bed77c6dcd))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.9.0 to 6.9.1

## [2.29.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.28.0...rho-agent-tools-v2.29.0) (2026-12-23)


### Features

* **sessions:** run rho's agents, such as lead, on Claude Code ([#2631](https://github.com/matthewyjiang/rho/issues/2631)) ([1ae95bd](https://github.com/matthewyjiang/rho/commit/1ae95bd5a7824a956c10f7a2c399894142a2027b))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.8.0 to 6.9.0

## [2.28.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.27.0...rho-agent-tools-v2.28.0) (2026-12-22)


### Features

* **daemon:** act on a pull request by its id alone, on GitHub Enterprise too ([#2627](https://github.com/matthewyjiang/rho/issues/2627)) ([8d28de6](https://github.com/matthewyjiang/rho/commit/8d28de6ebc46898339a84e149083d0a289cde327))
* wait out provider outages with a configurable retry limit ([#2637](https://github.com/matthewyjiang/rho/issues/2637)) ([992a09f](https://github.com/matthewyjiang/rho/commit/992a09fe21ddf3a2102176a6c28c2557f9715f5e))

## [2.27.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.26.0...rho-agent-tools-v2.27.0) (2026-12-22)


### Features

* **daemon:** install Claude Code's adapter for a frontend ([#2610](https://github.com/matthewyjiang/rho/issues/2610)) ([69dc503](https://github.com/matthewyjiang/rho/commit/69dc503c39301a3fe911cfac11083179549d7bd8))

## [2.26.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.25.0...rho-agent-tools-v2.26.0) (2026-12-21)


### Features

* **daemon:** keep guest links alive after the owner disconnects ([#2607](https://github.com/matthewyjiang/rho/issues/2607)) ([b5ba0b5](https://github.com/matthewyjiang/rho/commit/b5ba0b5b57ec869b8a882f7dcdf44408f39a71bd))

## [2.25.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.24.0...rho-agent-tools-v2.25.0) (2026-12-19)


### Features

* **limits:** expose local CLIProxyAPI window weights for plan estimates ([#2585](https://github.com/matthewyjiang/rho/issues/2585)) ([9ab9fa1](https://github.com/matthewyjiang/rho/commit/9ab9fa1c72d9d17ba872a332c87ee3aa0ebab73f))

## [2.24.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.23.0...rho-agent-tools-v2.24.0) (2026-12-18)


### Features

* **daemon:** download saved session transcripts ([#2580](https://github.com/matthewyjiang/rho/issues/2580)) ([70d7906](https://github.com/matthewyjiang/rho/commit/70d7906facdd30fcacca64f136d7dffa7530ab86))

## [2.23.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.22.0...rho-agent-tools-v2.23.0) (2026-12-17)


### Features

* **daemon:** let direct frontends read aggregate usage history ([#2571](https://github.com/matthewyjiang/rho/issues/2571)) ([e21e482](https://github.com/matthewyjiang/rho/commit/e21e482513f34a9f41cb1a817f23b299d7dc8050))

## [2.22.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.21.0...rho-agent-tools-v2.22.0) (2026-12-14)


### Features

* **daemon:** let frontends configure CLIProxyAPI inference on the selected machine ([#2562](https://github.com/matthewyjiang/rho/issues/2562)) ([232ece3](https://github.com/matthewyjiang/rho/commit/232ece371bd8b73f2811db4e70810db6f066f736))
* **lead:** hand back recoverable blockers without a public reply ([#2559](https://github.com/matthewyjiang/rho/issues/2559)) ([5b90fdb](https://github.com/matthewyjiang/rho/commit/5b90fdb43ff12289e22706b2cadffb6e8e6e2504))

## [2.21.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.20.0...rho-agent-tools-v2.21.0) (2026-12-13)


### Features

* **sessions:** keep delayed steers on the intended turn ([#2521](https://github.com/matthewyjiang/rho/issues/2521)) ([407d231](https://github.com/matthewyjiang/rho/commit/407d231ed2279e48bbb1dbba8f466ce4879f8e25))


### Bug Fixes

* **daemon:** keep nested rho commands on the session's daemon ([#2528](https://github.com/matthewyjiang/rho/issues/2528)) ([6278e95](https://github.com/matthewyjiang/rho/commit/6278e959c0ae82b2eb5eadda726cb8bd8c54189b))

## [2.20.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.19.0...rho-agent-tools-v2.20.0) (2026-12-12)


### Features

* **protocol:** show when Devin needs a sign-in in the runtime list ([#2513](https://github.com/matthewyjiang/rho/issues/2513)) ([84e172a](https://github.com/matthewyjiang/rho/commit/84e172aaba720e2e1cc20e62d086ad77326868d3))
* **providers:** support persistent reasoning for up to 24 hours on GPT-6.3 Astra ([#2518](https://github.com/matthewyjiang/rho/issues/2518)) ([6096b5d](https://github.com/matthewyjiang/rho/commit/6096b5d1c9b6cf3d8ea755ce20832a3199185949))

## [2.19.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.18.0...rho-agent-tools-v2.19.0) (2026-12-11)


### Features

* **protocol:** check a push's fingerprint when answering from the lock screen ([#2505](https://github.com/matthewyjiang/rho/issues/2505)) ([993f878](https://github.com/matthewyjiang/rho/commit/993f878ece3927ad35023c30b233dd769f72fb97))

## [2.18.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.17.0...rho-agent-tools-v2.18.0) (2026-12-11)


### Features

* **daemon:** let a linked machine vouch for a device, so it pairs once for all ([#2474](https://github.com/matthewyjiang/rho/issues/2474)) ([9b911ae](https://github.com/matthewyjiang/rho/commit/9b911aef5d44bdb5340cc9d349b93276c6361904))

## [2.17.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.16.0...rho-agent-tools-v2.17.0) (2026-12-10)


### Features

* **daemon:** let a linked machine start sessions without a session ([#2433](https://github.com/matthewyjiang/rho/issues/2433)) ([259e0d7](https://github.com/matthewyjiang/rho/commit/259e0d71426cf758525cf98eda9d7bab890190c0))

## [2.16.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.15.0...rho-agent-tools-v2.16.0) (2026-12-09)


### Features

* **protocol:** change one part of a link's grant ([#2430](https://github.com/matthewyjiang/rho/issues/2430)) ([8ca0d7e](https://github.com/matthewyjiang/rho/commit/8ca0d7ec91de3ae07b84bb7b056c4cc13878169d))

## [2.15.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.14.0...rho-agent-tools-v2.15.0) (2026-12-09)


### Features

* **protocol:** name each daemon and add SessionAddress ([#2381](https://github.com/matthewyjiang/rho/issues/2381)) ([e9adf6f](https://github.com/matthewyjiang/rho/commit/e9adf6ff80d17e0b00a1042a6119cd79549aa210))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.4.0 to 6.5.0

## [2.14.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.13.0...rho-agent-tools-v2.14.0) (2026-12-07)


### Features

* **protocol:** list agents and edit agent files over the daemon ([#2379](https://github.com/matthewyjiang/rho/issues/2379)) ([b01a3fd](https://github.com/matthewyjiang/rho/commit/b01a3fd8533504f339098754ad4f7cf97c276355))

## [2.13.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.12.0...rho-agent-tools-v2.13.0) (2026-12-07)


### Features

* **protocol:** register a device for push, with content sealed to its own key ([#2323](https://github.com/matthewyjiang/rho/issues/2323)) ([7b596c8](https://github.com/matthewyjiang/rho/commit/7b596c87304066383f7d05b6f6be2d147cfd68e9))

## [2.12.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.11.0...rho-agent-tools-v2.12.0) (2026-12-06)


### Features

* **protocol:** name the device API's setters and keep the pairing code out of Debug ([#2341](https://github.com/matthewyjiang/rho/issues/2341)) ([7e66966](https://github.com/matthewyjiang/rho/commit/7e66966cc4e166372789aa109ff4883091ee819a))

## [2.11.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.10.0...rho-agent-tools-v2.11.0) (2026-12-05)


### Features

* **daemon:** show whether a bridge machine has a newer rho (rho/daemon/update/check) ([#2298](https://github.com/matthewyjiang/rho/issues/2298)) ([8a4a1a8](https://github.com/matthewyjiang/rho/commit/8a4a1a8333e27e7a9629ac01f5e6a0ec070aa341))

## [2.10.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.9.1...rho-agent-tools-v2.10.0) (2026-12-04)


### Features

* **protocol:** let a person's client size the browser it drives ([#2226](https://github.com/matthewyjiang/rho/issues/2226)) ([4c177be](https://github.com/matthewyjiang/rho/commit/4c177bedc19c5488f66012eb5f16439acec7cbfe))

## [2.9.1](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.9.0...rho-agent-tools-v2.9.1) (2026-12-03)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.3.0 to 6.4.0

## [2.9.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.8.0...rho-agent-tools-v2.9.0) (2026-12-01)


### Features

* **protocol:** count the other connected clients in rho/daemon/status ([#2108](https://github.com/matthewyjiang/rho/issues/2108)) ([f51f24b](https://github.com/matthewyjiang/rho/commit/f51f24b35d3235fc9aa7d5998be05abbdc7ea9b8))

## [2.8.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.7.0...rho-agent-tools-v2.8.0) (2026-11-30)


### Features

* **protocol:** start a queued timed questionnaire's clock when it reaches the front ([#2096](https://github.com/matthewyjiang/rho/issues/2096)) ([898d988](https://github.com/matthewyjiang/rho/commit/898d9888593ddd32d9fd7f5fd30c041a00705797))

## [2.7.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.6.0...rho-agent-tools-v2.7.0) (2026-11-29)


### Features

* **config:** mark settings that belong to one machine or that only another method changes ([#2061](https://github.com/matthewyjiang/rho/issues/2061)) ([5f68b84](https://github.com/matthewyjiang/rho/commit/5f68b8486c40f6ba1f1569a84cab8bf2f0b5a57f))


### Bug Fixes

* **acp:** report ACP v2 tool calls, plans, diffs and elicitations in their Preview shapes ([#2080](https://github.com/matthewyjiang/rho/issues/2080)) ([8429455](https://github.com/matthewyjiang/rho/commit/8429455eeb246e0efbd6396449081bf643deca72))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.2.0 to 6.3.0

## [2.6.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.5.0...rho-agent-tools-v2.6.0) (2026-11-27)


### Features

* **protocol:** type the session inspect reports ([#2040](https://github.com/matthewyjiang/rho/issues/2040)) ([51013f4](https://github.com/matthewyjiang/rho/commit/51013f45787dcf22050c551018a1ff9a905a5493))


### Bug Fixes

* take every sessions message as prompt and give each session its own temp dir ([#2057](https://github.com/matthewyjiang/rho/issues/2057)) ([a259250](https://github.com/matthewyjiang/rho/commit/a259250df2632c7e0e5f109816f197d8d92020b0))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.1.0 to 6.2.0

## [2.5.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.4.0...rho-agent-tools-v2.5.0) (2026-11-25)


### Features

* **daemon:** fork a saved session into a supervised side session ([#2017](https://github.com/matthewyjiang/rho/issues/2017)) ([166fa2b](https://github.com/matthewyjiang/rho/commit/166fa2bcf0899bd7f9626ef2cecff63123de32cb))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.0.1 to 6.1.0

## [2.4.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.3.0...rho-agent-tools-v2.4.0) (2026-11-24)


### Features

* **protocol:** report the agent a session runs as ([#2001](https://github.com/matthewyjiang/rho/issues/2001)) ([255bbb4](https://github.com/matthewyjiang/rho/commit/255bbb454a90dfd3b9c744320fd75cda1a494c36))

## [2.3.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.2.0...rho-agent-tools-v2.3.0) (2026-11-18)


### Features

* **daemon:** clean up squash-merged and foreground worktrees and show their disk use ([#1990](https://github.com/matthewyjiang/rho/issues/1990)) ([8189050](https://github.com/matthewyjiang/rho/commit/81890506342f8185287706b7417617ea65e6d59e))

## [2.2.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.1.0...rho-agent-tools-v2.2.0) (2026-11-16)


### Features

* **daemon:** report when a session settles and add process kinds ([#1973](https://github.com/matthewyjiang/rho/issues/1973)) ([6d371fc](https://github.com/matthewyjiang/rho/commit/6d371fc21c5b289a2064db90e71259ca85f0e930))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.0.0 to 6.0.1

## [2.1.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v2.0.0...rho-agent-tools-v2.1.0) (2026-11-14)


### Features

* **acp:** keep T3 Code's injected context out of session titles and user messages ([#1961](https://github.com/matthewyjiang/rho/issues/1961)) ([5b8d93f](https://github.com/matthewyjiang/rho/commit/5b8d93f69eec162d39024ead8c4c44dccd95fbb5))


### Bug Fixes

* **codemode:** let scripts chain read_file lines without parsing text ([#1959](https://github.com/matthewyjiang/rho/issues/1959)) ([cbdecad](https://github.com/matthewyjiang/rho/commit/cbdecad862981f9e839ec3d2004f39a8a59bafd2))

## [2.0.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v1.16.3...rho-agent-tools-v2.0.0) (2026-11-13)


### ⚠ BREAKING CHANGES

* **hooks:** HookCapability::ExecuteProcess gains a requested_command field and HOOK_SCHEMA_VERSION is now 3.
* **sdk:** Message gains CompactionSummary, ModelContext, BoundaryInput, and ReasoningShift variants rendered through Message::wire(); ToolCall.execution replaces async marker blocks; ModelEvent gains ToolCallAccepted, Stopped, and ProviderContext with a ReplayScope; ProviderContextBlock.replay replaces the hard-coded Codex replay exception; the session snapshot schema is now 3. Saved 5.x history loads as typed entries.
* **sdk:** ToolResult carries status: ToolResultStatus and images instead of ok: bool; the tool image supplement message API is removed; ToolCompletion::Completed replaces Success and CompletedFailure; RunEvent::ToolStarted carries execution and replaces ToolDetached; ToolProgress uses new/with_metadata with getters. Saved 2.x sessions still load.
* **sdk:** ModelProvider has one send_turn_stream(request, ProviderTurnContext) and native_compact takes ModelRequestOptions; provider_steering_channel returns ProviderSteeringSender; StepStarted carries context_estimate; SteeringRetraction gains Delivered; InvalidConfiguration, Persistence, and Interrupted errors are struct variants with an optional source; host input and tool host builders use with_* setters and unsuffixed getters; AfterToolUsePayload carries capability and process.
* **sdk:** QuestionKind, DefaultSelection, HostInputSource, CompactorCancellationMode, HookSessionFailureKind, and ScriptedToolOutcome are now #[non_exhaustive]; exhaustive matches outside rho-sdk need a wildcard arm. Decision adapters should reject unknown question kinds with InvalidRequest::UnsupportedQuestionKind.
* **tools:** the hashline edit format and its `edit` tool are gone; `edit_tool = "hashline"` (global or per custom provider) now loads as `str_replace` with a migration warning. rho-agent-tools drops `EditFormat::Hashline`, the `hashline` module, `FileViewPolicy`/`FileViewStyle`, the public `rtk` module, the `Bash::new`/`PowerShell::new` RTK argument, and the `ToolCard` match_* fields, which move into the new `ToolBody::Search` variant alongside a new `ToolBody::Code` variant.

### Features

* **daemon:** catch client and daemon version skew at the handshake, not at the first failed request ([#1784](https://github.com/matthewyjiang/rho/issues/1784)) ([6230b86](https://github.com/matthewyjiang/rho/commit/6230b867f3fc2f30cfa5cc17433bb2acee4810aa))
* **daemon:** run a session's commands with its client's environment ([#1733](https://github.com/matthewyjiang/rho/issues/1733)) ([0833ae2](https://github.com/matthewyjiang/rho/commit/0833ae2a9b11bf3979fb1cbbee47668c3090ed46))
* drop computer use ([#1738](https://github.com/matthewyjiang/rho/issues/1738)) ([4ba3648](https://github.com/matthewyjiang/rho/commit/4ba36487c5d5c2ef3b37a89f212f8ce1e7effe35))
* **hooks:** show hooks the command the model requested when rtk rewrites it ([#1892](https://github.com/matthewyjiang/rho/issues/1892)) ([e2e01bd](https://github.com/matthewyjiang/rho/commit/e2e01bd35afe50f558efc5affae8fa0d8fe20712))
* **protocol:** send the TUI's tool cards on daemon tool calls ([#1754](https://github.com/matthewyjiang/rho/issues/1754)) ([9691ca0](https://github.com/matthewyjiang/rho/commit/9691ca0de58a11e6352e5e2a940ac9e56a48fc7e))


### Bug Fixes

* **daemon:** give each session its own client's credentials ([#1787](https://github.com/matthewyjiang/rho/issues/1787)) ([517312a](https://github.com/matthewyjiang/rho/commit/517312ac71c9571c8e9ae61afe718191e1ef0dd8)), closes [#1779](https://github.com/matthewyjiang/rho/issues/1779)


### Code Refactoring

* **sdk:** carry tool outcomes and images on tool results ([#1693](https://github.com/matthewyjiang/rho/issues/1693)) ([4d52a30](https://github.com/matthewyjiang/rho/commit/4d52a30c553665ebeeeff61a70906afd206fc413))
* **sdk:** collapse provider turn methods and finish builder renames ([#1691](https://github.com/matthewyjiang/rho/issues/1691)) ([233e1f9](https://github.com/matthewyjiang/rho/commit/233e1f92be1f556c3469b9f8ead1447ee9e10579))
* **sdk:** mark host-facing sdk enums non-exhaustive ([#1687](https://github.com/matthewyjiang/rho/issues/1687)) ([3bac6f5](https://github.com/matthewyjiang/rho/commit/3bac6f582ffbce71703e66b176163d5017ff92ab))
* **sdk:** type compaction summaries, model context, and stop reasons in history ([#1695](https://github.com/matthewyjiang/rho/issues/1695)) ([4f44921](https://github.com/matthewyjiang/rho/commit/4f4492157a2835077b131a1ec719faae79f51bc8))
* **tools:** remove the hashline edit format and the legacy rtk api ([#1692](https://github.com/matthewyjiang/rho/issues/1692)) ([f766d90](https://github.com/matthewyjiang/rho/commit/f766d90d46a7c614b2fc49d097e4ec9ef33680f1)), closes [#1684](https://github.com/matthewyjiang/rho/issues/1684)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-protocol bumped from 0.1.0 to 1.0.0

## [1.16.3](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v1.16.2...rho-agent-tools-v1.16.3) (2026-11-05)


### Bug Fixes

* **tools:** turn rtk rewriting back on, off since the sdk shell move ([#1646](https://github.com/matthewyjiang/rho/issues/1646)) ([7ceb773](https://github.com/matthewyjiang/rho/commit/7ceb773032d3cc3caaf29cf248ca77eb34bdecd7))

## [1.16.2](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v1.16.1...rho-agent-tools-v1.16.2) (2026-10-31)


### Bug Fixes

* **deps:** patch zip, rustls, dompurify, and vite security advisories ([#1630](https://github.com/matthewyjiang/rho/issues/1630)) ([43d5b73](https://github.com/matthewyjiang/rho/commit/43d5b73d5bafab1f984a2f4123ca0f79730255ba))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 5.15.1 to 5.15.2

## [1.16.1](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v1.16.0...rho-agent-tools-v1.16.1) (2026-10-30)


### Bug Fixes

* **sdk:** stop reporting recorded reasoning effort as dropped context on model switches ([#1622](https://github.com/matthewyjiang/rho/issues/1622)) ([1190306](https://github.com/matthewyjiang/rho/commit/119030640c78c5d9be490dbccff9cc724745133f))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 5.16.0 to 5.15.1

## [1.16.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v1.15.0...rho-agent-tools-v1.16.0) (2026-10-25)


### Features

* **acp:** speak ACP v2 with hosts that ask for it, such as T3 Code ([#1608](https://github.com/matthewyjiang/rho/issues/1608)) ([762fe4c](https://github.com/matthewyjiang/rho/commit/762fe4cb666a8bacb84f919ddd498e8c1c3da8a3))

## [1.15.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v1.14.0...rho-agent-tools-v1.15.0) (2026-10-22)


### Features

* **acp:** apply patches through client fs ([#1601](https://github.com/matthewyjiang/rho/issues/1601)) ([253c07f](https://github.com/matthewyjiang/rho/commit/253c07f45ef8721af2d7d4a281b497dc5abe2ef7))
* **acp:** read and write text files through client fs ([#1600](https://github.com/matthewyjiang/rho/issues/1600)) ([8a71f5f](https://github.com/matthewyjiang/rho/commit/8a71f5f87c0cc3f3c72a31768d3ce94af7f20e34))
* **acp:** report max_tokens and refusal stop reasons from provider finishes ([#1599](https://github.com/matthewyjiang/rho/issues/1599)) ([20c3f91](https://github.com/matthewyjiang/rho/commit/20c3f913f7a739855a3ea344b54c1c2023883c11))
* **acp:** run shell commands in client terminals ([#1602](https://github.com/matthewyjiang/rho/issues/1602)) ([12f1f2c](https://github.com/matthewyjiang/rho/commit/12f1f2c99dfd01f5863efa8c51c5b4d7f41671fc))

## [1.14.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v1.13.0...rho-agent-tools-v1.14.0) (2026-10-21)


### Features

* **acp:** show grep and glob as searches, not file reads ([#1583](https://github.com/matthewyjiang/rho/issues/1583)) ([20b23ed](https://github.com/matthewyjiang/rho/commit/20b23ede2c94e11c45344611aa4a795c09fbba66))

## [1.13.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v1.12.1...rho-agent-tools-v1.13.0) (2026-10-20)


### Features

* **tools:** default auto edit tool to str_replace and mark hashline legacy ([#1575](https://github.com/matthewyjiang/rho/issues/1575)) ([d5c2f77](https://github.com/matthewyjiang/rho/commit/d5c2f772284ec8a7365d2ee1a2340ed88274407d))


### Bug Fixes

* **acp:** show the running shell command in Zed tool cards ([#1577](https://github.com/matthewyjiang/rho/issues/1577)) ([bf62172](https://github.com/matthewyjiang/rho/commit/bf621725bb3aaff02127dc41d044505b7bbf90d4))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 5.13.0 to 5.12.2

## [1.12.1](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v1.12.0...rho-agent-tools-v1.12.1) (2026-10-19)


### Performance Improvements

* **codemode:** defer tool catalogs and reuse MCP validators ([#1566](https://github.com/matthewyjiang/rho/issues/1566)) ([b981f31](https://github.com/matthewyjiang/rho/commit/b981f3168907b74627bbe99bcc3b0048c8b3e48a))
* **tools:** avoid per-line allocations in numbered file views ([#1558](https://github.com/matthewyjiang/rho/issues/1558)) ([c18e2e9](https://github.com/matthewyjiang/rho/commit/c18e2e966cd0d4a7a0a9bbfba2e391e8aa3685af))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 5.12.0 to 5.12.1

## [1.12.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v1.11.1...rho-agent-tools-v1.12.0) (2026-10-18)


### Features

* **acp:** let editors answer rho's questions and approve plans to leave plan mode ([#1546](https://github.com/matthewyjiang/rho/issues/1546)) ([7183e5f](https://github.com/matthewyjiang/rho/commit/7183e5f0229a7f5021c8c785eb04114df205a5d7))

## [1.11.1](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v1.11.0...rho-agent-tools-v1.11.1) (2026-10-17)


### Bug Fixes

* **acp:** show file diffs for edit and write calls ([e528ee3](https://github.com/matthewyjiang/rho/commit/e528ee3e297581341b387c4e01c55ddbd04d523b))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 5.12.0 to 5.11.1

## [1.11.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v1.10.0...rho-agent-tools-v1.11.0) (2026-10-16)


### Features

* **acp:** load every mentioned skill in one host batch ([#1496](https://github.com/matthewyjiang/rho/issues/1496)) ([2cd6c5f](https://github.com/matthewyjiang/rho/commit/2cd6c5f107c4e607bc4fa547ce805ea6966475e3))

## [1.10.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v1.9.0...rho-agent-tools-v1.10.0) (2026-10-15)


### Features

* **tui:** let the model keep the prompt cache warm during long processes ([#1474](https://github.com/matthewyjiang/rho/issues/1474)) ([e45b48b](https://github.com/matthewyjiang/rho/commit/e45b48b8271d2c92a7514ea9078408a81524dfc4))

## [1.9.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v1.8.0...rho-agent-tools-v1.9.0) (2026-10-10)


### Features

* **todo:** keep task progress accessible across compaction ([#1441](https://github.com/matthewyjiang/rho/issues/1441)) ([77b31cc](https://github.com/matthewyjiang/rho/commit/77b31cc86882ecee3823661e31ed8197d6517302))

## [1.8.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v1.7.0...rho-agent-tools-v1.8.0) (2026-10-07)


### Features

* **hooks:** give after_tool_use hooks the real exit code and output of shell calls ([#1395](https://github.com/matthewyjiang/rho/issues/1395)) ([fad8ab5](https://github.com/matthewyjiang/rho/commit/fad8ab5aeb99891ff09bb294fb3d2f808c4c6866))

## [1.7.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v1.6.0...rho-agent-tools-v1.7.0) (2026-10-04)


### Features

* **tools:** Starlark code_mode scaffold (ToolHost + MCP path) ([#1365](https://github.com/matthewyjiang/rho/issues/1365)) ([c2d6771](https://github.com/matthewyjiang/rho/commit/c2d6771920172b03f957de762d316927b1282f8c))


### Bug Fixes

* **tools:** stop shell commands from suspending the tui ([#1385](https://github.com/matthewyjiang/rho/issues/1385)) ([22937d9](https://github.com/matthewyjiang/rho/commit/22937d93e96a553bbb0da8b857fbf074d80fc5e1))


### Performance Improvements

* **permissions:** stop auto-mode approvals from queueing behind each other ([#1391](https://github.com/matthewyjiang/rho/issues/1391)) ([6afc173](https://github.com/matthewyjiang/rho/commit/6afc173cf09a3ec535c8076b275c5fc88df98576))

## [1.6.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v1.5.0...rho-agent-tools-v1.6.0) (2026-09-29)


### Features

* **compaction:** recover from context-window overflows instead of failing the run ([#1282](https://github.com/matthewyjiang/rho/issues/1282)) ([7e614a7](https://github.com/matthewyjiang/rho/commit/7e614a7c04b29acafb057d273d14955fe8e6357d))


### Bug Fixes

* **tools:** make grep and glob honor negated globs like '!*_tests.rs' ([#1287](https://github.com/matthewyjiang/rho/issues/1287)) ([d81d328](https://github.com/matthewyjiang/rho/commit/d81d32859a0d1a759dd30e7df2f303f90168c2fb))

## [1.5.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v1.4.0...rho-agent-tools-v1.5.0) (2026-09-24)


### Features

* **tools:** let the model actually see images from read_file, skipping text-only models ([#1267](https://github.com/matthewyjiang/rho/issues/1267)) ([c6e5005](https://github.com/matthewyjiang/rho/commit/c6e50052f5e50d55fa54e6514d9848197939405b))
* **tui:** drop Ctrl+O hints from expandable cards ([#1261](https://github.com/matthewyjiang/rho/issues/1261)) ([367dfd4](https://github.com/matthewyjiang/rho/commit/367dfd47eaf231c6b692310738288f93965b3104))


### Bug Fixes

* **anthropic:** stop Opus 5.5 reasoning-off requests from 400ing and clean up dated prompts ([#1259](https://github.com/matthewyjiang/rho/issues/1259)) ([feefb38](https://github.com/matthewyjiang/rho/commit/feefb38d31e18097b4be2bd48734592975f98f8b))

## [1.4.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v1.3.2...rho-agent-tools-v1.4.0) (2026-09-21)


### Features

* **xai:** add grok-4.7 and toggle fast serving with /fast ([#1237](https://github.com/matthewyjiang/rho/issues/1237)) ([b45f01c](https://github.com/matthewyjiang/rho/commit/b45f01c86b6bbdcdfd5e29b2acadcfaf3467d50a))

## [1.3.2](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v1.3.1...rho-agent-tools-v1.3.2) (2026-09-21)


### Bug Fixes

* **compaction:** honor provider usage at automatic thresholds ([#1224](https://github.com/matthewyjiang/rho/issues/1224)) ([2b0fdf5](https://github.com/matthewyjiang/rho/commit/2b0fdf5e6f2fc97c8a00c41994fc7656bdab594e))
* **windows:** repair workflows, process cleanup, and terminal input ([#1226](https://github.com/matthewyjiang/rho/issues/1226)) ([8ec7d1a](https://github.com/matthewyjiang/rho/commit/8ec7d1accd80f3d4c5da3f5ae056a0c3e83cb654))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 5.5.0 to 5.4.1

## [1.3.1](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v1.3.0...rho-agent-tools-v1.3.1) (2026-09-12)


### Bug Fixes

* **tools:** let permissions govern patch paths ([#1214](https://github.com/matthewyjiang/rho/issues/1214)) ([86fe2cc](https://github.com/matthewyjiang/rho/commit/86fe2cc6f45ba0989299e25c1a2d07f6ae58e794))

## [1.3.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v1.2.0...rho-agent-tools-v1.3.0) (2026-09-10)


### Features

* **computer:** add opt-in desktop control through Cua Driver ([#1200](https://github.com/matthewyjiang/rho/issues/1200)) ([8fb622a](https://github.com/matthewyjiang/rho/commit/8fb622a7b3f5db7b756ee27892bad8723fbb4827))


### Bug Fixes

* **tui:** resize generated images before rendering previews ([#1196](https://github.com/matthewyjiang/rho/issues/1196)) ([abe2ebd](https://github.com/matthewyjiang/rho/commit/abe2ebd3d6541ada1576e53ebcaee7e7039dc12d))

## [1.2.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v1.1.1...rho-agent-tools-v1.2.0) (2026-09-06)


### Features

* **questionnaire:** allow explicit timed fallback answers ([#1184](https://github.com/matthewyjiang/rho/issues/1184)) ([3f66de5](https://github.com/matthewyjiang/rho/commit/3f66de57ad35b82847a7e43d98eea6c667bebf30))

## [1.1.1](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v1.1.0...rho-agent-tools-v1.1.1) (2026-09-05)


### Bug Fixes

* **runtime:** reconcile background notifications before completion ([#1166](https://github.com/matthewyjiang/rho/issues/1166)) ([b5630f6](https://github.com/matthewyjiang/rho/commit/b5630f671233519a3036608534f52d8ea8a51ac7))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 5.3.0 to 5.2.1

## [1.1.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v1.0.4...rho-agent-tools-v1.1.0) (2026-09-04)


### Features

* **openai:** forward mid-turn steering over the Codex websocket on gpt-6-astra ([#1150](https://github.com/matthewyjiang/rho/issues/1150)) ([3628bda](https://github.com/matthewyjiang/rho/commit/3628bda95035a5b13da18f1bd42404622d1a39cd))

## [1.0.4](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v1.0.3...rho-agent-tools-v1.0.4) (2026-09-03)


### Bug Fixes

* **compaction:** /compact always shrinks context on large-window models ([#1132](https://github.com/matthewyjiang/rho/issues/1132)) ([d7522b6](https://github.com/matthewyjiang/rho/commit/d7522b68b9c224e11092ad16d95717156b6b7452))
* **tools:** bash tool keeps mise/nix/direnv PATH entries from the launching shell ([#1148](https://github.com/matthewyjiang/rho/issues/1148)) ([589b890](https://github.com/matthewyjiang/rho/commit/589b8905b1c4f6cc45376cdce1bf805c10bef4fc))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 5.2.0 to 5.1.2

## [1.0.3](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v1.0.2...rho-agent-tools-v1.0.3) (2026-08-30)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 5.1.0 to 5.1.1

## [1.0.2](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v1.0.1...rho-agent-tools-v1.0.2) (2026-08-30)


### Bug Fixes

* **tools:** search a named file path ([#1084](https://github.com/matthewyjiang/rho/issues/1084)) ([f9dc51b](https://github.com/matthewyjiang/rho/commit/f9dc51b45bf2dd8bdd6eab9bba04ee2e57db5759))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 5.0.0 to 5.1.0

## [1.0.1](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v1.0.0...rho-agent-tools-v1.0.1) (2026-08-27)


### Bug Fixes

* **deps:** patch h2, lopdf, webbrowser, and quick-xml CVEs ([#1069](https://github.com/matthewyjiang/rho/issues/1069)) ([453be34](https://github.com/matthewyjiang/rho/commit/453be34aadd44faa3063bf813fd14007e95c2774))

## [1.0.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.20.1...rho-agent-tools-v1.0.0) (2026-08-27)


### ⚠ BREAKING CHANGES

* rho-sdk removes RunEvent::ProviderActivity and the PROVIDER_ACTIVITY_* constants, collapses ProviderStreamResetReason retryable variants into RetryableFailure { kind, retry_after }, removes ModelCallMetrics::output_tokens_per_second, adds revision to RunEvent::Failed, folds ContextEstimated into StepStarted, and replaces the stringly generation-output-token carriers with a typed ModelCallMetrics::generation_output_tokens metric and ModelEvent::GenerationOutputTokens variant. rho-providers adds ProviderId::OpenAiCompatible for config-defined hosts, folds CustomProviderOptions into CustomProviderSpec (removing the _with_lookup/ _with_options funnels), makes providers() include custom hosts (removing visible_providers), removes deprecated registry API-base re-exports and ProviderRuntime::same_family, and drops the CredentialStore parameter from OpenAiProvider::new_with_identity. rho-tools removes the edit_file tool-name alias, the write_file frontmatter alias, and the EditToolKind type alias.

### Code Refactoring

* pay down all NEXT_MAJOR debt for the next major, net -986 lines ([#1062](https://github.com/matthewyjiang/rho/issues/1062)) ([0e17bdb](https://github.com/matthewyjiang/rho/commit/0e17bdb5e9fa21440fffbbe00171830ac0d1d3c2))

## [0.20.1](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.20.0...rho-agent-tools-v0.20.1) (2026-08-25)


### Performance Improvements

* cut hot-path costs in grep, session persistence, and live TUI rendering ([#1027](https://github.com/matthewyjiang/rho/issues/1027)) ([9cf4ad7](https://github.com/matthewyjiang/rho/commit/9cf4ad73149ebcaffbe760481618cac9bb02a061))

## [0.20.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.19.0...rho-agent-tools-v0.20.0) (2026-08-21)


### Features

* **acp:** let hosts set reasoning through thought_level ([#1015](https://github.com/matthewyjiang/rho/issues/1015)) ([5cda8e8](https://github.com/matthewyjiang/rho/commit/5cda8e8308682fa13c9d6001ec12989f0d030bb4))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 4.1.1 to 4.2.0

## [0.19.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.18.1...rho-agent-tools-v0.19.0) (2026-08-20)


### Features

* **tools:** mint hashline tags only for the hashline edit tool ([#1000](https://github.com/matthewyjiang/rho/issues/1000)) ([2fa3c2c](https://github.com/matthewyjiang/rho/commit/2fa3c2c35280f79cb53826cf3cc863421fcd18d0))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 4.1.0 to 4.1.1

## [0.18.1](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.18.0...rho-agent-tools-v0.18.1) (2026-08-18)


### Performance Improvements

* **tools:** cut tokens from web, process, and shell results ([#980](https://github.com/matthewyjiang/rho/issues/980)) ([c103ec0](https://github.com/matthewyjiang/rho/commit/c103ec0d6d46896f735074413369cc471c95a750))

## [0.18.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.17.1...rho-agent-tools-v0.18.0) (2026-08-17)


### Features

* **xai:** let grok generate and edit images in the conversation ([#967](https://github.com/matthewyjiang/rho/issues/967)) ([47c03c1](https://github.com/matthewyjiang/rho/commit/47c03c1d2b13864d32a69b27c21da4db54572e0e))

## [0.17.1](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.17.0...rho-agent-tools-v0.17.1) (2026-08-15)


### Performance Improvements

* **tools:** stream hashline digest, zero-alloc grep lines, and dirty-check shell stream ([#927](https://github.com/matthewyjiang/rho/issues/927)) ([580a774](https://github.com/matthewyjiang/rho/commit/580a7742e6f268240874bf0df4987353c90bf4b4))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 4.0.0 to 4.0.1

## [0.17.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.16.0...rho-agent-tools-v0.17.0) (2026-08-12)


### Features

* **permission:** rename Auto to Bypass and add classifier Auto ([#870](https://github.com/matthewyjiang/rho/issues/870)) ([3192daa](https://github.com/matthewyjiang/rho/commit/3192daa713f7202f44727ec4acb83d0c646d1286))
* **tui:** count up shell runtime next to timeout ([#871](https://github.com/matthewyjiang/rho/issues/871)) ([7c55124](https://github.com/matthewyjiang/rho/commit/7c55124aa43fb40db414c7be01ab68e36dfb0441))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 3.1.0 to 4.0.0

## [0.16.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.15.1...rho-agent-tools-v0.16.0) (2026-08-11)


### Features

* **subagents:** add parent-child plain-text messaging for Rho runtime ([#852](https://github.com/matthewyjiang/rho/issues/852)) ([dd25d8e](https://github.com/matthewyjiang/rho/commit/dd25d8e3e48fd531e777e31fcad9c948a2a9ebfe))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 2.1.0 to 3.0.0

## [0.15.1](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.15.0...rho-agent-tools-v0.15.1) (2026-08-10)


### Bug Fixes

* **tools:** reject shell timeout_seconds of zero consistently ([#843](https://github.com/matthewyjiang/rho/issues/843)) ([c379aec](https://github.com/matthewyjiang/rho/commit/c379aeca8ad0dd2ad53a33df66f967782206db78))

## [0.15.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.14.0...rho-agent-tools-v0.15.0) (2026-08-10)


### Features

* **config:** mid-session edit tool, advisor, and auto preference ([#840](https://github.com/matthewyjiang/rho/issues/840)) ([423d026](https://github.com/matthewyjiang/rho/commit/423d02690edee36a6dc692ac25d8fd9013d33139))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.18.0 to 2.0.0

## [0.14.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.13.0...rho-agent-tools-v0.14.0) (2026-08-08)


### Features

* **auth:** add configurable credential storage ([#478](https://github.com/matthewyjiang/rho/issues/478)) ([e778eda](https://github.com/matthewyjiang/rho/commit/e778edab71ec7e3c2f21137760f53bd0b8089469))
* **documents:** add bounded document extraction and attachments ([#669](https://github.com/matthewyjiang/rho/issues/669)) ([d1ec3cd](https://github.com/matthewyjiang/rho/commit/d1ec3cd5d8f5683c7b8de0047070a6029bb1ec33))
* readmes for extracted library crates ([#388](https://github.com/matthewyjiang/rho/issues/388)) ([92c234d](https://github.com/matthewyjiang/rho/commit/92c234d6ef15ff85f7b68cb31ebdb479cb81f022))
* **sdk:** execute independent tool calls concurrently ([#459](https://github.com/matthewyjiang/rho/issues/459)) ([0bb5a83](https://github.com/matthewyjiang/rho/commit/0bb5a830adc191d09ab40726577483c72cecf74f))
* **sessions:** add workspace rewind checkpoints ([#638](https://github.com/matthewyjiang/rho/issues/638)) ([5a90b2d](https://github.com/matthewyjiang/rho/commit/5a90b2db5b1170f2701cbac1c0c7d056f9158754))
* **tools:** add in-process grep and glob workspace tools ([#554](https://github.com/matthewyjiang/rho/issues/554)) ([e422a99](https://github.com/matthewyjiang/rho/commit/e422a990332afff330b096d8960d4e0fa07a5838))
* **tools:** add selectable edit formats ([#820](https://github.com/matthewyjiang/rho/issues/820)) ([5db37d0](https://github.com/matthewyjiang/rho/commit/5db37d0bf714afbf28e91e3f0e66c2e8b807b659))
* **tools:** extract pdf content with pdf-inspector ([#687](https://github.com/matthewyjiang/rho/issues/687)) ([ce92355](https://github.com/matthewyjiang/rho/commit/ce92355e74a56ab11d7f2cf35ff3d246e34310d2))
* **tools:** replace edit_file with codex-style apply_patch ([#653](https://github.com/matthewyjiang/rho/issues/653)) ([eef1555](https://github.com/matthewyjiang/rho/commit/eef155521c5492b9c7f34507e82b6b7f46b896a8))
* **tools:** restore simple edit_file ([#658](https://github.com/matthewyjiang/rho/issues/658)) ([ffac70f](https://github.com/matthewyjiang/rho/commit/ffac70f6d58d1532a4eedefbdc99463402adbf7b))
* **tui:** borderless code, mermaid, and math blocks with syntect highlighting ([#825](https://github.com/matthewyjiang/rho/issues/825)) ([f0614a8](https://github.com/matthewyjiang/rho/commit/f0614a88d035f0465adbddccc830207d5366450f))
* **tui:** render read file image previews ([#393](https://github.com/matthewyjiang/rho/issues/393)) ([52165ec](https://github.com/matthewyjiang/rho/commit/52165eccb9429cbfe80c6ec1390aa5e97be19df8))
* **tui:** stream apply_patch diff cards ([#657](https://github.com/matthewyjiang/rho/issues/657)) ([e2c932e](https://github.com/matthewyjiang/rho/commit/e2c932e377f15ddfaab1e4700aa7d6f4e8ed0417))
* **tui:** unify tool transcript cards as Call + Children ([#586](https://github.com/matthewyjiang/rho/issues/586)) ([ce52cdd](https://github.com/matthewyjiang/rho/commit/ce52cddb6dbf0ac1b2878b6f3bd468a87547f8fa))


### Bug Fixes

* **agents:** clarify foreground agent batch behavior ([#606](https://github.com/matthewyjiang/rho/issues/606)) ([9574e48](https://github.com/matthewyjiang/rho/commit/9574e4836a3c6e14eb28bc5863b8d2abc334e140))
* **errors:** surface failures that were silently swallowed ([#546](https://github.com/matthewyjiang/rho/issues/546)) ([1d4eee3](https://github.com/matthewyjiang/rho/commit/1d4eee3ea2e45d459897198d48babbe3ded3bf19))
* **release:** guard publishable crate version bumps ([#424](https://github.com/matthewyjiang/rho/issues/424)) ([4b39b58](https://github.com/matthewyjiang/rho/commit/4b39b58cb09a2815be4d5350c2b0e0a831a426fe))
* **sdk:** recover failed 1.17.1 release packaging ([#587](https://github.com/matthewyjiang/rho/issues/587)) ([224189e](https://github.com/matthewyjiang/rho/commit/224189e2d4fc2ec5f23cb88d80065d82c91ef40b))
* **sdk:** recover failed 1.32.0 release packaging ([#792](https://github.com/matthewyjiang/rho/issues/792)) ([a782145](https://github.com/matthewyjiang/rho/commit/a782145820f2924a47140f9e8cd8e3cbd13be8a3))
* **tools:** bound the timeout drain so escaped processes cannot stall bash ([#342](https://github.com/matthewyjiang/rho/issues/342)) ([414850f](https://github.com/matthewyjiang/rho/commit/414850fd374315f85691323d6bcf5615880da0d2))
* **tools:** scrub provider credential env vars from child processes ([#502](https://github.com/matthewyjiang/rho/issues/502)) ([6d66913](https://github.com/matthewyjiang/rho/commit/6d669135caa7aa160f8c81c109f0c99736b70e63))
* **tui:** drop duplicate paths on multi-file edit cards ([#826](https://github.com/matthewyjiang/rho/issues/826)) ([16c98e3](https://github.com/matthewyjiang/rho/commit/16c98e3c1898cbb885e71366a940efeaa52aa688))
* **tui:** paste image paths and fall back kitty under herdr ([#504](https://github.com/matthewyjiang/rho/issues/504)) ([c140bfe](https://github.com/matthewyjiang/rho/commit/c140bfe6994f4ffc42756075ec801eff6e63ce40))
* **tui:** validate dropped file attachments ([#677](https://github.com/matthewyjiang/rho/issues/677)) ([1c62a3d](https://github.com/matthewyjiang/rho/commit/1c62a3d638328bc829350f1cf32649fd58f7abcb))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.17.2 to 1.17.3

## [0.12.6](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.12.5...rho-agent-tools-v0.12.6) (2026-08-07)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.17.1 to 1.17.2

## [0.12.5](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.12.4...rho-agent-tools-v0.12.5) (2026-08-07)


### Bug Fixes

* **sdk:** recover failed 1.32.0 release packaging ([#792](https://github.com/matthewyjiang/rho/issues/792)) ([a782145](https://github.com/matthewyjiang/rho/commit/a782145820f2924a47140f9e8cd8e3cbd13be8a3))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.17.0 to 1.17.1

## [0.12.4](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.12.3...rho-agent-tools-v0.12.4) (2026-08-06)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.16.0 to 1.17.0

## [0.12.3](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.12.2...rho-agent-tools-v0.12.3) (2026-08-04)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.15.2 to 1.16.0

## [0.12.2](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.12.1...rho-agent-tools-v0.12.2) (2026-08-04)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.15.1 to 1.15.2

## [0.12.1](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.12.0...rho-agent-tools-v0.12.1) (2026-08-03)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.15.0 to 1.15.1

## [0.12.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.11.1...rho-agent-tools-v0.12.0) (2026-08-02)


### Features

* **tools:** extract pdf content with pdf-inspector ([#687](https://github.com/matthewyjiang/rho/issues/687)) ([ce92355](https://github.com/matthewyjiang/rho/commit/ce92355e74a56ab11d7f2cf35ff3d246e34310d2))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.14.0 to 1.15.0

## [0.11.1](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.11.0...rho-agent-tools-v0.11.1) (2026-07-31)


### Bug Fixes

* **tui:** validate dropped file attachments ([#677](https://github.com/matthewyjiang/rho/issues/677)) ([1c62a3d](https://github.com/matthewyjiang/rho/commit/1c62a3d638328bc829350f1cf32649fd58f7abcb))

## [0.11.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.10.1...rho-agent-tools-v0.11.0) (2026-07-31)


### Features

* **documents:** add bounded document extraction and attachments ([#669](https://github.com/matthewyjiang/rho/issues/669)) ([d1ec3cd](https://github.com/matthewyjiang/rho/commit/d1ec3cd5d8f5683c7b8de0047070a6029bb1ec33))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.13.1 to 1.14.0

## [0.10.1](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.10.0...rho-agent-tools-v0.10.1) (2026-07-30)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.13.0 to 1.13.1

## [0.10.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.9.0...rho-agent-tools-v0.10.0) (2026-07-30)


### Features

* **tools:** restore simple edit_file ([#658](https://github.com/matthewyjiang/rho/issues/658)) ([ffac70f](https://github.com/matthewyjiang/rho/commit/ffac70f6d58d1532a4eedefbdc99463402adbf7b))
* **tui:** stream apply_patch diff cards ([#657](https://github.com/matthewyjiang/rho/issues/657)) ([e2c932e](https://github.com/matthewyjiang/rho/commit/e2c932e377f15ddfaab1e4700aa7d6f4e8ed0417))

## [0.9.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.8.0...rho-agent-tools-v0.9.0) (2026-07-30)


### Features

* **tools:** replace edit_file with codex-style apply_patch ([#653](https://github.com/matthewyjiang/rho/issues/653)) ([eef1555](https://github.com/matthewyjiang/rho/commit/eef155521c5492b9c7f34507e82b6b7f46b896a8))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.12.2 to 1.13.0

## [0.8.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.7.4...rho-agent-tools-v0.8.0) (2026-07-29)


### Features

* **sessions:** add workspace rewind checkpoints ([#638](https://github.com/matthewyjiang/rho/issues/638)) ([5a90b2d](https://github.com/matthewyjiang/rho/commit/5a90b2db5b1170f2701cbac1c0c7d056f9158754))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.12.1 to 1.12.2

## [0.7.4](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.7.3...rho-agent-tools-v0.7.4) (2026-07-28)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.12.0 to 1.12.1

## [0.7.3](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.7.2...rho-agent-tools-v0.7.3) (2026-07-28)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.11.0 to 1.12.0

## [0.7.2](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.7.1...rho-agent-tools-v0.7.2) (2026-07-28)


### Bug Fixes

* **agents:** clarify foreground agent batch behavior ([#606](https://github.com/matthewyjiang/rho/issues/606)) ([9574e48](https://github.com/matthewyjiang/rho/commit/9574e4836a3c6e14eb28bc5863b8d2abc334e140))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.10.3 to 1.11.0

## [0.7.1](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.7.0...rho-agent-tools-v0.7.1) (2026-07-27)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.10.2 to 1.10.3

## [0.7.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.6.2...rho-agent-tools-v0.7.0) (2026-07-27)


### Features

* **tui:** unify tool transcript cards as Call + Children ([#586](https://github.com/matthewyjiang/rho/issues/586)) ([ce52cdd](https://github.com/matthewyjiang/rho/commit/ce52cddb6dbf0ac1b2878b6f3bd468a87547f8fa))

## [0.6.2](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.6.1...rho-agent-tools-v0.6.2) (2026-07-27)


### Bug Fixes

* **sdk:** recover failed 1.17.1 release packaging ([#587](https://github.com/matthewyjiang/rho/issues/587)) ([224189e](https://github.com/matthewyjiang/rho/commit/224189e2d4fc2ec5f23cb88d80065d82c91ef40b))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.10.1 to 1.10.2

## [0.6.1](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.6.0...rho-agent-tools-v0.6.1) (2026-07-26)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.10.0 to 1.10.1

## [0.6.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.5.6...rho-agent-tools-v0.6.0) (2026-07-26)


### Features

* **tools:** add in-process grep and glob workspace tools ([#554](https://github.com/matthewyjiang/rho/issues/554)) ([e422a99](https://github.com/matthewyjiang/rho/commit/e422a990332afff330b096d8960d4e0fa07a5838))

## [0.5.6](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.5.5...rho-agent-tools-v0.5.6) (2026-07-25)


### Bug Fixes

* **errors:** surface failures that were silently swallowed ([#546](https://github.com/matthewyjiang/rho/issues/546)) ([1d4eee3](https://github.com/matthewyjiang/rho/commit/1d4eee3ea2e45d459897198d48babbe3ded3bf19))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.9.0 to 1.10.0

## [0.5.5](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.5.4...rho-agent-tools-v0.5.5) (2026-07-24)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.8.0 to 1.9.0

## [0.5.4](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.5.3...rho-agent-tools-v0.5.4) (2026-07-23)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.7.2 to 1.8.0

## [0.5.3](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.5.2...rho-agent-tools-v0.5.3) (2026-07-22)


### Bug Fixes

* **tui:** paste image paths and fall back kitty under herdr ([#504](https://github.com/matthewyjiang/rho/issues/504)) ([c140bfe](https://github.com/matthewyjiang/rho/commit/c140bfe6994f4ffc42756075ec801eff6e63ce40))

## [0.5.2](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.5.1...rho-agent-tools-v0.5.2) (2026-07-22)


### Bug Fixes

* **tools:** scrub provider credential env vars from child processes ([#502](https://github.com/matthewyjiang/rho/issues/502)) ([6d66913](https://github.com/matthewyjiang/rho/commit/6d669135caa7aa160f8c81c109f0c99736b70e63))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.7.1 to 1.7.2

## [0.5.1](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.5.0...rho-agent-tools-v0.5.1) (2026-07-22)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.7.0 to 1.7.1

## [0.5.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.4.0...rho-agent-tools-v0.5.0) (2026-07-22)


### Features

* **auth:** add configurable credential storage ([#478](https://github.com/matthewyjiang/rho/issues/478)) ([e778eda](https://github.com/matthewyjiang/rho/commit/e778edab71ec7e3c2f21137760f53bd0b8089469))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.6.0 to 1.7.0

## [0.4.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.3.3...rho-agent-tools-v0.4.0) (2026-07-21)


### Features

* **sdk:** execute independent tool calls concurrently ([#459](https://github.com/matthewyjiang/rho/issues/459)) ([0bb5a83](https://github.com/matthewyjiang/rho/commit/0bb5a830adc191d09ab40726577483c72cecf74f))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.5.0 to 1.6.0

## [0.3.3](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.3.2...rho-agent-tools-v0.3.3) (2026-07-20)


### Bug Fixes

* **tools:** bound the timeout drain so escaped processes cannot stall bash ([#342](https://github.com/matthewyjiang/rho/issues/342)) ([414850f](https://github.com/matthewyjiang/rho/commit/414850fd374315f85691323d6bcf5615880da0d2))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.4.0 to 1.5.0

## [0.3.2](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.3.1...rho-agent-tools-v0.3.2) (2026-07-20)


### Bug Fixes

* **release:** guard publishable crate version bumps ([#424](https://github.com/matthewyjiang/rho/issues/424)) ([4b39b58](https://github.com/matthewyjiang/rho/commit/4b39b58cb09a2815be4d5350c2b0e0a831a426fe))

## [0.3.1](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.3.0...rho-agent-tools-v0.3.1) (2026-07-20)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.3.0 to 1.4.0

## [0.3.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.2.0...rho-agent-tools-v0.3.0) (2026-07-18)


### Features

* **tui:** render read file image previews ([#393](https://github.com/matthewyjiang/rho/issues/393)) ([52165ec](https://github.com/matthewyjiang/rho/commit/52165eccb9429cbfe80c6ec1390aa5e97be19df8))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.1.0 to 1.3.0

## [0.2.0](https://github.com/matthewyjiang/rho/compare/rho-agent-tools-v0.1.0...rho-agent-tools-v0.2.0) (2026-07-18)


### Features

* readmes for extracted library crates ([#388](https://github.com/matthewyjiang/rho/issues/388)) ([92c234d](https://github.com/matthewyjiang/rho/commit/92c234d6ef15ff85f7b68cb31ebdb479cb81f022))
