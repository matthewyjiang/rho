# Changelog

## [4.0.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.46.0...rho-coding-agent-v4.0.0) (2027-01-02)


### ⚠ BREAKING CHANGES

* **providers:** read Anthropic from a file ([#3603](https://github.com/matthewyjiang/rho/issues/3603))
* **protocol:** give the remaining messages one type each ([#3606](https://github.com/matthewyjiang/rho/issues/3606))
* **providers:** read Mistral and OpenCode from files ([#3600](https://github.com/matthewyjiang/rho/issues/3600))
* **extensions:** keep extensions in one place ([#3593](https://github.com/matthewyjiang/rho/issues/3593))
* **protocol:** give the hello, status and pairing one type each ([#3578](https://github.com/matthewyjiang/rho/issues/3578))
* **protocol:** give each session message one type
* **protocol:** give each session message one type ([#3575](https://github.com/matthewyjiang/rho/issues/3575))
* **providers:** read Kimi Code from a file ([#3572](https://github.com/matthewyjiang/rho/issues/3572))
* **providers:** share setup forms between first run and login ([#3524](https://github.com/matthewyjiang/rho/issues/3524))
* **providers:** read TypeSafe, OpenRouter and Moonshot AI from files ([#3566](https://github.com/matthewyjiang/rho/issues/3566))
* **protocol:** speak 0.2 and name the older side of a link ([#3553](https://github.com/matthewyjiang/rho/issues/3553))
* **daemon:** `rho daemon serve --http` and `rho mcp serve --http` are removed. The daemon serves the bridge (`rho daemon bridge setup`) and MCP over HTTP (`rho mcp setup`) itself; a bridge service rho installed moves by itself.
* **config:** remove the old key names open_sessions and open_background ([#3558](https://github.com/matthewyjiang/rho/issues/3558))
* **cli:** remove the old bot, bridge pair and MCP remote commands ([#3550](https://github.com/matthewyjiang/rho/issues/3550))
* **config:** stop converting Rho 2.x settings ([#3544](https://github.com/matthewyjiang/rho/issues/3544))
* **acp:** remove rho acp --t3code ([#3543](https://github.com/matthewyjiang/rho/issues/3543))

### Features

* **acp:** remove rho acp --t3code ([#3543](https://github.com/matthewyjiang/rho/issues/3543)) ([acce17e](https://github.com/matthewyjiang/rho/commit/acce17e71673820e58d51d56ab34823f42f8ec6f))
* **cli:** remove the old bot, bridge pair and MCP remote commands ([#3550](https://github.com/matthewyjiang/rho/issues/3550)) ([e2730f0](https://github.com/matthewyjiang/rho/commit/e2730f064d5920161618cd665e864a61af474f94))
* **config:** remove the old key names open_sessions and open_background ([#3558](https://github.com/matthewyjiang/rho/issues/3558)) ([429a284](https://github.com/matthewyjiang/rho/commit/429a284a39d066b97377f1907b3b86f8ec4d340f))
* **config:** stop converting Rho 2.x settings ([#3544](https://github.com/matthewyjiang/rho/issues/3544)) ([55cdde0](https://github.com/matthewyjiang/rho/commit/55cdde009e98593703d6a469d98346bf88a3bdea))
* **daemon:** run the bridge and MCP server only in the daemon ([#3556](https://github.com/matthewyjiang/rho/issues/3556)) ([10e8d04](https://github.com/matthewyjiang/rho/commit/10e8d0416ebbf6b1e0a33a1e00a7ed696f8b2321))
* **extensions:** connect Codeberg, Gitea and GitCafe with built-in extensions ([#3535](https://github.com/matthewyjiang/rho/issues/3535)) ([768599a](https://github.com/matthewyjiang/rho/commit/768599a0ac8bcc3f657599ddb5aad03ba3a340aa))
* **extensions:** describe what a provider's file can say in Rust types ([#3598](https://github.com/matthewyjiang/rho/issues/3598)) ([f5b54cb](https://github.com/matthewyjiang/rho/commit/f5b54cb7fc0dd9e970e56dd88e28110ab19f63de))
* **extensions:** keep extensions in one place ([#3593](https://github.com/matthewyjiang/rho/issues/3593)) ([fab6836](https://github.com/matthewyjiang/rho/commit/fab6836d9956ce3b2b411116eefb875fa48d1db8))
* **extensions:** let scripts pass input and named variables to programs ([#3580](https://github.com/matthewyjiang/rho/issues/3580)) ([c4faad7](https://github.com/matthewyjiang/rho/commit/c4faad7c96bc025222fe22b84d1b47fc25136bd6))
* **extensions:** show extensions by their declared name ([#3577](https://github.com/matthewyjiang/rho/issues/3577)) ([5c5923a](https://github.com/matthewyjiang/rho/commit/5c5923a9d50e00c01605f34277c5408afee07f69))
* keep caches, logs and plugin state in state ([#3563](https://github.com/matthewyjiang/rho/issues/3563)) ([148e443](https://github.com/matthewyjiang/rho/commit/148e44321fa1005d582fc24ab3f1d8b1e3076378))
* keep new background processes' files in state ([#3564](https://github.com/matthewyjiang/rho/issues/3564)) ([cf3de20](https://github.com/matthewyjiang/rho/commit/cf3de2010945ee6073e4bfabb39c19e01c51d34c))
* **protocol:** read only what was said from a session's history ([#3560](https://github.com/matthewyjiang/rho/issues/3560)) ([f6480c1](https://github.com/matthewyjiang/rho/commit/f6480c126bff81be6dcf542057431c03146854d9))
* **protocol:** speak 0.2 and name the older side of a link ([#3553](https://github.com/matthewyjiang/rho/issues/3553)) ([6eff021](https://github.com/matthewyjiang/rho/commit/6eff021f0c46ee631665094fb69f0e95d502546b))
* **providers:** read /limits of Kimi Code in its file ([#3581](https://github.com/matthewyjiang/rho/issues/3581)) ([87db9c3](https://github.com/matthewyjiang/rho/commit/87db9c3a7ab958a469f49f04c4fa89220e19bc83))
* **providers:** read Anthropic from a file ([#3603](https://github.com/matthewyjiang/rho/issues/3603)) ([545d142](https://github.com/matthewyjiang/rho/commit/545d1429c85b19b5f68f276e7cb6b99a724b26d5))
* **providers:** read Kimi Code from a file ([#3572](https://github.com/matthewyjiang/rho/issues/3572)) ([3eb63f5](https://github.com/matthewyjiang/rho/commit/3eb63f57dd1b57d59f122a81c09194613ad1eb46))
* **providers:** read Mistral and OpenCode from files ([#3600](https://github.com/matthewyjiang/rho/issues/3600)) ([b3ed741](https://github.com/matthewyjiang/rho/commit/b3ed741a0be964d0758dda6546523f43368e2503))
* **providers:** read Poolside, MiniMax and Qwen from files ([#3534](https://github.com/matthewyjiang/rho/issues/3534)) ([42dfc1c](https://github.com/matthewyjiang/rho/commit/42dfc1c853a9522ec926f300b61f00ce27d57981))
* **providers:** read TypeSafe, OpenRouter and Moonshot AI from files ([#3566](https://github.com/matthewyjiang/rho/issues/3566)) ([8103de9](https://github.com/matthewyjiang/rho/commit/8103de931f498e474a733e3bbb8db7d94a843c72))
* **providers:** share setup forms between first run and login ([#3524](https://github.com/matthewyjiang/rho/issues/3524)) ([9475bfa](https://github.com/matthewyjiang/rho/commit/9475bfa3f0089244cc0de143f16d0b30d6a01244))
* **sessions:** remove an added directory from a session ([#3590](https://github.com/matthewyjiang/rho/issues/3590)) ([670c85e](https://github.com/matthewyjiang/rho/commit/670c85e88025aa7760e9a3b4ee656fc0920ca941))
* **tui:** scroll and select with the mouse in side panels ([#3601](https://github.com/matthewyjiang/rho/issues/3601)) ([3357c89](https://github.com/matthewyjiang/rho/commit/3357c89e90dffaae531726ca6ef9e871ba06a326))
* **tui:** show uncommitted changes in a panel beside the chat ([#3576](https://github.com/matthewyjiang/rho/issues/3576)) ([46a5c42](https://github.com/matthewyjiang/rho/commit/46a5c4210565cf2332058af5768cbd4a4ac5cb58))
* **worktrees:** add new worktrees in work/worktrees ([#3565](https://github.com/matthewyjiang/rho/issues/3565)) ([9cbc5a6](https://github.com/matthewyjiang/rho/commit/9cbc5a601a0da357e7ca7289386014c09ff04947))


### Bug Fixes

* **daemon:** tell the agent a workflow's result again when a restart lost it ([#3571](https://github.com/matthewyjiang/rho/issues/3571)) ([21f4bd1](https://github.com/matthewyjiang/rho/commit/21f4bd110ecacca98cdbde407601f7da64cbbad5))
* **forges:** say in rho forge check when resolve is never asked ([#3588](https://github.com/matthewyjiang/rho/issues/3588)) ([4917758](https://github.com/matthewyjiang/rho/commit/4917758567f8ea889084b2c61114511cd1f840c0))
* **install:** put rho in place in one step, also while it runs ([#3586](https://github.com/matthewyjiang/rho/issues/3586)) ([19ce550](https://github.com/matthewyjiang/rho/commit/19ce55055cad6dd615ed197b4910e9527a8b1548))
* **process:** don't wait for processes a finished program left behind ([#3567](https://github.com/matthewyjiang/rho/issues/3567)) ([f793325](https://github.com/matthewyjiang/rho/commit/f793325c36013c8e52bd8c1dd3a9716e9ab32d44))
* say what to change in the errors people meet on the way to 4.0 ([#3608](https://github.com/matthewyjiang/rho/issues/3608)) ([2bad24c](https://github.com/matthewyjiang/rho/commit/2bad24cba24623fff318fc8e24c68d80a1f26bcf))
* **tui:** make colored text readable on selected and hovered rows ([#3574](https://github.com/matthewyjiang/rho/issues/3574)) ([db52fc9](https://github.com/matthewyjiang/rho/commit/db52fc9ed412744a6001292ed591c0106c78e386))
* **tui:** make dim text readable on selected and hovered rows ([#3557](https://github.com/matthewyjiang/rho/issues/3557)) ([94422c9](https://github.com/matthewyjiang/rho/commit/94422c995c36fb4a90003e38b5628de86cdc498d))
* **tui:** say once what to do in a window older than its daemon ([#3587](https://github.com/matthewyjiang/rho/issues/3587)) ([f74d39e](https://github.com/matthewyjiang/rho/commit/f74d39e0cc56461acd56748c4efcaf8629c3e55b))
* **tui:** send a pull request comment on Enter right after a paste ([#3579](https://github.com/matthewyjiang/rho/issues/3579)) ([0e8878d](https://github.com/matthewyjiang/rho/commit/0e8878d6be824dc35d49bf2c8a148488bcbb8618))
* **tui:** send on Enter after an arrow key or Esc that follows quick typing ([#3583](https://github.com/matthewyjiang/rho/issues/3583)) ([98286e8](https://github.com/matthewyjiang/rho/commit/98286e893061cb20f93f97b24b45c383b1b923d6))
* **update:** always find the newest beta, and go back to Stable with 4.0.0 ([#3589](https://github.com/matthewyjiang/rho/issues/3589)) ([c7eaa12](https://github.com/matthewyjiang/rho/commit/c7eaa124abb85e43869195af44884fae3381987d))


### Performance Improvements

* **advisor:** keep the reviewed conversation cacheable between calls ([#3599](https://github.com/matthewyjiang/rho/issues/3599)) ([a8c4332](https://github.com/matthewyjiang/rho/commit/a8c433253f0734529f3a22db910857714fac31a1))


### Code Refactoring

* **protocol:** give each session message one type ([b3bf2ef](https://github.com/matthewyjiang/rho/commit/b3bf2ef5f03f9bb9c43f11b297f16b5a586ba04c))
* **protocol:** give each session message one type ([#3575](https://github.com/matthewyjiang/rho/issues/3575)) ([b3bf2ef](https://github.com/matthewyjiang/rho/commit/b3bf2ef5f03f9bb9c43f11b297f16b5a586ba04c))
* **protocol:** give the hello, status and pairing one type each ([#3578](https://github.com/matthewyjiang/rho/issues/3578)) ([96af050](https://github.com/matthewyjiang/rho/commit/96af050d1aac2633856cbfe05d7803025ed72625))
* **protocol:** give the remaining messages one type each ([#3606](https://github.com/matthewyjiang/rho/issues/3606)) ([51d4618](https://github.com/matthewyjiang/rho/commit/51d46185690b15117a44fe15a90f4a2420892301))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.17.0 to 6.17.1
    * rho-providers bumped from 4.0.0 to 5.0.0
    * rho-protocol bumped from 1.45.0 to 2.0.0

## [3.46.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.45.0...rho-coding-agent-v3.46.0) (2027-01-02)


### ⚠ BREAKING CHANGES

* **providers:** keep provider ids and wiring private ([#3500](https://github.com/matthewyjiang/rho/issues/3500))

### Features

* **daemon:** say what replaces separate bridge and MCP servers ([#3542](https://github.com/matthewyjiang/rho/issues/3542)) ([1a5619c](https://github.com/matthewyjiang/rho/commit/1a5619ca8d15f9d35d9c3b48cc145c37d0fb54e9))
* **extensions:** add and remove reviewed copies from the terminal ([4a6c7c2](https://github.com/matthewyjiang/rho/commit/4a6c7c272705b800fdb533236e0994b6bed63909))
* **extensions:** add and remove reviewed copies from the terminal ([#3509](https://github.com/matthewyjiang/rho/issues/3509)) ([4a6c7c2](https://github.com/matthewyjiang/rho/commit/4a6c7c272705b800fdb533236e0994b6bed63909))
* **extensions:** ask or stop before a shell command runs ([#3520](https://github.com/matthewyjiang/rho/issues/3520)) ([1fc1d13](https://github.com/matthewyjiang/rho/commit/1fc1d13d6052841af2cc1c9f41dffcf2b211b6a5))
* **extensions:** compare and update managed copies on request ([e9196b5](https://github.com/matthewyjiang/rho/commit/e9196b5f8c4fe11eff8833d7974dcf7abc161fd8))
* **extensions:** compare and update managed copies on request ([#3513](https://github.com/matthewyjiang/rho/issues/3513)) ([e9196b5](https://github.com/matthewyjiang/rho/commit/e9196b5f8c4fe11eff8833d7974dcf7abc161fd8))
* **extensions:** let an extension ask or stop before a shell command runs ([1fc1d13](https://github.com/matthewyjiang/rho/commit/1fc1d13d6052841af2cc1c9f41dffcf2b211b6a5))
* **sessions:** keep where a person puts any session, whatever its mark ([#3533](https://github.com/matthewyjiang/rho/issues/3533)) ([016101b](https://github.com/matthewyjiang/rho/commit/016101b084a22969b4e666812d62f59a3078edf3))
* **triggers:** have agents remove a trigger once its job is done ([#3531](https://github.com/matthewyjiang/rho/issues/3531)) ([756d430](https://github.com/matthewyjiang/rho/commit/756d430f750686dbdb96fd307230215930567e33))
* **tui:** dock background work and todo beside chat ([#3522](https://github.com/matthewyjiang/rho/issues/3522)) ([726e793](https://github.com/matthewyjiang/rho/commit/726e793c758ddb6a8c3966ea632f3dbaf03e4f8e))
* **tui:** keep sessions beside the chat while you work ([3934f8c](https://github.com/matthewyjiang/rho/commit/3934f8c5d611e11dbf66b38c5f09ec3358356c67))
* **tui:** keep sessions beside the chat while you work ([#3511](https://github.com/matthewyjiang/rho/issues/3511)) ([3934f8c](https://github.com/matthewyjiang/rho/commit/3934f8c5d611e11dbf66b38c5f09ec3358356c67))
* **tui:** show background work and the todo list beside the chat ([726e793](https://github.com/matthewyjiang/rho/commit/726e793c758ddb6a8c3966ea632f3dbaf03e4f8e))
* **tui:** toggle side panels by place and show their keys with ? ([#3525](https://github.com/matthewyjiang/rho/issues/3525)) ([d384fab](https://github.com/matthewyjiang/rho/commit/d384fab1dc6d93fd0fb870fefc6a81b951a46b37))
* **update:** switch between stable releases and the 4.0 beta ([#3546](https://github.com/matthewyjiang/rho/issues/3546)) ([ce3e632](https://github.com/matthewyjiang/rho/commit/ce3e63267b128ad72e96d225c85e1b96baf49788))
* work on a home Rho 4.0 tidied ([#3547](https://github.com/matthewyjiang/rho/issues/3547)) ([b1606a2](https://github.com/matthewyjiang/rho/commit/b1606a27ec46f8429a079cd4b82377114e2d44a3))


### Bug Fixes

* **agents:** let leads follow the configured reasoning level ([#3521](https://github.com/matthewyjiang/rho/issues/3521)) ([fb68256](https://github.com/matthewyjiang/rho/commit/fb68256c70d767c16c08262abdc7fc6ee210ac72))
* **config:** publish the credential store choice so setup can save its next setting ([562bf13](https://github.com/matthewyjiang/rho/commit/562bf13aaf27ad15ebb6d33c0bfae3eabc06455d))
* **config:** warn about unknown keys instead of refusing the file ([#3548](https://github.com/matthewyjiang/rho/issues/3548)) ([7f5337e](https://github.com/matthewyjiang/rho/commit/7f5337e3b613e415f6a2f3882407b4c54eaf16d9))
* **daemon:** let setup save the first model after choosing a credential store ([#3519](https://github.com/matthewyjiang/rho/issues/3519)) ([562bf13](https://github.com/matthewyjiang/rho/commit/562bf13aaf27ad15ebb6d33c0bfae3eabc06455d))
* **hooks:** keep a hook's decision when it leaves a process behind ([#3549](https://github.com/matthewyjiang/rho/issues/3549)) ([4a38abe](https://github.com/matthewyjiang/rho/commit/4a38abec3256e875aee6f1a8875c453eb80bfb46))
* **mesh:** say which linked machine needs the update ([#3545](https://github.com/matthewyjiang/rho/issues/3545)) ([c7c91fa](https://github.com/matthewyjiang/rho/commit/c7c91faec8158fbdf7b0c490a94e62d316f85c2d))
* **runtime:** find newly installed agents without restarting ([8f28fbd](https://github.com/matthewyjiang/rho/commit/8f28fbddffc444727ed3a58ca8ae176d141a432e))
* **runtime:** find newly installed agents without restarting ([#3471](https://github.com/matthewyjiang/rho/issues/3471)) ([8f28fbd](https://github.com/matthewyjiang/rho/commit/8f28fbddffc444727ed3a58ca8ae176d141a432e))
* **tui:** call the Enter key the same in every hint on macOS ([#3559](https://github.com/matthewyjiang/rho/issues/3559)) ([dfcb91b](https://github.com/matthewyjiang/rho/commit/dfcb91ba23013ba6672436bd847cfe3c0f0d372b))
* **tui:** keep setup on model selection when discovery fails ([7823e5c](https://github.com/matthewyjiang/rho/commit/7823e5c505d23fd91f711b2483efb557b48b8282))
* **tui:** keep setup on model selection when discovery fails ([#3498](https://github.com/matthewyjiang/rho/issues/3498)) ([7823e5c](https://github.com/matthewyjiang/rho/commit/7823e5c505d23fd91f711b2483efb557b48b8282))
* **tui:** require two Escape presses to stop a turn ([fd9c16e](https://github.com/matthewyjiang/rho/commit/fd9c16e807a89cffbf3f2936395bb1b5b539b3de))
* **tui:** require two Escape presses to stop a turn ([#3510](https://github.com/matthewyjiang/rho/issues/3510)) ([fd9c16e](https://github.com/matthewyjiang/rho/commit/fd9c16e807a89cffbf3f2936395bb1b5b539b3de))
* **tui:** show every answer to a request in a docked sessions list ([#3554](https://github.com/matthewyjiang/rho/issues/3554)) ([5d49060](https://github.com/matthewyjiang/rho/commit/5d49060ce76d8cdbce42f13a84361784668fb0c6))


### Performance Improvements

* **tui:** open recent messages first and load older history ([4489a05](https://github.com/matthewyjiang/rho/commit/4489a055f6ca86bab8470f339085c40c727e2ab1))
* **tui:** open recent messages first and load older history on demand ([#3518](https://github.com/matthewyjiang/rho/issues/3518)) ([4489a05](https://github.com/matthewyjiang/rho/commit/4489a055f6ca86bab8470f339085c40c727e2ab1))


### Code Refactoring

* **providers:** keep provider ids and wiring private ([#3500](https://github.com/matthewyjiang/rho/issues/3500)) ([0a0a960](https://github.com/matthewyjiang/rho/commit/0a0a960ce6f5f70a2228651c21a36daca8b64eab))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 3.24.2 to 4.0.0
    * rho-protocol bumped from 1.44.0 to 1.45.0

## [3.45.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.44.0...rho-coding-agent-v3.45.0) (2027-01-01)


### Features

* **daemon:** background running shell commands for a staged steer ([#3463](https://github.com/matthewyjiang/rho/issues/3463)) ([d312a30](https://github.com/matthewyjiang/rho/commit/d312a30906aff98a1376503681637e114810afc2))
* **extensions:** edit preferences without changing the script or config.toml ([#3506](https://github.com/matthewyjiang/rho/issues/3506)) ([5190681](https://github.com/matthewyjiang/rho/commit/51906813e39834c63f49b4f74df3300de9542638))
* **extensions:** review and turn extensions on or off in chat ([#3502](https://github.com/matthewyjiang/rho/issues/3502)) ([f0a29c5](https://github.com/matthewyjiang/rho/commit/f0a29c518ee218c533065d5cae670affe458c72f))
* **extensions:** teach Rho to write and check command extensions ([#3476](https://github.com/matthewyjiang/rho/issues/3476)) ([c6e3665](https://github.com/matthewyjiang/rho/commit/c6e3665355388791bd3bc4329113d508c8f09c4f))
* **runtime:** add Claude Code account status and guarded sign-out ([#3499](https://github.com/matthewyjiang/rho/issues/3499)) ([d2fee76](https://github.com/matthewyjiang/rho/commit/d2fee76b4d144ce21775437fe134f5c26a42d45c))
* **runtime:** save per-runtime model and option defaults ([#3491](https://github.com/matthewyjiang/rho/issues/3491)) ([9c8b5e2](https://github.com/matthewyjiang/rho/commit/9c8b5e2661ff6a58a05a1dc3c49e88fe43f0acb5))
* **sessions:** let agents mark inactive sessions they started as done ([#3472](https://github.com/matthewyjiang/rho/issues/3472)) ([5cfcd16](https://github.com/matthewyjiang/rho/commit/5cfcd16432c0f3b8a38594a93a079fb8d90babdc))
* **tui:** draw private bot chats as a conversation ([#3475](https://github.com/matthewyjiang/rho/issues/3475)) ([9a0c416](https://github.com/matthewyjiang/rho/commit/9a0c4161580c0a2996ad37d7c77b08214da2eaea))


### Bug Fixes

* **cli:** ask for a model when a provider has no listed preference ([#3487](https://github.com/matthewyjiang/rho/issues/3487)) ([ce67cf6](https://github.com/matthewyjiang/rho/commit/ce67cf6d8ec885426814b10487b34e3b66341a92))
* **config:** share waits for saves and read once per terminal action ([#3477](https://github.com/matthewyjiang/rho/issues/3477)) ([613982f](https://github.com/matthewyjiang/rho/commit/613982fb90953dce1b8a6f0669e3595dabf1b700))
* **pull-requests:** keep watching when GitHub returns null check suites ([#3484](https://github.com/matthewyjiang/rho/issues/3484)) ([0aa85d7](https://github.com/matthewyjiang/rho/commit/0aa85d7026b0bfe66accf346d4c520ac1d622034))
* **sessions:** hold late results after a refusal or failed turn ([#3488](https://github.com/matthewyjiang/rho/issues/3488)) ([4e353a3](https://github.com/matthewyjiang/rho/commit/4e353a30a8b6bed6fbb32bf53eb257b10a78fdf2))
* **sessions:** keep short titles and retry failed title requests ([#3485](https://github.com/matthewyjiang/rho/issues/3485)) ([6b4b04f](https://github.com/matthewyjiang/rho/commit/6b4b04f9914f859f5379cce81a3bd3c11fd48a58))
* **sessions:** show the tool call before asking for approval ([#3483](https://github.com/matthewyjiang/rho/issues/3483)) ([6e87548](https://github.com/matthewyjiang/rho/commit/6e8754841ef0dd0ec4a8ad104c8f20bc7a3488b8))
* **sessions:** stop repeating metadata and checkpoint messages on disk ([#3492](https://github.com/matthewyjiang/rho/issues/3492)) ([855daa9](https://github.com/matthewyjiang/rho/commit/855daa914643b59b8c8721918294ec1e19601611))
* **tui:** remember the first model after choosing a credential store ([#3478](https://github.com/matthewyjiang/rho/issues/3478)) ([db0e011](https://github.com/matthewyjiang/rho/commit/db0e011da674728150507e11c39647817b1d685a))
* **workflow:** keep resumed runs visible after an immediate status check ([#3505](https://github.com/matthewyjiang/rho/issues/3505)) ([f299904](https://github.com/matthewyjiang/rho/commit/f2999046c0611cddd4a7ddb785c3defa5096fd72))


### Performance Improvements

* **sessions:** keep only the selected model history in memory ([#3503](https://github.com/matthewyjiang/rho/issues/3503)) ([c5e4c9d](https://github.com/matthewyjiang/rho/commit/c5e4c9d824d0b1b8245dba8a60aca8ada6988199))
* **sessions:** render older replay rows from indexed records ([#3508](https://github.com/matthewyjiang/rho/issues/3508)) ([a889852](https://github.com/matthewyjiang/rho/commit/a889852de362536dceb31ba28807960b83baf38a))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.15.0 to 6.16.0
    * rho-providers bumped from 3.24.1 to 3.24.2
    * rho-protocol bumped from 1.43.0 to 1.44.0

## [3.44.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.43.0...rho-coding-agent-v3.44.0) (2027-01-01)


### Features

* **bot:** keep promises, show real choices and answer plainly in the owner chat ([#3459](https://github.com/matthewyjiang/rho/issues/3459)) ([f6b8318](https://github.com/matthewyjiang/rho/commit/f6b8318431e88f055b89474334cd631d65045f5b))
* **bot:** open bots by name and edit their settings in the terminal ([#3466](https://github.com/matthewyjiang/rho/issues/3466)) ([0c207a6](https://github.com/matthewyjiang/rho/commit/0c207a6a734c5ec0653e4eb748e9e4d1fd55c35f))
* **extensions:** let trusted Starlark scripts change shell commands before approval ([#3461](https://github.com/matthewyjiang/rho/issues/3461)) ([30ec3ee](https://github.com/matthewyjiang/rho/commit/30ec3ee918080461b1233d53e041254dd5b4c6b9))
* **extensions:** move RTK out of the built-in shell tools ([#3469](https://github.com/matthewyjiang/rho/issues/3469)) ([2b73d38](https://github.com/matthewyjiang/rho/commit/2b73d38dc6c841e6ce00a46d024559850b523594))
* **limits:** let paired frontends read direct provider limits ([#3464](https://github.com/matthewyjiang/rho/issues/3464)) ([d73532f](https://github.com/matthewyjiang/rho/commit/d73532fd438e89775949bcc7b74463a5f55161ab))
* **mcp:** check whether a server key is stored without returning it ([#3453](https://github.com/matthewyjiang/rho/issues/3453)) ([846185f](https://github.com/matthewyjiang/rho/commit/846185f32a43e2f0d5f5f9c3a1761ec758bf9a70))
* **process:** give background commands names and show their last output line ([#3456](https://github.com/matthewyjiang/rho/issues/3456)) ([84fb09e](https://github.com/matthewyjiang/rho/commit/84fb09ec702cf597874124ed7dfb6a0e32ee5239))
* **protocol:** include prompt sources and offer full text in the session tree ([#3462](https://github.com/matthewyjiang/rho/issues/3462)) ([b93c04d](https://github.com/matthewyjiang/rho/commit/b93c04dabadcdc5af48991523d7fc6dc55865c5a))


### Bug Fixes

* **agents:** stop the live subagent clock when the artifact sink drops ([#3467](https://github.com/matthewyjiang/rho/issues/3467)) ([7c35e79](https://github.com/matthewyjiang/rho/commit/7c35e7965e028d368967d1cf032ee04cfa60cbda))
* **daemon:** never publish an input id a restart could reuse after a failed save ([#3457](https://github.com/matthewyjiang/rho/issues/3457)) ([1fd965a](https://github.com/matthewyjiang/rho/commit/1fd965a2967f3b296ed906607718e01cbee98070))
* **daemon:** restore missing surfaces when a client reconnects ([#3448](https://github.com/matthewyjiang/rho/issues/3448)) ([5a4cc2a](https://github.com/matthewyjiang/rho/commit/5a4cc2a3a5ebbd3f5fd4847805b3908a4154ad01))
* **models:** only select a discovered model after sign-in ([#3473](https://github.com/matthewyjiang/rho/issues/3473)) ([f4d67d8](https://github.com/matthewyjiang/rho/commit/f4d67d8292df04d35c210c0b24f902c787933ec4))
* **permissions:** check Auto when it is the default for a new session ([#3449](https://github.com/matthewyjiang/rho/issues/3449)) ([81f11ab](https://github.com/matthewyjiang/rho/commit/81f11ab70f9ba9b4fe403a2a9865abd1fdff1773))
* **process:** keep the real command and name of background jobs across a daemon restart ([#3460](https://github.com/matthewyjiang/rho/issues/3460)) ([d340df5](https://github.com/matthewyjiang/rho/commit/d340df5d3ffa8b9e42c5cc3d0ae9c6b2f0507f34))


### Performance Improvements

* **daemon:** page saved steps when opening a running turn ([#3447](https://github.com/matthewyjiang/rho/issues/3447)) ([012d4f7](https://github.com/matthewyjiang/rho/commit/012d4f70a9c7c1ff9d95b000e13e8b3c512a2f1d))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.14.0 to 6.15.0
    * rho-providers bumped from 3.24.0 to 3.24.1
    * rho-protocol bumped from 1.42.0 to 1.43.0

## [3.43.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.42.0...rho-coding-agent-v3.43.0) (2027-01-01)


### Features

* **daemon:** keep a session's agent when it switches to Claude Code ([#3439](https://github.com/matthewyjiang/rho/issues/3439)) ([958c54d](https://github.com/matthewyjiang/rho/commit/958c54d12d92c34906010c284832f0e503879a4a))
* **daemon:** keep background commands through a switch and on claude code ([#3444](https://github.com/matthewyjiang/rho/issues/3444)) ([2b3eb24](https://github.com/matthewyjiang/rho/commit/2b3eb240196cd6678b119cafb35a04af4b6752b4))
* **daemon:** switch a lead to claude code while its workers keep running ([#3443](https://github.com/matthewyjiang/rho/issues/3443)) ([e857071](https://github.com/matthewyjiang/rho/commit/e857071cba3b2305324652747eb0b1156f043eb0))
* **daemon:** switch a session from claude code back to rho ([#3445](https://github.com/matthewyjiang/rho/issues/3445)) ([2868d2b](https://github.com/matthewyjiang/rho/commit/2868d2b105c3790ef8c4472823bd52d0c044dd4e))
* **daemon:** switch a session to claude code when its model is out of usage ([#3442](https://github.com/matthewyjiang/rho/issues/3442)) ([8a08b01](https://github.com/matthewyjiang/rho/commit/8a08b01686704bf8bb61a958cf2df3b17619e6ef))


### Bug Fixes

* **tui:** keep unmarked pastes together without drawing every key ([#3446](https://github.com/matthewyjiang/rho/issues/3446)) ([bde8994](https://github.com/matthewyjiang/rho/commit/bde8994d523f53fbaf113351b482c4ad53729db2))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 3.23.3 to 3.24.0
    * rho-protocol bumped from 1.41.0 to 1.42.0

## [3.42.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.41.0...rho-coding-agent-v3.42.0) (2026-12-31)


### Features

* **agents:** ask for Claude Code subagent approvals in the parent session ([#3420](https://github.com/matthewyjiang/rho/issues/3420)) ([349ea60](https://github.com/matthewyjiang/rho/commit/349ea6061395a643160627ca497742395597035f))
* **agents:** ask for subagent approvals in the parent session ([#3419](https://github.com/matthewyjiang/rho/issues/3419)) ([020499b](https://github.com/matthewyjiang/rho/commit/020499bea00990f1625c65beff9a55b5368f3967))
* **agents:** run an Antigravity session's subagents on Antigravity ([#3433](https://github.com/matthewyjiang/rho/issues/3433)) ([4bc31da](https://github.com/matthewyjiang/rho/commit/4bc31dadf89b713f78def0f27f41b5fb44a01fbd))
* **agents:** serve rho's tools to Antigravity and Kiro subagents ([#3431](https://github.com/matthewyjiang/rho/issues/3431)) ([bab30b5](https://github.com/matthewyjiang/rho/commit/bab30b52bc46c33a1a52bdeea22c3b6c973d0e8f))
* **agents:** serve rho's tools to Claude Code subagents ([#3425](https://github.com/matthewyjiang/rho/issues/3425)) ([c80710b](https://github.com/matthewyjiang/rho/commit/c80710b7877426936a7ad57341eaf5dd57d59883))
* **agents:** start subagents on the session's own runtime ([#3426](https://github.com/matthewyjiang/rho/issues/3426)) ([e3b167f](https://github.com/matthewyjiang/rho/commit/e3b167fb713a6921bea28f3b5ee40ce7991f7648))
* **antigravity:** take messages into the running turn ([#3429](https://github.com/matthewyjiang/rho/issues/3429)) ([a3ed3b1](https://github.com/matthewyjiang/rho/commit/a3ed3b153702300ba1eb7e34992759e294b1748f))
* **compaction:** keep the agent working while the summary is written ([#3416](https://github.com/matthewyjiang/rho/issues/3416)) ([9f1a1f7](https://github.com/matthewyjiang/rho/commit/9f1a1f74b5a376a2778c8e595cf5be68152fb5b4))
* **daemon:** give agents on other runtimes one tool per job ([#3421](https://github.com/matthewyjiang/rho/issues/3421)) ([be845e8](https://github.com/matthewyjiang/rho/commit/be845e82109e2dc8713e11f3159706be4247b11f))
* **daemon:** serve the user's MCP servers to agents on other runtimes ([#3422](https://github.com/matthewyjiang/rho/issues/3422)) ([5436d1c](https://github.com/matthewyjiang/rho/commit/5436d1c8fec01c3d3d922dba3664705056f4a43d))
* **tools:** add live settings action to rho tool and slim rho-config skill ([#3430](https://github.com/matthewyjiang/rho/issues/3430)) ([e018468](https://github.com/matthewyjiang/rho/commit/e0184686c1c2c546317524009f7833a90cac6275))


### Bug Fixes

* **claude:** give Claude Code its todo list again ([#3423](https://github.com/matthewyjiang/rho/issues/3423)) ([9cc7340](https://github.com/matthewyjiang/rho/commit/9cc7340c07d4314e43411b1fefc3d61420a5f340))
* **daemon:** end the commands of a deleted session nobody opened ([#3407](https://github.com/matthewyjiang/rho/issues/3407)) ([55e59e4](https://github.com/matthewyjiang/rho/commit/55e59e4f2a77ebf07a5ea5ab9b63f107cd212d90))
* **limits:** load Antigravity's unused limits and price proxied models ([#3428](https://github.com/matthewyjiang/rho/issues/3428)) ([4ebaa8f](https://github.com/matthewyjiang/rho/commit/4ebaa8f0fd2409a0874bcb8399f23d36e854d937))
* **workflow:** make condition.not_ usable and correct the workflow skill ([#3427](https://github.com/matthewyjiang/rho/issues/3427)) ([5b935b5](https://github.com/matthewyjiang/rho/commit/5b935b57ad78e885277a0396645c036ad84b688e))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.13.1 to 6.14.0
    * rho-providers bumped from 3.23.2 to 3.23.3
    * rho-protocol bumped from 1.40.0 to 1.41.0

## [3.41.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.40.0...rho-coding-agent-v3.41.0) (2026-12-31)


### Features

* **claude-cli:** use Claude Code Auto in sessions ([a8b7d92](https://github.com/matthewyjiang/rho/commit/a8b7d92a16e4671582307d2d691867c8e3e352d4))


### Bug Fixes

* **bot:** count your Discord requests for work as your own ([6006ac5](https://github.com/matthewyjiang/rho/commit/6006ac515e3384f1928ce6859f0b9aa0dd5fc1c1))
* **daemon:** don't wake finished sessions for commands that outlived it ([#3406](https://github.com/matthewyjiang/rho/issues/3406)) ([9fdcf6b](https://github.com/matthewyjiang/rho/commit/9fdcf6bc8977d00558effef9c2c318dc1dfe6ce4))
* **daemon:** start after a crash while a child still holds the lock ([#3409](https://github.com/matthewyjiang/rho/issues/3409)) ([1c8222c](https://github.com/matthewyjiang/rho/commit/1c8222c66d95e5d7b31ce8fad9fab5a09b43bbd1))
* **limits:** call the monitor CLIProxyAPI without the daemon suffix ([64f973a](https://github.com/matthewyjiang/rho/commit/64f973a08c61fbd55ac278f468396d321cacac52)), refs [#3224](https://github.com/matthewyjiang/rho/issues/3224)
* **process:** keep background commands' disk calls off the async workers ([#3408](https://github.com/matthewyjiang/rho/issues/3408)) ([860b120](https://github.com/matthewyjiang/rho/commit/860b120fbf92da55dcd4f81678696a137e97e749))
* **update:** build on Windows again ([b4777f7](https://github.com/matthewyjiang/rho/commit/b4777f7f398bdd8028a7bca15a36155ae9ed6da1))


### Performance Improvements

* **search:** keep words, not a second copy of all text ([#3411](https://github.com/matthewyjiang/rho/issues/3411)) ([2956269](https://github.com/matthewyjiang/rho/commit/2956269ba4652d926f2678784896db996aaffbcc)), refs [#3077](https://github.com/matthewyjiang/rho/issues/3077) [#3129](https://github.com/matthewyjiang/rho/issues/3129)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 3.23.1 to 3.23.2

## [3.40.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.39.0...rho-coding-agent-v3.40.0) (2026-12-30)


### Features

* **bot:** allow channel posts in any private chat turn ([265c635](https://github.com/matthewyjiang/rho/commit/265c635f53a01f63a1bcda33d9c913edcd3fdff6))
* **bot:** react and reply in the private chat ([#3410](https://github.com/matthewyjiang/rho/issues/3410)) ([769fcd9](https://github.com/matthewyjiang/rho/commit/769fcd91996c68f297ea24669d825169c5be5798))
* **bot:** save custom looks and keep faces for older clients ([b9aaacb](https://github.com/matthewyjiang/rho/commit/b9aaacba9fa20948312613673be96fdc31af97ca))
* **bot:** say what it will do first, and keep a log of what was discussed ([21a0549](https://github.com/matthewyjiang/rho/commit/21a0549c81c36d6d0cfefc764b7ea4d9aa9b6be4))
* **bot:** update the Discord picture when saving a look ([290f145](https://github.com/matthewyjiang/rho/commit/290f145ef1fec48c2ad32d9060153fe55177eb33))
* **daemon:** keep safe file names on uploaded attachments ([#3361](https://github.com/matthewyjiang/rho/issues/3361)) ([047c0ac](https://github.com/matthewyjiang/rho/commit/047c0acf49b1e3b0faaa3117249da8b281b09889))
* **process:** keep background commands across macOS daemon restarts ([4dc4f82](https://github.com/matthewyjiang/rho/commit/4dc4f825a5ae2fc905eb3d86594db6bb23a20320))
* **process:** keep Linux background commands across daemon restarts ([a2d1cb5](https://github.com/matthewyjiang/rho/commit/a2d1cb524148dca9249322ea0cfca0b6cb943823))
* **sessions:** list what a person sees at once with the first page ([#3401](https://github.com/matthewyjiang/rho/issues/3401)) ([74627e8](https://github.com/matthewyjiang/rho/commit/74627e880d97baf105bf029a2aa0caa9803acd39)), refs [#3090](https://github.com/matthewyjiang/rho/issues/3090)
* **tui:** show reactions and replies in bot chat ([af5a576](https://github.com/matthewyjiang/rho/commit/af5a57658a83b13e9a7b7e42c581a6d898906e2b))


### Bug Fixes

* **acp:** keep following a child while its queued prompt reopens it ([18ed671](https://github.com/matthewyjiang/rho/commit/18ed671e80514210e704ddfcb5d61d0788d11437))
* **bot:** recognize the owner's Discord requests in lead chats ([be0c3a0](https://github.com/matthewyjiang/rho/commit/be0c3a07c6953235d16cf5c4b5f972d80d6169c9))
* **daemon:** continue interrupted turns after a restart on a stuck disk ([#3398](https://github.com/matthewyjiang/rho/issues/3398)) ([c1b2995](https://github.com/matthewyjiang/rho/commit/c1b2995322557aad1e66d85b0c1d64e33dd15e49))
* **daemon:** end a stop at its limit when a write hangs ([#3393](https://github.com/matthewyjiang/rho/issues/3393)) ([7043f2a](https://github.com/matthewyjiang/rho/commit/7043f2a8f95b4799a67f82f01a64da94b5cfa8fd))
* **daemon:** keep restart wakeups when a session is still saving ([62d1c01](https://github.com/matthewyjiang/rho/commit/62d1c014cffa4f88802466056c3696ba452e62be))
* **daemon:** let other sessions go on while one waits for the disk ([#3392](https://github.com/matthewyjiang/rho/issues/3392)) ([1496c73](https://github.com/matthewyjiang/rho/commit/1496c739af9be0e740ad37c79e76a61524ea0c7c))
* **daemon:** open a session again when its queued prompt could not run ([#3396](https://github.com/matthewyjiang/rho/issues/3396)) ([3ab94d9](https://github.com/matthewyjiang/rho/commit/3ab94d978592751641ec3f632515953d57cd6b02))
* **daemon:** preserve session wake settings and notify idle starters after restart ([73d297e](https://github.com/matthewyjiang/rho/commit/73d297e1c8fb070d22d2d423e8f54ed3f51d6a0a)), refs [#3240](https://github.com/matthewyjiang/rho/issues/3240) [#3170](https://github.com/matthewyjiang/rho/issues/3170)
* **daemon:** save all sessions' queues together and end a stop on time ([#3397](https://github.com/matthewyjiang/rho/issues/3397)) ([d929c44](https://github.com/matthewyjiang/rho/commit/d929c44af76945b460444ad87c079a669fbf1fed))
* **daemon:** tell agents about interrupted workflows and stop their steps ([ee15d03](https://github.com/matthewyjiang/rho/commit/ee15d03f6b4463730878e4581adc1d13ebb96b69)), refs [#3031](https://github.com/matthewyjiang/rho/issues/3031)
* **hooks:** read the hooks file again when Windows refuses it during a save ([#3375](https://github.com/matthewyjiang/rho/issues/3375)) ([8f904b8](https://github.com/matthewyjiang/rho/commit/8f904b88c491cf893aa7c1d6c4e3e13ed76fac82))
* **mesh:** find NetBird and Tailscale outside the daemon PATH ([cca433a](https://github.com/matthewyjiang/rho/commit/cca433a5f813c608691be62effb2c00cee28dbd4))
* **process:** end the helpers of commands a restart was about to settle ([#3405](https://github.com/matthewyjiang/rho/issues/3405)) ([cd2e2bb](https://github.com/matthewyjiang/rho/commit/cd2e2bb4494b0b6130bfce0d39af55e0108c38f6))
* **process:** keep a finished command's output until it is saved ([#3404](https://github.com/matthewyjiang/rho/issues/3404)) ([d0aee6a](https://github.com/matthewyjiang/rho/commit/d0aee6a8395b0b9de3de26e81683db014398822c))
* **process:** keep background commands of sessions Rho can't open ([#3402](https://github.com/matthewyjiang/rho/issues/3402)) ([a9cab77](https://github.com/matthewyjiang/rho/commit/a9cab77ef16dc6825aba75fcc2d420fcfd185a06))
* **process:** start background commands without forking the daemon ([#3403](https://github.com/matthewyjiang/rho/issues/3403)) ([e40448d](https://github.com/matthewyjiang/rho/commit/e40448d42ea6d54a039f131144166b0e4a841e3a))
* **protocol:** end a worktree list whose client is gone ([#3341](https://github.com/matthewyjiang/rho/issues/3341)) ([3f32472](https://github.com/matthewyjiang/rho/commit/3f32472b7c6433b5d054f89680d758d057001185))
* **sessions:** restore helper image access for macOS recovery ([77b9974](https://github.com/matthewyjiang/rho/commit/77b9974ec5119d1e9f9f60426b009223a8e2be42))
* **tools:** lower Linux command priority before descendants can change groups ([#3343](https://github.com/matthewyjiang/rho/issues/3343)) ([8b602c4](https://github.com/matthewyjiang/rho/commit/8b602c425113553494d32c26d0bab447a93bacb5))
* **tui:** notify once per bot message and show readable session answers ([#3350](https://github.com/matthewyjiang/rho/issues/3350)) ([32e3aa6](https://github.com/matthewyjiang/rho/commit/32e3aa683ea64863f0eda615d830444c24a37a29))
* **tui:** show Markdown characters in answers as they were written ([#3352](https://github.com/matthewyjiang/rho/issues/3352)) ([09eabe7](https://github.com/matthewyjiang/rho/commit/09eabe717ca428601748dedbdb119f7906af74a4))
* **tui:** show only your pending messages in private bot chat ([33104e2](https://github.com/matthewyjiang/rho/commit/33104e2c0e9ceb559f0c9effcefba38ad670b5a3))
* **web:** keep fetched pages and search results with the session ([0288c4a](https://github.com/matthewyjiang/rho/commit/0288c4a4c8af6e91a5dc6df8300d08b4cddf2d37)), refs [#3168](https://github.com/matthewyjiang/rho/issues/3168)
* **windows:** keep settings visible during short sharing conflicts ([#3374](https://github.com/matthewyjiang/rho/issues/3374)) ([c96c947](https://github.com/matthewyjiang/rho/commit/c96c947395f42306beb9a6c68a6c7eedecdd193a))
* **windows:** search PowerShell output and restore open files during rewind ([00a1a36](https://github.com/matthewyjiang/rho/commit/00a1a36370f60cfd23606b1e077dc895e915f8fa)), refs [#2941](https://github.com/matthewyjiang/rho/issues/2941) [#2753](https://github.com/matthewyjiang/rho/issues/2753)


### Performance Improvements

* **daemon:** answer from an unchanged config.toml without its lock ([#3371](https://github.com/matthewyjiang/rho/issues/3371)) ([f98e50a](https://github.com/matthewyjiang/rho/commit/f98e50ac8268db4e17d71f8d58bc667ec0beb020))
* **daemon:** open a session without copying every job record ([#3390](https://github.com/matthewyjiang/rho/issues/3390)) ([81a095f](https://github.com/matthewyjiang/rho/commit/81a095f904ea71bd1db925b671a2d46e4e617687))
* **daemon:** wake a turn only for the jobs it depends on ([#3338](https://github.com/matthewyjiang/rho/issues/3338)) ([52f7c09](https://github.com/matthewyjiang/rho/commit/52f7c09a53529d98f9d770cb1594f583d0a10f5b))
* **pull-requests:** read an adapter's unchanged pull requests once an hour ([#3353](https://github.com/matthewyjiang/rho/issues/3353)) ([5e8db68](https://github.com/matthewyjiang/rho/commit/5e8db68bd5412da1dd6893cd6ac9e19cccd7d34b))
* **session:** find a session by its name before looking at its files ([#3391](https://github.com/matthewyjiang/rho/issues/3391)) ([f6817c3](https://github.com/matthewyjiang/rho/commit/f6817c36e252949f9c4a803f8b4157f46ac2207a))
* **sessions:** cut the search index's log back to 16 MB ([#3385](https://github.com/matthewyjiang/rho/issues/3385)) ([05e53c4](https://github.com/matthewyjiang/rho/commit/05e53c46ae0e7deb1c2e125e17240abc2b6834d4))
* **sessions:** keep a session's later messages in the search index when one is gone ([#3362](https://github.com/matthewyjiang/rho/issues/3362)) ([e5d3fd0](https://github.com/matthewyjiang/rho/commit/e5d3fd0888a83094d1dc0239c6ca4bdb56d7bb37))
* **triggers:** save triggers without holding up other sessions ([#3394](https://github.com/matthewyjiang/rho/issues/3394)) ([8c95667](https://github.com/matthewyjiang/rho/commit/8c956678c9164951795d37f461b6b3ea0a2141af))

## [3.39.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.38.0...rho-coding-agent-v3.39.0) (2026-12-29)


### Features

* **browser:** run frames from other sites in processes of their own ([#3049](https://github.com/matthewyjiang/rho/issues/3049)) ([926b19d](https://github.com/matthewyjiang/rho/commit/926b19d2218485d944189b17a8721d3057a46e0e))
* **daemon:** keep a shell running across device disconnects ([#3325](https://github.com/matthewyjiang/rho/issues/3325)) ([27074b2](https://github.com/matthewyjiang/rho/commit/27074b2da4e586ca0d0247cf54b62b2e7c4124d4))
* **protocol:** list only the worktrees named, so deleting one checks no other ([#3295](https://github.com/matthewyjiang/rho/issues/3295)) ([3d96c95](https://github.com/matthewyjiang/rho/commit/3d96c953964c5814952082ac77babdad42955b20))
* **protocol:** send answers as data, question and reply apart ([#3324](https://github.com/matthewyjiang/rho/issues/3324)) ([2659680](https://github.com/matthewyjiang/rho/commit/2659680a43bfd3e0c35b4559635e4f195118b535))
* **sessions:** keep steers in the queue until the turn read them ([#3291](https://github.com/matthewyjiang/rho/issues/3291)) ([fd3a8d4](https://github.com/matthewyjiang/rho/commit/fd3a8d4e92b1b3be1b81d4deb426b1013f003e77))
* **tui:** keep steers with the session until the agent reads them ([#3303](https://github.com/matthewyjiang/rho/issues/3303)) ([f429b0d](https://github.com/matthewyjiang/rho/commit/f429b0d84c2c170b75c7f603307f984c15e19241))
* **update:** move Cargo installs to the installer and stop publishing rho-coding-agent ([#3319](https://github.com/matthewyjiang/rho/issues/3319)) ([5786dcb](https://github.com/matthewyjiang/rho/commit/5786dcb6f50a3be75f575e9e56cf17ba501b645d))


### Bug Fixes

* **bot:** don't mark a silent turn of your Rho chat as unread ([#3330](https://github.com/matthewyjiang/rho/issues/3330)) ([217d899](https://github.com/matthewyjiang/rho/commit/217d8998404143fc82f842507221195d10294ce6))
* **bot:** let the bot stay silent after its reminder in your Rho chat ([#3329](https://github.com/matthewyjiang/rho/issues/3329)) ([f0361ee](https://github.com/matthewyjiang/rho/commit/f0361ee2758f548430015f932c40102718792100))
* **bot:** stop reminding the bot to answer when its owner wrote nothing ([#3298](https://github.com/matthewyjiang/rho/issues/3298)) ([360fe02](https://github.com/matthewyjiang/rho/commit/360fe022f09b753e5a8fedd70aed78b98f319c3e))
* **daemon:** don't open sessions a stop refuses anyway ([#3323](https://github.com/matthewyjiang/rho/issues/3323)) ([630733a](https://github.com/matthewyjiang/rho/commit/630733a85383dd5ce5dad7cbd419daa4fe7d4a3e))
* **daemon:** keep sessions going while hundreds of scripts run ([#3318](https://github.com/matthewyjiang/rho/issues/3318)) ([2cc3d8b](https://github.com/matthewyjiang/rho/commit/2cc3d8b4a5736857a2596b51f0ba55432535a60d))
* **daemon:** log once that a stop didn't wait for a slow disk ([#3339](https://github.com/matthewyjiang/rho/issues/3339)) ([e9b81d4](https://github.com/matthewyjiang/rho/commit/e9b81d4983d10a9f3ee67cfe7d891949c35fd3cd))
* **daemon:** refuse a message for a session that can't be saved ([#3292](https://github.com/matthewyjiang/rho/issues/3292)) ([22ad7af](https://github.com/matthewyjiang/rho/commit/22ad7afd20d06be307b5d34cbc8899f9fa4eba36))
* **daemon:** stop without waiting for a prune to look at every worktree ([#3282](https://github.com/matthewyjiang/rho/issues/3282)) ([2b1c3ba](https://github.com/matthewyjiang/rho/commit/2b1c3ba87890ca639ccba56d70be4b783ff0ab03))
* **daemon:** tell a session once that its prompt was refused ([#3299](https://github.com/matthewyjiang/rho/issues/3299)) ([5b63221](https://github.com/matthewyjiang/rho/commit/5b63221d515bfddf520159897539708af0f60b9b))
* **sessions:** answer a linked machine's rescan before it gives up ([#3326](https://github.com/matthewyjiang/rho/issues/3326)) ([6ddb99f](https://github.com/matthewyjiang/rho/commit/6ddb99f8adc5d33c0510c338c81b45a408208753))
* **sessions:** bound how long a search waits and runs ([#3160](https://github.com/matthewyjiang/rho/issues/3160)) ([263ee9e](https://github.com/matthewyjiang/rho/commit/263ee9eb75eb6ba2c659b1d9456988250ee604a4))
* **sessions:** let a later merge or a delete end the wait for lost work ([#3285](https://github.com/matthewyjiang/rho/issues/3285)) ([9880fd1](https://github.com/matthewyjiang/rho/commit/9880fd19fffd27aecfe97d6c305e154e5305470c))
* **sessions:** resume held agent prompts on same-key retries ([#3331](https://github.com/matthewyjiang/rho/issues/3331)) ([0d3cce4](https://github.com/matthewyjiang/rho/commit/0d3cce49544026e66d045188722272a6f1581697))
* **sessions:** show a session renamed on the command line under its new name at once ([#3302](https://github.com/matthewyjiang/rho/issues/3302)) ([392aa77](https://github.com/matthewyjiang/rho/commit/392aa77798b1705e8bb2f9be7d16c8b54e269fa3))
* **sessions:** unload the other sessions while one is being deleted ([#3333](https://github.com/matthewyjiang/rho/issues/3333)) ([46dffe2](https://github.com/matthewyjiang/rho/commit/46dffe21c0a3d65cad1795164222dde8558e9e4f))
* **sessions:** wait for the previous writer before reusing run files ([#3336](https://github.com/matthewyjiang/rho/issues/3336)) ([0301739](https://github.com/matthewyjiang/rho/commit/030173910956ca45cfe0e6d183a237004dfa458e))
* **tui:** keep a double click while /config hears from the daemon ([#3279](https://github.com/matthewyjiang/rho/issues/3279)) ([f3581c2](https://github.com/matthewyjiang/rho/commit/f3581c222b878482773fae8b0fc31e53ce03a898))
* **tui:** keep the bot's own notes out of its private chat ([#3301](https://github.com/matthewyjiang/rho/issues/3301)) ([f626c6c](https://github.com/matthewyjiang/rho/commit/f626c6c3e9830f8bc617fd8900d973fdb681c0a1))
* **workflow:** keep RHO_LOG lines off the view of a workflow run ([#3286](https://github.com/matthewyjiang/rho/issues/3286)) ([9b477ff](https://github.com/matthewyjiang/rho/commit/9b477ff12a5c0a0f7f51705b97341efe07fca16f))
* **workflows:** exit with an error when a foreground workflow run fails ([#3335](https://github.com/matthewyjiang/rho/issues/3335)) ([94dbe63](https://github.com/matthewyjiang/rho/commit/94dbe630d7b66bc049f9ee9c1fa67b5eebe0a715))
* **worktree:** bring a removed worktree back for every session that worked in it ([#3311](https://github.com/matthewyjiang/rho/issues/3311)) ([fcd46db](https://github.com/matthewyjiang/rho/commit/fcd46db48801b495d40f26a59f3367d928f22213))
* **worktrees:** remove a repository's worktrees one at a time ([#3310](https://github.com/matthewyjiang/rho/issues/3310)) ([e4e9cc3](https://github.com/matthewyjiang/rho/commit/e4e9cc3d36d0de2bc1e79aff81e4292ac963dad5))


### Performance Improvements

* **agents:** save each run's status without waiting for other runs ([#3288](https://github.com/matthewyjiang/rho/issues/3288)) ([8739052](https://github.com/matthewyjiang/rho/commit/8739052fe800d07b14409250d495faa1b1925ed4))
* **daemon:** keep less freed memory on machines with many cores ([#3312](https://github.com/matthewyjiang/rho/issues/3312)) ([735bde6](https://github.com/matthewyjiang/rho/commit/735bde60a3e7ad112d00b97b88c4bde84bedbe6f))
* **daemon:** write job records on one thread, and wait only for what is promised ([#3287](https://github.com/matthewyjiang/rho/issues/3287)) ([143c89e](https://github.com/matthewyjiang/rho/commit/143c89ed5e0a05cd7d64d0cf7058e833ff4e8c3e))
* **pull-requests:** save records without holding up turns ([#3316](https://github.com/matthewyjiang/rho/issues/3316)) ([b229cfc](https://github.com/matthewyjiang/rho/commit/b229cfc30a77888f08c5a195020fa0fe60b41090))
* **sessions:** acknowledge prompts once the target saves them ([#3313](https://github.com/matthewyjiang/rho/issues/3313)) ([ff992b8](https://github.com/matthewyjiang/rho/commit/ff992b8f372b685d49500ccc9a9089e2646577b2))
* **sessions:** find a session's new messages without reading its old ones ([#3337](https://github.com/matthewyjiang/rho/issues/3337)) ([6bc14c5](https://github.com/matthewyjiang/rho/commit/6bc14c5f78d0ca4309831e5783ba286f14ba7a19))
* **sessions:** leave a list nothing to write after a save ([#3320](https://github.com/matthewyjiang/rho/issues/3320)) ([e0eb566](https://github.com/matthewyjiang/rho/commit/e0eb5661df848ae05acc45c913de0f9b50e887fc))
* **sessions:** send messages to several agents at once ([#3296](https://github.com/matthewyjiang/rho/issues/3296)) ([6622061](https://github.com/matthewyjiang/rho/commit/662206121aad2a0377c9ce5aa13e8e05c8c534ba))
* **triggers:** save the triggers' file without holding up other sessions ([#3304](https://github.com/matthewyjiang/rho/issues/3304)) ([f4b3b14](https://github.com/matthewyjiang/rho/commit/f4b3b1409482c9ecdc0d1dadd1a5f7ad60b0bd0a))
* **worktrees:** look at the processes once for a list ([#3300](https://github.com/matthewyjiang/rho/issues/3300)) ([65e8bb0](https://github.com/matthewyjiang/rho/commit/65e8bb02b780cc4c74f9bb77aec50d6852003f48))

## [3.38.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.37.0...rho-coding-agent-v3.38.0) (2026-12-28)


### Features

* **bot:** count new channel messages for the Rho chat ([#3251](https://github.com/matthewyjiang/rho/issues/3251)) ([5dcd687](https://github.com/matthewyjiang/rho/commit/5dcd68762a67459594e39a6526c665d1acab7d9b))
* **bot:** give the bot codemode in Discord channels ([#3212](https://github.com/matthewyjiang/rho/issues/3212)) ([11523d4](https://github.com/matthewyjiang/rho/commit/11523d4f4e305c3d9b6550d4872e0aed0fd83578))
* **bot:** let a channel have a pull request watched ([#3209](https://github.com/matthewyjiang/rho/issues/3209)) ([4bb1566](https://github.com/matthewyjiang/rho/commit/4bb1566afe8c0598525344273e70754ca2e41ef7))
* **bot:** mark the owner's own Discord messages ([#3235](https://github.com/matthewyjiang/rho/issues/3235)) ([6a872b1](https://github.com/matthewyjiang/rho/commit/6a872b1250c05d24a400936cd66386ea7701aff7))
* **bot:** run channel commands on macOS too, in one sandbox for both systems ([#3230](https://github.com/matthewyjiang/rho/issues/3230)) ([435db11](https://github.com/matthewyjiang/rho/commit/435db1157ce6bf28d7e56b6eb9cdee0399c1d735))
* **bot:** run channel commands on Windows 11 too ([#3247](https://github.com/matthewyjiang/rho/issues/3247)) ([2070380](https://github.com/matthewyjiang/rho/commit/207038079fa9bc0f62cda04589ce86f01456d016))
* **daemon:** follow the network record without a restart ([#3243](https://github.com/matthewyjiang/rho/issues/3243)) ([acaa49b](https://github.com/matthewyjiang/rho/commit/acaa49be739d219bbcbe2f2693a6e9257c2afecd))
* **daemon:** keep rho running with one service ([#3244](https://github.com/matthewyjiang/rho/issues/3244)) ([6696e0a](https://github.com/matthewyjiang/rho/commit/6696e0a4281a3ca63d4dddbac88825c367052569))
* **daemon:** move an earlier bridge with rho daemon service on ([#3245](https://github.com/matthewyjiang/rho/issues/3245)) ([96f246e](https://github.com/matthewyjiang/rho/commit/96f246eb47d6a3bdbe169dbce2a107a71d0c6a0f))
* **daemon:** report the service's state in the daemon's status ([#3256](https://github.com/matthewyjiang/rho/issues/3256)) ([ada843e](https://github.com/matthewyjiang/rho/commit/ada843e30b5c01cb97f8509f3ee2e88c129f95c2))
* **daemon:** say on a session's job whether the session is settled ([#3237](https://github.com/matthewyjiang/rho/issues/3237)) ([a863483](https://github.com/matthewyjiang/rho/commit/a863483cdfcdcf07b48f170eeb4e9cdee0c8bf26))
* **daemon:** sessions the daemon can't wake can end a pull request watch ([#3254](https://github.com/matthewyjiang/rho/issues/3254)) ([4669933](https://github.com/matthewyjiang/rho/commit/46699331bccbe5f9068be03848345b2cd0db328a))
* **daemon:** sessions the daemon can't wake can link and read pull requests ([#3249](https://github.com/matthewyjiang/rho/issues/3249)) ([ec4a52f](https://github.com/matthewyjiang/rho/commit/ec4a52f1c3e42f755cc62521112c354ddb5b1453))
* **daemon:** tell those who follow the jobs that the session list changed ([#3236](https://github.com/matthewyjiang/rho/issues/3236)) ([2c8a625](https://github.com/matthewyjiang/rho/commit/2c8a6257880189178fbc9c59ca0a074ed1e94904))
* **mcp:** serve mcp from the daemon with rho mcp setup ([#3246](https://github.com/matthewyjiang/rho/issues/3246)) ([34afa45](https://github.com/matthewyjiang/rho/commit/34afa45c1f209afd7a10f4a04e482f95ecfb728d))
* **protocol:** keep the person's order of pinned sessions and bots ([#3267](https://github.com/matthewyjiang/rho/issues/3267)) ([3ca0a0e](https://github.com/matthewyjiang/rho/commit/3ca0a0e6121214cda733787e416481c96f8b2e86))
* **protocol:** say what workflow results and answers are about ([#3266](https://github.com/matthewyjiang/rho/issues/3266)) ([624d904](https://github.com/matthewyjiang/rho/commit/624d904a5a3e66e0041282e2e0af9d0e599a83d4))
* **sessions:** attach projects to a lead a session starts ([#3214](https://github.com/matthewyjiang/rho/issues/3214)) ([f419daf](https://github.com/matthewyjiang/rho/commit/f419daff108a04c2512cf4182fc17314da539a56))
* **tools:** let every session read a pull request ([#3213](https://github.com/matthewyjiang/rho/issues/3213)) ([dc83516](https://github.com/matthewyjiang/rho/commit/dc83516561590f9853a90b4934427ccf004f6271))
* **tools:** let the commands agents run give way to rho ([#3200](https://github.com/matthewyjiang/rho/issues/3200)) ([ba1df8b](https://github.com/matthewyjiang/rho/commit/ba1df8bd20fbd65c45e465fe0a1ff1dd9d60d08f))
* **tui:** add the rho-blue theme and draw the docs in it ([#3216](https://github.com/matthewyjiang/rho/issues/3216)) ([f67f5ac](https://github.com/matthewyjiang/rho/commit/f67f5acc4a3230034271edaa9e86a9bba9d4b4a4))


### Bug Fixes

* **agents:** start an agent without the listed tools its session can't have ([#3217](https://github.com/matthewyjiang/rho/issues/3217)) ([9fac107](https://github.com/matthewyjiang/rho/commit/9fac1070ba3c2cbcce438b67e85abbf5f63a4696))
* **agents:** workflow nodes keep the rho tool, and leads get the tools that work for them ([#3248](https://github.com/matthewyjiang/rho/issues/3248)) ([e5274be](https://github.com/matthewyjiang/rho/commit/e5274bec62348f7b8c8e893c9ae8d32073fa2ebb))
* **bot:** let replies, files and other bots ask for work ([#3271](https://github.com/matthewyjiang/rho/issues/3271)) ([188986e](https://github.com/matthewyjiang/rho/commit/188986e8831207a8d4ceef950315708d1fc0aef7))
* **bot:** let the bot mention other bots in linked channels ([#3268](https://github.com/matthewyjiang/rho/issues/3268)) ([2f56377](https://github.com/matthewyjiang/rho/commit/2f56377be2b49d5eb3502ad994d44256a3932e86))
* **bot:** remind again after a steer kept the reminder from the model ([#3221](https://github.com/matthewyjiang/rho/issues/3221)) ([11a7933](https://github.com/matthewyjiang/rho/commit/11a79338857b2964db047b05096ce72fed0f32cf))
* **bot:** show people a lead's Discord task without the text for its model ([#3234](https://github.com/matthewyjiang/rho/issues/3234)) ([04592e1](https://github.com/matthewyjiang/rho/commit/04592e1f1f1513f2596286bd1da46dbf4a70f2c3))
* **browser:** make select all and editing shortcuts work on macOS ([#3272](https://github.com/matthewyjiang/rho/issues/3272)) ([c7de2a4](https://github.com/matthewyjiang/rho/commit/c7de2a46a2777daf781de43c57ecf55b6435e8d0))
* **daemon:** keep an accepted prompt whose turn is cut short ([#3238](https://github.com/matthewyjiang/rho/issues/3238)) ([9c686c3](https://github.com/matthewyjiang/rho/commit/9c686c36bb83bdbebe1fe517621319f40389cc22))
* **daemon:** pair while the service is off ([#3250](https://github.com/matthewyjiang/rho/issues/3250)) ([3beb5dc](https://github.com/matthewyjiang/rho/commit/3beb5dce411742ee57cd692790c230d7e82d5f45))
* **daemon:** start a daemon when a restart ends the old one ([#3225](https://github.com/matthewyjiang/rho/issues/3225)) ([82f02c0](https://github.com/matthewyjiang/rho/commit/82f02c08722899bd007524ab0fa1517d20842b6d))
* **daemon:** wait for a bridge record that is being replaced ([#3227](https://github.com/matthewyjiang/rho/issues/3227)) ([10c502f](https://github.com/matthewyjiang/rho/commit/10c502f448f288d7c0069c1b777eb0277ef9119c))
* **lead:** answer reports with a prompt so work doesn't stall ([#3275](https://github.com/matthewyjiang/rho/issues/3275)) ([2709ead](https://github.com/matthewyjiang/rho/commit/2709ead5f2b1c1791660b9cb24c987569b233641))
* **mcp:** answer the calls read before stdin closed ([#3261](https://github.com/matthewyjiang/rho/issues/3261)) ([da989a3](https://github.com/matthewyjiang/rho/commit/da989a327ee3e7ed903e023869fc85f0c49e3967))
* **process:** end what a tool moved to another process group ([#3066](https://github.com/matthewyjiang/rho/issues/3066)) ([59212bc](https://github.com/matthewyjiang/rho/commit/59212bcc890eadeb0396316651fbb7aa5faae5c8))
* **providers:** say in any client how an AWS login or region went wrong ([#3058](https://github.com/matthewyjiang/rho/issues/3058)) ([b60b3e1](https://github.com/matthewyjiang/rho/commit/b60b3e107524d72efd0f59ae12198573d7d2e241))
* **session:** keep the model's checklist note out of the transcript ([#3264](https://github.com/matthewyjiang/rho/issues/3264)) ([dcea2d4](https://github.com/matthewyjiang/rho/commit/dcea2d498c29011be645c85709776defe3aad403))
* **sessions:** keep a session active while work a restart cut off is untold ([#3277](https://github.com/matthewyjiang/rho/issues/3277)) ([e9b64fb](https://github.com/matthewyjiang/rho/commit/e9b64fbc8f85d5b9dc049f35e7f83a0440febc0a))
* **sessions:** keep the row of a session that can't be read ([#3258](https://github.com/matthewyjiang/rho/issues/3258)) ([8898f08](https://github.com/matthewyjiang/rho/commit/8898f08a65c52520b3e25a3bc1d6325efafc5871))
* **sessions:** list the sessions of a home that moved away and back ([#3257](https://github.com/matthewyjiang/rho/issues/3257)) ([0d18fd9](https://github.com/matthewyjiang/rho/commit/0d18fd94f7c38be29d46e0d4ea9f694a921894f9))
* **sessions:** save a message for the model with the row that shows it ([#3263](https://github.com/matthewyjiang/rho/issues/3263)) ([f49fd09](https://github.com/matthewyjiang/rho/commit/f49fd09896f21eb724e966f5dfe10f6e1a1005a3))
* **sessions:** show a session as done only once its work is over ([#3239](https://github.com/matthewyjiang/rho/issues/3239)) ([55cfca3](https://github.com/matthewyjiang/rho/commit/55cfca3eac962e65b3a00565b31a139fceaeb4a4))
* **sessions:** start sessions in a linked Windows machine's folders ([#3226](https://github.com/matthewyjiang/rho/issues/3226)) ([af838c8](https://github.com/matthewyjiang/rho/commit/af838c83c724f168c4c684f80be3875c851aabc8))
* **tui:** keep RHO_LOG lines off the terminal UI's screen ([#3269](https://github.com/matthewyjiang/rho/issues/3269)) ([a1d2987](https://github.com/matthewyjiang/rho/commit/a1d29878bb36cc506ee43aa799927885516869a4))
* **tui:** keep stderr and exit status in long inline shell results ([#3080](https://github.com/matthewyjiang/rho/issues/3080)) ([7d7f33a](https://github.com/matthewyjiang/rho/commit/7d7f33a00d9791ae0e681356098a0e83aeec7469))
* **tui:** show hand edits of config.toml when /config opens ([#3028](https://github.com/matthewyjiang/rho/issues/3028)) ([06fe6bc](https://github.com/matthewyjiang/rho/commit/06fe6bc0cb29a043e3336e613af3fa8b90177109))


### Performance Improvements

* **bot:** save the bot's chat when it is made ([#3134](https://github.com/matthewyjiang/rho/issues/3134)) ([b957b50](https://github.com/matthewyjiang/rho/commit/b957b50040655fde6bf2c7b6757fd717340c9452))
* **daemon:** count what a restart cuts short with one look at the jobs ([#3265](https://github.com/matthewyjiang/rho/issues/3265)) ([d430b3d](https://github.com/matthewyjiang/rho/commit/d430b3d0b97f5d7c3e439d5df3b6ae0c7a6934cc))
* **pull-requests:** read config.toml once for each folder search ([#3260](https://github.com/matthewyjiang/rho/issues/3260)) ([3dd86fc](https://github.com/matthewyjiang/rho/commit/3dd86fc08b8b528e9cbd3877fd002582bb18f21d))
* **pull-requests:** read listed pull requests that merged once an hour ([#3242](https://github.com/matthewyjiang/rho/issues/3242)) ([d8de015](https://github.com/matthewyjiang/rho/commit/d8de015e61a4dff9f190bc4553cdd7a35ecc1491))
* **sessions:** list only the jobs of the sessions asked for ([#3241](https://github.com/matthewyjiang/rho/issues/3241)) ([e268fee](https://github.com/matthewyjiang/rho/commit/e268feee113b9a2f44a062f4ec7721516596d5d1))
* **sessions:** list sessions from the index alone ([#3233](https://github.com/matthewyjiang/rho/issues/3233)) ([68269bb](https://github.com/matthewyjiang/rho/commit/68269bb74f17fe429a1290ae16616ba418b630ca))
* **sessions:** search without looking at every session's file first ([#3259](https://github.com/matthewyjiang/rho/issues/3259)) ([c1e599a](https://github.com/matthewyjiang/rho/commit/c1e599ab3fab449037ec1a35e77c1023d82beaac))
* **triggers:** start a trigger's check without forking the daemon ([#3222](https://github.com/matthewyjiang/rho/issues/3222)) ([89243c8](https://github.com/matthewyjiang/rho/commit/89243c88246b6a60c857fa3b99e4c3d54c7db08d))
* **usage:** record requests that wait for the usage ledger in one commit ([#3126](https://github.com/matthewyjiang/rho/issues/3126)) ([540c038](https://github.com/matthewyjiang/rho/commit/540c0385ec4462377d9cb2f50c02bfff37908fde))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.13.0 to 6.13.1
    * rho-providers bumped from 3.23.0 to 3.23.1

## [3.37.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.36.0...rho-coding-agent-v3.37.0) (2026-12-27)


### Features

* **bot:** choose the mode work from a channel runs in ([#3192](https://github.com/matthewyjiang/rho/issues/3192)) ([45cff5a](https://github.com/matthewyjiang/rho/commit/45cff5aeda4ac382253adf8f6dd50cfaee0cd09a))
* **bot:** give a Discord bot without a picture its Rho face at setup ([#3132](https://github.com/matthewyjiang/rho/issues/3132)) ([121006b](https://github.com/matthewyjiang/rho/commit/121006bb1f15ba5187f50b187c492c69a1c24545))
* **bot:** let a channel check and stop the work it started ([#3181](https://github.com/matthewyjiang/rho/issues/3181)) ([9c70bb5](https://github.com/matthewyjiang/rho/commit/9c70bb51176d81a98ee67f2ba255ce1b068174cc))
* **bot:** let a channel read its projects' pull requests ([#3186](https://github.com/matthewyjiang/rho/issues/3186)) ([2ea96fc](https://github.com/matthewyjiang/rho/commit/2ea96fc956437e99ab6ecb6df4865a6dc573a100))
* **bot:** let the bot look things up in its Rho chat from a channel ([#3195](https://github.com/matthewyjiang/rho/issues/3195)) ([5a4a09c](https://github.com/matthewyjiang/rho/commit/5a4a09c1a9d8a3cb2db672337256fdf24b34488f))
* **bot:** let the bot notice owner activity across linked conversations ([#3100](https://github.com/matthewyjiang/rho/issues/3100)) ([1d1d69c](https://github.com/matthewyjiang/rho/commit/1d1d69c15148703c84854323ca1dc581160b7aa2))
* **bot:** let the bot run commands in a channel, in a sandbox ([#3178](https://github.com/matthewyjiang/rho/issues/3178)) ([21930a7](https://github.com/matthewyjiang/rho/commit/21930a719584c9d0bc11efd73e71ae27bddb083a))
* **bot:** let the bot show forms and choices in its private chat ([#3198](https://github.com/matthewyjiang/rho/issues/3198)) ([fbb626c](https://github.com/matthewyjiang/rho/commit/fbb626cfe055a5765c72bf51c70fc92192b9b3cc))
* **bot:** let the lead reply to the channel that asked ([#3180](https://github.com/matthewyjiang/rho/issues/3180)) ([17d6749](https://github.com/matthewyjiang/rho/commit/17d674908cfc88ddcd0c6ece32396b6a03064a93))
* **bot:** let the owner give the bot web access in a channel ([#3174](https://github.com/matthewyjiang/rho/issues/3174)) ([2ae1f58](https://github.com/matthewyjiang/rho/commit/2ae1f58da07ca659d9616b7df70ccc229cae80d3))
* **bot:** let the owner turn off approval for posts to a channel ([#3166](https://github.com/matthewyjiang/rho/issues/3166)) ([507bf37](https://github.com/matthewyjiang/rho/commit/507bf373b86e1583f282ebfe9dfb89973c2f4e68))
* **bot:** run channel work in auto ([#3157](https://github.com/matthewyjiang/rho/issues/3157)) ([352fc10](https://github.com/matthewyjiang/rho/commit/352fc10575df40decd864d75a8283bda296c0118))
* **bot:** show the bot images people post in a Discord channel ([#3187](https://github.com/matthewyjiang/rho/issues/3187)) ([0d6fcfe](https://github.com/matthewyjiang/rho/commit/0d6fcfe1b25392c73ee8efcb92914a9dd062dc8d))
* **daemon:** keep and run messages sent while a session is busy ([#2892](https://github.com/matthewyjiang/rho/issues/2892)) ([c2b2277](https://github.com/matthewyjiang/rho/commit/c2b2277acea9ef3b85be9520501bef8a44e0c258))
* **protocol:** list a pull request's artifacts ([#3205](https://github.com/matthewyjiang/rho/issues/3205)) ([056c931](https://github.com/matthewyjiang/rho/commit/056c931632b56c1c0e4190db051674a8e4fd642a))
* **protocol:** read a pull request that no session has linked ([#3218](https://github.com/matthewyjiang/rho/issues/3218)) ([41ce60f](https://github.com/matthewyjiang/rho/commit/41ce60f5c9a291bcbae6b8439594ee9de5be45e7))
* **sdk:** add `HostInputRefusal::Unattended`, for a question nobody is there to answer ([8ed73ad](https://github.com/matthewyjiang/rho/commit/8ed73ad3d2cff66331b9f2352690fb8396b52039))
* **sessions:** have agents mention a session as a link with its title ([#3220](https://github.com/matthewyjiang/rho/issues/3220)) ([aafc7c1](https://github.com/matthewyjiang/rho/commit/aafc7c1dfce83029664b0ee8c84a5d84c1ca42d6))
* **tui:** go to the next part that needs you with Alt+U ([#3188](https://github.com/matthewyjiang/rho/issues/3188)) ([1d53c79](https://github.com/matthewyjiang/rho/commit/1d53c793de2aab96d16a6cf8bd900723d2132e69))
* **tui:** keep queued messages in the daemon ([#2910](https://github.com/matthewyjiang/rho/issues/2910)) ([95fa59a](https://github.com/matthewyjiang/rho/commit/95fa59a8123994b67fcfadc034c9b072ef64a5cb))


### Bug Fixes

* **auth:** use a custom host's stored key for internal agents ([#3189](https://github.com/matthewyjiang/rho/issues/3189)) ([2bf2513](https://github.com/matthewyjiang/rho/commit/2bf2513f8120e258e645bc4fda18725ada9a0221))
* **bot:** act on every stop a channel's work takes ([#3190](https://github.com/matthewyjiang/rho/issues/3190)) ([0edb626](https://github.com/matthewyjiang/rho/commit/0edb62663bc4c1ab9224a4925f3b2a83286b8250))
* **bot:** designate an idle lead that is still loading ([#3179](https://github.com/matthewyjiang/rho/issues/3179)) ([deadc31](https://github.com/matthewyjiang/rho/commit/deadc31dc1ad59aabf291b8ddee9e28e4f9e8ad4))
* **bot:** finish channel work in Auto when nobody is there ([#3175](https://github.com/matthewyjiang/rho/issues/3175)) ([8ed73ad](https://github.com/matthewyjiang/rho/commit/8ed73ad3d2cff66331b9f2352690fb8396b52039))
* **bot:** put verified Discord mentions where the bot addresses people ([#3122](https://github.com/matthewyjiang/rho/issues/3122)) ([4ec156b](https://github.com/matthewyjiang/rho/commit/4ec156bac38f4d91607951be421917c5a197e0f8))
* **bot:** stop taking a post on Discord for an answer to its owner ([#3203](https://github.com/matthewyjiang/rho/issues/3203)) ([156e76d](https://github.com/matthewyjiang/rho/commit/156e76d301d6de5b53c579d153da15dad27eac86))
* **bot:** tell the channel's session why its work ended without an answer ([#3173](https://github.com/matthewyjiang/rho/issues/3173)) ([9c91bd4](https://github.com/matthewyjiang/rho/commit/9c91bd4cb45f017bfdf6ffe06cb3076cec6cebd6))
* **daemon:** answer a client of another build without waiting for a session ([#3148](https://github.com/matthewyjiang/rho/issues/3148)) ([47ebcae](https://github.com/matthewyjiang/rho/commit/47ebcae0cb1c93ac3228be7515af232eba7890ee))
* **daemon:** continue turns after a restart that ran out of time ([#3169](https://github.com/matthewyjiang/rho/issues/3169)) ([63c1ca7](https://github.com/matthewyjiang/rho/commit/63c1ca74cb81b10e2cbee0cf2a019ad251e41dda))
* **daemon:** drop a session's buffered events once their turn is saved ([#3139](https://github.com/matthewyjiang/rho/issues/3139)) ([e7a9cca](https://github.com/matthewyjiang/rho/commit/e7a9cca3fb2ab8395261f0c8c2ce1bdca3bb45df))
* **daemon:** finish saving triggers before another daemon starts ([#3161](https://github.com/matthewyjiang/rho/issues/3161)) ([16c4cb5](https://github.com/matthewyjiang/rho/commit/16c4cb53b63b3caf4d7796a7b275dfc72a67da98))
* **daemon:** hand over background work when a restart runs out of time ([#3140](https://github.com/matthewyjiang/rho/issues/3140)) ([aa03ab3](https://github.com/matthewyjiang/rho/commit/aa03ab3e35f40b835eb4de28ff88b599a6ede7a1))
* **daemon:** keep sessions listed after their worktree is pruned ([#3162](https://github.com/matthewyjiang/rho/issues/3162)) ([3d24f19](https://github.com/matthewyjiang/rho/commit/3d24f193c7a5c56c00a25d8cc7ac3cef89603acd))
* **daemon:** keep your sign-in when a restart interrupts its renewal ([#3193](https://github.com/matthewyjiang/rho/issues/3193)) ([fad47ff](https://github.com/matthewyjiang/rho/commit/fad47ff894df7e988cddb54ad77f05faa3544df0))
* **daemon:** list a reopened subagent's session under its parent ([#2930](https://github.com/matthewyjiang/rho/issues/2930)) ([9e47e10](https://github.com/matthewyjiang/rho/commit/9e47e10d39a7c0920b02ba3ea8d71c4e43be5fbb))
* **daemon:** stop without waiting for a list of many folders ([#3171](https://github.com/matthewyjiang/rho/issues/3171)) ([752879c](https://github.com/matthewyjiang/rho/commit/752879c12a5be87f0422bd539238cb409288e10d))
* **daemon:** tell a session of its lost work at its next turn, whoever starts it ([#3202](https://github.com/matthewyjiang/rho/issues/3202)) ([b5f8716](https://github.com/matthewyjiang/rho/commit/b5f8716d7877bb9bb4fcfa31f5c4d42f57a1a389))
* **git:** read a folder's index off the busy runtime ([#3143](https://github.com/matthewyjiang/rho/issues/3143)) ([a14e10c](https://github.com/matthewyjiang/rho/commit/a14e10cee6c0d419b3dcf9fbd7e2c0291b304fbb))
* **mesh:** tell a linked starter about an interrupted turn once ([#3199](https://github.com/matthewyjiang/rho/issues/3199)) ([c20cf12](https://github.com/matthewyjiang/rho/commit/c20cf12b590c374254a25be5a59807841012c376))
* **sdk:** keep serving a run after `BoundaryInputRequest::respond` returns false, which can now mean the run left the checkpoint for a steer ([ce1d917](https://github.com/matthewyjiang/rho/commit/ce1d91749e527358ce444d8ed29020a280dc1cdf))
* **sdk:** let a steer end a turn's wait for background work ([#3152](https://github.com/matthewyjiang/rho/issues/3152)) ([ce1d917](https://github.com/matthewyjiang/rho/commit/ce1d91749e527358ce444d8ed29020a280dc1cdf))
* **sessions:** note a transcript's size and time before reading it ([#3099](https://github.com/matthewyjiang/rho/issues/3099)) ([899d827](https://github.com/matthewyjiang/rho/commit/899d8274c99efad741fae38f7a2eccb8c2fc7d27))
* **triggers:** end a one-time trigger once a turn reads its prompt ([#3194](https://github.com/matthewyjiang/rho/issues/3194)) ([3b02a67](https://github.com/matthewyjiang/rho/commit/3b02a675755070d4688967ace433b2b64dc4f9ba))
* **triggers:** stop the daemon spinning on a one-time trigger at its daily limit ([#3204](https://github.com/matthewyjiang/rho/issues/3204)) ([c9b3def](https://github.com/matthewyjiang/rho/commit/c9b3def69ceb825180cd0e0d9e4dad71d31c1dbc))
* **tui:** never send a steer again that the turn may have read ([#3211](https://github.com/matthewyjiang/rho/issues/3211)) ([56babff](https://github.com/matthewyjiang/rho/commit/56babffe39962ac445e054cf28fb9973986b033b))
* **ui:** count only unanswered questions after a shared send ([#3163](https://github.com/matthewyjiang/rho/issues/3163)) ([35dc4d7](https://github.com/matthewyjiang/rho/commit/35dc4d73cb18b5638cceb3aab160ce779cbb600d))


### Performance Improvements

* **search:** look up the current session's messages before matching ([#3159](https://github.com/matthewyjiang/rho/issues/3159)) ([2199ceb](https://github.com/matthewyjiang/rho/commit/2199cebfa33f6dc8830ba0d7a4e054b3aa6899db))
* **sessions:** read a session's mark while a save is under way ([#3149](https://github.com/matthewyjiang/rho/issues/3149)) ([c1e8777](https://github.com/matthewyjiang/rho/commit/c1e877708dbe5af6455f4e665ad74b9c9f461abf))
* **sessions:** set a private mode only where it is another ([#3130](https://github.com/matthewyjiang/rho/issues/3130)) ([6e58bff](https://github.com/matthewyjiang/rho/commit/6e58bffdab0eb461c664d779b78594efb95eb1f1))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 3.22.1 to 3.23.0

## [3.36.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.35.0...rho-coding-agent-v3.36.0) (2026-12-26)


### Features

* **agents:** wait for events, and end what you start ([#3071](https://github.com/matthewyjiang/rho/issues/3071)) ([46c79df](https://github.com/matthewyjiang/rho/commit/46c79dfa8f039a46ae8d97e65f7dfef2500eca05))
* **bot:** confirm linked channel messages in private chat ([#3098](https://github.com/matthewyjiang/rho/issues/3098)) ([d17b8dc](https://github.com/matthewyjiang/rho/commit/d17b8dcdf8afedd82a61e6ee19b70ec0ba6f4d38))
* **bot:** follow up privately on recent Discord replies ([#3095](https://github.com/matthewyjiang/rho/issues/3095)) ([b526741](https://github.com/matthewyjiang/rho/commit/b526741a47c7b88d604ba6287d331d565a8291f2))
* **bot:** isolate each bot’s runtime and preserve existing conversations ([#3110](https://github.com/matthewyjiang/rho/issues/3110)) ([be62b79](https://github.com/matthewyjiang/rho/commit/be62b79938d6dc12c01927e9e71c859ccc48a5cd))
* **bot:** keep Discord writers’ pictures with their messages ([#3094](https://github.com/matthewyjiang/rho/issues/3094)) ([36c8290](https://github.com/matthewyjiang/rho/commit/36c8290021eb87da61167674bda7db71745083c2))
* **bot:** keep ongoing work with the bot across projects ([#3092](https://github.com/matthewyjiang/rho/issues/3092)) ([34cd42a](https://github.com/matthewyjiang/rho/commit/34cd42a9b86fedf9e13cc907aaac91f9ec7c2545))
* **bot:** route channel work to a project or designated local lead ([#3108](https://github.com/matthewyjiang/rho/issues/3108)) ([5f3d623](https://github.com/matthewyjiang/rho/commit/5f3d6233db75d75b35c553017e07d6a117b16c42))
* **bot:** select and manage multiple bots by stable ID ([#3116](https://github.com/matthewyjiang/rho/issues/3116)) ([702f8a5](https://github.com/matthewyjiang/rho/commit/702f8a5e3f3fc9c1f996196c768b5bb8b4d0c240))
* **browser:** return from a tab that keeps moving, and note little text less often ([#3051](https://github.com/matthewyjiang/rho/issues/3051)) ([99ed237](https://github.com/matthewyjiang/rho/commit/99ed237851c4ad09ffae3ea0d7ca4c761f3e5982))
* **browser:** tell a person that their page crashed ([#3062](https://github.com/matthewyjiang/rho/issues/3062)) ([c429bbe](https://github.com/matthewyjiang/rho/commit/c429bbea024d64e9ca9d8107bbc505ea3347542f))
* **daemon:** list and run the slash commands an external agent announces ([#3127](https://github.com/matthewyjiang/rho/issues/3127)) ([3fc2661](https://github.com/matthewyjiang/rho/commit/3fc266176b45aa837b6e5c88011f55c79b9dfe8a))
* **forge:** track and review GitLab.com merge requests with glab ([#3075](https://github.com/matthewyjiang/rho/issues/3075)) ([b604e3c](https://github.com/matthewyjiang/rho/commit/b604e3c02906eac1ace5ac3dc6e13481b2da0bea))
* **forge:** track GitCafe pull requests without an adapter ([#3101](https://github.com/matthewyjiang/rho/issues/3101)) ([ad1b91c](https://github.com/matthewyjiang/rho/commit/ad1b91c73776a147207ce5e71a26deb2db0c4bf1))
* **forge:** use saved CLI logins for GitCafe, Gitea and Codeberg ([#3136](https://github.com/matthewyjiang/rho/issues/3136)) ([984c62b](https://github.com/matthewyjiang/rho/commit/984c62b742857778df63f6e7f179b274cb6af715))
* **hooks:** run a hook when something keeps a trigger from running ([#3048](https://github.com/matthewyjiang/rho/issues/3048)) ([3ca261d](https://github.com/matthewyjiang/rho/commit/3ca261df1f843f2d10ae67c24d019e3d93791106))
* **mcp:** mark which tools only read ([#3111](https://github.com/matthewyjiang/rho/issues/3111)) ([ae8188c](https://github.com/matthewyjiang/rho/commit/ae8188c7ec19cc6221f4170f232a98b40db45703))
* **mesh:** follow jobs of sessions started on linked machines ([#3124](https://github.com/matthewyjiang/rho/issues/3124)) ([e4de4b3](https://github.com/matthewyjiang/rho/commit/e4de4b3efad80fff8aa36b32c811d11864b6a712))
* **sessions:** let a prompt join a running turn and answer in compact JSON ([#3011](https://github.com/matthewyjiang/rho/issues/3011)) ([594c0a3](https://github.com/matthewyjiang/rho/commit/594c0a366941fb80fe9e70e9e1bc7084c832e901))
* **tools:** let a long command go on in the background instead of blocking the agent ([#3054](https://github.com/matthewyjiang/rho/issues/3054)) ([49f6c9a](https://github.com/matthewyjiang/rho/commit/49f6c9ab882755833a1b26df870a907a3f12bffb))
* **triggers:** choose an agent and permission mode for new sessions ([#3112](https://github.com/matthewyjiang/rho/issues/3112)) ([f052808](https://github.com/matthewyjiang/rho/commit/f0528084218287c92dd515a69d5880656c67935e))
* **triggers:** deliver a prompt once at a timestamp or on first news ([#3133](https://github.com/matthewyjiang/rho/issues/3133)) ([3b171f6](https://github.com/matthewyjiang/rho/commit/3b171f67c13133643a416f9228ae8ba467db571c))
* **triggers:** hold an agent's trigger to the permission mode its session was in ([#3102](https://github.com/matthewyjiang/rho/issues/3102)) ([86b5a64](https://github.com/matthewyjiang/rho/commit/86b5a64b0c912cb77d256e6e931a2662190ca288))
* **tui:** say that a session needs you when a question waits on its surface ([#3027](https://github.com/matthewyjiang/rho/issues/3027)) ([e32fec7](https://github.com/matthewyjiang/rho/commit/e32fec75bba5b600f51d79e089f6bb357155ff08))


### Bug Fixes

* **agents:** tell an agent which subagents the daemon's end took ([#3050](https://github.com/matthewyjiang/rho/issues/3050)) ([9bf9a25](https://github.com/matthewyjiang/rho/commit/9bf9a25599e33ca6b76c4424cae5d25f34849f81))
* **auth:** keep overlapping processes from spending a sign-in twice ([#3119](https://github.com/matthewyjiang/rho/issues/3119)) ([a99d5ce](https://github.com/matthewyjiang/rho/commit/a99d5ce707f75e45f8cb15dfdba31dc94664a151))
* **auth:** keep sign-ins when renewals overlap or a turn stops ([#3103](https://github.com/matthewyjiang/rho/issues/3103)) ([4b920c9](https://github.com/matthewyjiang/rho/commit/4b920c9e39573c953a4f81a410571bf33b5ea37a))
* **auth:** save pending sign-in renewals before shutdown ([#3113](https://github.com/matthewyjiang/rho/issues/3113)) ([2a0101d](https://github.com/matthewyjiang/rho/commit/2a0101d7d9361903baa4a09d959a4fad656a2b78))
* **bot:** allow selecting a single project inside Rho home ([#3089](https://github.com/matthewyjiang/rho/issues/3089)) ([8420f8c](https://github.com/matthewyjiang/rho/commit/8420f8ccd9281adbc4ebfc8d00858e8326b25061))
* **bot:** signal typing without exposing undelivered replies ([#3091](https://github.com/matthewyjiang/rho/issues/3091)) ([4dfbb3d](https://github.com/matthewyjiang/rho/commit/4dfbb3d628a47c390cbfadea0ba7c7f51887eb79))
* **daemon:** answer which sessions news reopens without a lock ([#3069](https://github.com/matthewyjiang/rho/issues/3069)) ([eb9e6e5](https://github.com/matthewyjiang/rho/commit/eb9e6e504a43d8e300b69b43dec06137429657c8))
* **daemon:** end a turn at once when it is cancelled while it waits for the runtime ([#3086](https://github.com/matthewyjiang/rho/issues/3086)) ([23003ea](https://github.com/matthewyjiang/rho/commit/23003ead3889ba2556f9e790bd4ab4844ec3c001))
* **daemon:** let the next prompt start while a turn's end waits for the forge ([#3052](https://github.com/matthewyjiang/rho/issues/3052)) ([34eebff](https://github.com/matthewyjiang/rho/commit/34eebff91d4058c3057d206405d3e605d879ac31))
* **hooks:** allow one repair at a time and report missing hooks on observe ([#3104](https://github.com/matthewyjiang/rho/issues/3104)) ([2a52ef8](https://github.com/matthewyjiang/rho/commit/2a52ef89001891ef6198811619c8da373afb381a))
* **lead:** distinguish peer and private bot messages from delegation ([#3121](https://github.com/matthewyjiang/rho/issues/3121)) ([f79fc52](https://github.com/matthewyjiang/rho/commit/f79fc525241977a2b7113c44c62e29e27b893e96))
* **process:** stop waiting on output a timed-out process left open ([#3004](https://github.com/matthewyjiang/rho/issues/3004)) ([1396d4f](https://github.com/matthewyjiang/rho/commit/1396d4f556eb4ba4a84bebdd140089d88c190027))
* **session:** keep saving a turn's steps after a steer or compaction ([#3064](https://github.com/matthewyjiang/rho/issues/3064)) ([7802515](https://github.com/matthewyjiang/rho/commit/7802515d9490fd5648ad0b66bfc619c714ba47c9))
* **sessions:** hold steers and joined prompts to the sender's permission mode ([#3079](https://github.com/matthewyjiang/rho/issues/3079)) ([9fc86a0](https://github.com/matthewyjiang/rho/commit/9fc86a0560d86f3c2d118bfbb0a2ea234249597a))
* **sessions:** let a search index refresh finish before newer ones start ([#3016](https://github.com/matthewyjiang/rho/issues/3016)) ([88b78c7](https://github.com/matthewyjiang/rho/commit/88b78c77a9d03c8ca61e8fa041cf4eccee684211))
* **sessions:** tell agents to expect notices for turns on linked machines ([#3106](https://github.com/matthewyjiang/rho/issues/3106)) ([c9c2e30](https://github.com/matthewyjiang/rho/commit/c9c2e307e99352781a99812bfec85f85f03fa3cf))
* **triggers:** identify session approvals without skipping existing hooks ([#3131](https://github.com/matthewyjiang/rho/issues/3131)) ([90e29a5](https://github.com/matthewyjiang/rho/commit/90e29a53e0f1b2ad311260280cf60a33e328207c))
* **triggers:** skip empty model calls when a queued trigger disappears ([#3115](https://github.com/matthewyjiang/rho/issues/3115)) ([b9f485f](https://github.com/matthewyjiang/rho/commit/b9f485f8d85c8dba32f1db1c2bcbd72daec925a7))
* **tui:** keep commands sent during a turn in the message box ([#2987](https://github.com/matthewyjiang/rho/issues/2987)) ([c0ae7d9](https://github.com/matthewyjiang/rho/commit/c0ae7d9b15fd64896bd355c0641030e4cdb83f8c))
* **tui:** keep saying that rho reconnected when a turn starts at once ([#3059](https://github.com/matthewyjiang/rho/issues/3059)) ([eb9e9eb](https://github.com/matthewyjiang/rho/commit/eb9e9eb6c9cea881a4054df6a50a619ae99764bc))
* **ui:** refuse obscured fields on live surfaces ([#3088](https://github.com/matthewyjiang/rho/issues/3088)) ([c4f6fde](https://github.com/matthewyjiang/rho/commit/c4f6fdeae4f9d446cc3066496bd8204cd2a6a1dd))
* **web:** match search hit numbers to stored page indices ([#3084](https://github.com/matthewyjiang/rho/issues/3084)) ([0f514a6](https://github.com/matthewyjiang/rho/commit/0f514a6ab2f5c43b780a5c39483468c95c463f11))
* **windows:** keep the hooks file readable while it is saved ([#3037](https://github.com/matthewyjiang/rho/issues/3037)) ([b2d62e0](https://github.com/matthewyjiang/rho/commit/b2d62e075d8d105719034e40ba97ddb5ba9d7be1))
* **workflow:** plan workflows on machines with 64 cores or more ([#3067](https://github.com/matthewyjiang/rho/issues/3067)) ([1c3ccae](https://github.com/matthewyjiang/rho/commit/1c3ccae73e1486a6c46a0d270b571b030258b775))
* **worktree:** open a session again after git was killed adding its worktree back ([#3045](https://github.com/matthewyjiang/rho/issues/3045)) ([4fb1890](https://github.com/matthewyjiang/rho/commit/4fb189006da406f8838e0e8e862c0a3254a0e9f1))


### Performance Improvements

* **codemode:** compact JSON results to fit more output ([#3082](https://github.com/matthewyjiang/rho/issues/3082)) ([7db8b48](https://github.com/matthewyjiang/rho/commit/7db8b4857698c300480dd77d78605b00bf2e11c0))
* **daemon:** let a client count the time of running turns itself ([#3073](https://github.com/matthewyjiang/rho/issues/3073)) ([c534fd2](https://github.com/matthewyjiang/rho/commit/c534fd2bc85819d0252c1a2877a1ee0ee060b7d5))
* **pull-requests:** let reads that wait for a forge host go out together ([#3096](https://github.com/matthewyjiang/rho/issues/3096)) ([147a3c4](https://github.com/matthewyjiang/rho/commit/147a3c4815d7d7fd964b11d6ebb6cb36881feb9a))
* **sessions:** parse only transcripts whose index row can't be used ([#2980](https://github.com/matthewyjiang/rho/issues/2980)) ([11c4a6d](https://github.com/matthewyjiang/rho/commit/11c4a6de06ff27c593abb0c10becf6ad26f173fd))
* **sessions:** write the session rows of waiting saves in one commit ([#3085](https://github.com/matthewyjiang/rho/issues/3085)) ([bd3dc11](https://github.com/matthewyjiang/rho/commit/bd3dc11cde20e5ac80726d2599edc8432f11c92a))
* **worktree:** skip copying unrelated jobs during prune checks ([#3135](https://github.com/matthewyjiang/rho/issues/3135)) ([33b7d47](https://github.com/matthewyjiang/rho/commit/33b7d478a963c782084639301c2e4b4e34cbbdaa))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.11.0 to 6.12.0
    * rho-providers bumped from 3.22.0 to 3.22.1
    * rho-browser bumped from 0.6.0 to 0.7.0

## [3.35.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.34.0...rho-coding-agent-v3.35.0) (2026-12-25)


### Features

* **auth:** use a signed-in subscription before an API key ([#3029](https://github.com/matthewyjiang/rho/issues/3029)) ([f3850b8](https://github.com/matthewyjiang/rho/commit/f3850b84911d242264b7b44df6d248d9c25b4a98))
* **bot:** keep a bot to talk to in Rho and on Discord ([#3070](https://github.com/matthewyjiang/rho/issues/3070)) ([4a6d651](https://github.com/matthewyjiang/rho/commit/4a6d651b68ccbb5e97c3a0a2b13a151a7bb6e2a2))
* **browser:** follow a page that sends the tab on by itself ([#3040](https://github.com/matthewyjiang/rho/issues/3040)) ([370cd75](https://github.com/matthewyjiang/rho/commit/370cd754b838cffdce80272a40b943071b16b0cb))
* **browser:** read only the part of the page in view ([af2018e](https://github.com/matthewyjiang/rho/commit/af2018eb0c312d02e6ea227198bd10eaf356fc0a))
* **browser:** say at once that a page's process died ([#3057](https://github.com/matthewyjiang/rho/issues/3057)) ([af158ad](https://github.com/matthewyjiang/rho/commit/af158ada337df6ea21359c7c0872e00c0d1f5893))
* **codemode:** give scripts json and sum ([#2982](https://github.com/matthewyjiang/rho/issues/2982)) ([d470341](https://github.com/matthewyjiang/rho/commit/d47034140e757f0ed488e6ef8109bc1a450a3506))
* **daemon:** download the guest page's pack for a frontend ([#2951](https://github.com/matthewyjiang/rho/issues/2951)) ([2898e6d](https://github.com/matthewyjiang/rho/commit/2898e6d0c823519db555a824464ae43250fcfb29))
* **daemon:** log what keeps a session loaded for an hour ([#3034](https://github.com/matthewyjiang/rho/issues/3034)) ([177317d](https://github.com/matthewyjiang/rho/commit/177317d459a8c89a36ede57186df838e584a9ecb))
* **daemon:** name the session to the commands Rho runs for it ([#2974](https://github.com/matthewyjiang/rho/issues/2974)) ([3be9f7b](https://github.com/matthewyjiang/rho/commit/3be9f7b45569a5af60dfc2aa9253c324de1d70ef))
* **daemon:** say when something on a session's surfaces waits for the person ([#2828](https://github.com/matthewyjiang/rho/issues/2828)) ([3014cf4](https://github.com/matthewyjiang/rho/commit/3014cf4860d52567919ac9ded64931b1f9a598c3))
* **daemon:** serve MCP on the network itself ([#2950](https://github.com/matthewyjiang/rho/issues/2950)) ([1a1d077](https://github.com/matthewyjiang/rho/commit/1a1d0778d8fe3822e8f913da4262a79447e00f4d))
* **machines:** say what a restore allows and check what the person saw ([#2997](https://github.com/matthewyjiang/rho/issues/2997)) ([90ac7ae](https://github.com/matthewyjiang/rho/commit/90ac7aed4b6857799dac1cb1883ed4af11cf2780))
* **protocol:** read what a pull request changes ([#2940](https://github.com/matthewyjiang/rho/issues/2940)) ([dec4ea7](https://github.com/matthewyjiang/rho/commit/dec4ea7f745a6baa44646e3a6b034da6d7866abe))
* **protocol:** say which side a review thread's line is on ([#3014](https://github.com/matthewyjiang/rho/issues/3014)) ([a42b2cd](https://github.com/matthewyjiang/rho/commit/a42b2cd2369e308beeac029e9740e43c07e4b9f9))
* **providers:** add an opt-in AWS Bedrock provider for Claude models ([#2793](https://github.com/matthewyjiang/rho/issues/2793)) ([feeb242](https://github.com/matthewyjiang/rho/commit/feeb242aa5fd396217f7742de5aaba2d9dcddf5c))
* **sessions:** limit a session search by date and show when a match was saved ([#2977](https://github.com/matthewyjiang/rho/issues/2977)) ([92048b5](https://github.com/matthewyjiang/rho/commit/92048b5690da440f12985c86db3fc623986b07ad))
* **sessions:** search linked machines ([#2996](https://github.com/matthewyjiang/rho/issues/2996)) ([711e659](https://github.com/matthewyjiang/rho/commit/711e6593c1fa0b2a1d9c93c3ab2968b96c92ae75))
* **todo:** change single items without resending the list ([#2981](https://github.com/matthewyjiang/rho/issues/2981)) ([fedec95](https://github.com/matthewyjiang/rho/commit/fedec958484928ab371f215af81de1de75c15600))
* **triggers:** count a trigger added from a session's shell as its agent's ([#2979](https://github.com/matthewyjiang/rho/issues/2979)) ([7256b51](https://github.com/matthewyjiang/rho/commit/7256b515ee93af613893dff15d1978e4036193b9))
* **triggers:** keep failed runs in view and retry sessions that don't open ([#3036](https://github.com/matthewyjiang/rho/issues/3036)) ([47eff95](https://github.com/matthewyjiang/rho/commit/47eff9582ca8fd8cee53b2fa54cb9d8ad0ba791f))
* **triggers:** keep rho's words and the agent's apart in a trigger's approval ([#3042](https://github.com/matthewyjiang/rho/issues/3042)) ([5063d1f](https://github.com/matthewyjiang/rho/commit/5063d1ffc7bf2487b1c34439ed1b27e2d63fda20))
* **triggers:** let a person set a trigger's daily limit ([#2988](https://github.com/matthewyjiang/rho/issues/2988)) ([6471b1c](https://github.com/matthewyjiang/rho/commit/6471b1c4d1920ba945fe67d8fe8c6d39e480d83f))
* **triggers:** say what a trigger does when it asks for approval ([#3009](https://github.com/matthewyjiang/rho/issues/3009)) ([9075152](https://github.com/matthewyjiang/rho/commit/9075152f89fbbda1818b551d2cf6d9999c56d7c0))
* **tui:** draw a surface's picture from a file ([#2969](https://github.com/matthewyjiang/rho/issues/2969)) ([bbbc27c](https://github.com/matthewyjiang/rho/commit/bbbc27c5eed417b9ba7ff621bdcdddb89b03bb04))
* **tui:** keep what the user entered on a surface until it is sent ([#2966](https://github.com/matthewyjiang/rho/issues/2966)) ([36d4f01](https://github.com/matthewyjiang/rho/commit/36d4f013a0edb696becb71f04681101fd1f3b4b8))
* **tui:** put choices beside a title in the button block, and lock them once sent ([#2976](https://github.com/matthewyjiang/rho/issues/2976)) ([c7f3ba4](https://github.com/matthewyjiang/rho/commit/c7f3ba44f6a805910e0b6806b735dd30d6b8af29))
* **tui:** search a long A2UI list ([#3008](https://github.com/matthewyjiang/rho/issues/3008)) ([07eb945](https://github.com/matthewyjiang/rho/commit/07eb945cb466126b2e413f0f5244dc94fb1a843b))
* **tui:** show a session's token counts and cache hit rate in /info ([#2949](https://github.com/matthewyjiang/rho/issues/2949)) ([c298bdc](https://github.com/matthewyjiang/rho/commit/c298bdcec5ce7ae17cba78ab8cd13336b13667c1))
* **ui:** say in the transcript what was answered on a surface ([#2968](https://github.com/matthewyjiang/rho/issues/2968)) ([3d077c6](https://github.com/matthewyjiang/rho/commit/3d077c6f75dede148da59b01131972c7c09ac8c9))
* **worktree:** give a session in a folder of repositories a worktree of each named ([#2831](https://github.com/matthewyjiang/rho/issues/2831)) ([9963238](https://github.com/matthewyjiang/rho/commit/9963238c78b7a021bdf69e3b57971a7e5b97a14b))
* **worktree:** treat a session's folder of worktrees like the folder it came from ([#3018](https://github.com/matthewyjiang/rho/issues/3018)) ([3d3ae7c](https://github.com/matthewyjiang/rho/commit/3d3ae7cb5472f81a6091f62529df3be9c13d474b))


### Bug Fixes

* **browser:** finish what site isolation breaks in the browser tools ([#2963](https://github.com/matthewyjiang/rho/issues/2963)) ([6625628](https://github.com/matthewyjiang/rho/commit/662562834680d75d482e7a211a87154463f3e39a))
* **daemon:** end a stopped daemon past work that does not finish ([#3046](https://github.com/matthewyjiang/rho/issues/3046)) ([26475c8](https://github.com/matthewyjiang/rho/commit/26475c8babe921c91e3ed0fea95ce3c4d02ba3ce))
* **daemon:** forget a session's job when the session is deleted ([#2896](https://github.com/matthewyjiang/rho/issues/2896)) ([8a46fef](https://github.com/matthewyjiang/rho/commit/8a46fef349ad2a566b0c6d1b00665bd6dc9e92aa))
* **daemon:** give tools that touch no file and run no command the kind other ([#2946](https://github.com/matthewyjiang/rho/issues/2946)) ([013f72a](https://github.com/matthewyjiang/rho/commit/013f72af05410c89fb64fb5240c9c77939914a4d))
* **daemon:** have an update wait for sessions being opened ([#3032](https://github.com/matthewyjiang/rho/issues/3032)) ([a737f41](https://github.com/matthewyjiang/rho/commit/a737f418160b301ef4dceef4042944571c1829a5))
* **daemon:** let the next question push when the last one reached no device ([#2967](https://github.com/matthewyjiang/rho/issues/2967)) ([90df3c0](https://github.com/matthewyjiang/rho/commit/90df3c03d4e156db5f10f35fb1cef88cef5d905b))
* **daemon:** let the next request push when the last one reached no device ([#3006](https://github.com/matthewyjiang/rho/issues/3006)) ([cc6c5cf](https://github.com/matthewyjiang/rho/commit/cc6c5cff18fb262702f1dfdcba6148278d37ee6b))
* **daemon:** limit how much waits for a client that doesn't read ([#2942](https://github.com/matthewyjiang/rho/issues/2942)) ([9ca360c](https://github.com/matthewyjiang/rho/commit/9ca360c8df65b881a9c5ab36fcec39719af8376e))
* **git:** list a bare repository's worktrees in place of the repository ([#3010](https://github.com/matthewyjiang/rho/issues/3010)) ([d5ec6ec](https://github.com/matthewyjiang/rho/commit/d5ec6ec2449bfb095ed4f24a88c2ebdfdb1f45b8))
* **git:** run git through one place ([#3068](https://github.com/matthewyjiang/rho/issues/3068)) ([71cab34](https://github.com/matthewyjiang/rho/commit/71cab341dea31a1e18b88d39b291960c9149cf2f))
* **hooks:** skip only the wrong entry of a hooks file and tell the person ([#3022](https://github.com/matthewyjiang/rho/issues/3022)) ([5026d58](https://github.com/matthewyjiang/rho/commit/5026d58625c28175c1233edce1c58fcde6eb742b))
* **hooks:** take prompts in a session Rho reopened without hooks trust ([#2973](https://github.com/matthewyjiang/rho/issues/2973)) ([68ca9f6](https://github.com/matthewyjiang/rho/commit/68ca9f6e22f38ad10ada0dd6d6432bd4409cad0e))
* **mcp:** load a server whose tools table lists read_only ([#3038](https://github.com/matthewyjiang/rho/issues/3038)) ([af47021](https://github.com/matthewyjiang/rho/commit/af470212f2d84581ff2425a6bee6909ec8e96231))
* **mesh:** show a stopped machine as stopped though it was still connecting ([#2998](https://github.com/matthewyjiang/rho/issues/2998)) ([e440341](https://github.com/matthewyjiang/rho/commit/e440341d20eaef5801814a0b3d491331a7297393))
* **process:** answer a stop with the process's end ([#2972](https://github.com/matthewyjiang/rho/issues/2972)) ([c27bcf3](https://github.com/matthewyjiang/rho/commit/c27bcf305ebe26fdaf69f12f1aa63e963d29076c))
* **process:** tell an agent which background processes the daemon's end took ([#3015](https://github.com/matthewyjiang/rho/issues/3015)) ([c15dd28](https://github.com/matthewyjiang/rho/commit/c15dd280a7fd258bbd45d1bff4a5cf6d8e96e0a0))
* **pull-requests:** don't take a git that didn't answer for no repository ([#2975](https://github.com/matthewyjiang/rho/issues/2975)) ([5bdfc61](https://github.com/matthewyjiang/rho/commit/5bdfc6124fbedfd6d9641ee286e39475ab9735ad))
* **sessions:** clear a deleted session's text from the machine ([#3026](https://github.com/matthewyjiang/rho/issues/3026)) ([e074fc1](https://github.com/matthewyjiang/rho/commit/e074fc1f88e065052bd6532470bd33365ab27c6a))
* **sessions:** list every session when one folder's disk doesn't answer ([#2939](https://github.com/matthewyjiang/rho/issues/2939)) ([8bffae6](https://github.com/matthewyjiang/rho/commit/8bffae6d6c55ca57d852cd1f07929183928eb42a))
* **sessions:** say in the question which worktrees a new session gets ([#3033](https://github.com/matthewyjiang/rho/issues/3033)) ([9444161](https://github.com/matthewyjiang/rho/commit/94441611eb315f547034ba811269beb3ea4f6a18))
* **sessions:** search the repositories a session outside Git works in ([#2960](https://github.com/matthewyjiang/rho/issues/2960)) ([170a578](https://github.com/matthewyjiang/rho/commit/170a578edd6b4eb96361775c173f73f9dfebc0d8))
* **tools:** keep the end and exit code of long command output ([#2953](https://github.com/matthewyjiang/rho/issues/2953)) ([08edcc1](https://github.com/matthewyjiang/rho/commit/08edcc1d86fb0feb307835bf4fc42d8ef55eb4cf))
* **tools:** keep uploads and fetched repositories inside their folders ([#3000](https://github.com/matthewyjiang/rho/issues/3000)) ([f4b742c](https://github.com/matthewyjiang/rho/commit/f4b742ca587aab28916592513460ac5ddda81800))
* **tools:** refuse network paths outside the workspace in file tools ([#2986](https://github.com/matthewyjiang/rho/issues/2986)) ([5983d79](https://github.com/matthewyjiang/rho/commit/5983d7919accfceebab6684fc56ce061ec2b8184))
* **tui:** keep taking keys when the daemon dies as a message is sent ([#3053](https://github.com/matthewyjiang/rho/issues/3053)) ([6e7b4dc](https://github.com/matthewyjiang/rho/commit/6e7b4dc671ce8cb86981028bcec9e97c09bff690))
* **tui:** leave a config row that changed unselected ([#2993](https://github.com/matthewyjiang/rho/issues/2993)) ([2f41c74](https://github.com/matthewyjiang/rho/commit/2f41c74ae53ec18a79d5cd5adeeee91ce1dd5964))
* **tui:** say why sync can't be read, and keep a row selected ([#2954](https://github.com/matthewyjiang/rho/issues/2954)) ([13d3cc2](https://github.com/matthewyjiang/rho/commit/13d3cc2f5ec839557b6fd12c9af1a05e609f1d45))
* **web:** don't create a cloned repository's links on Windows ([#3007](https://github.com/matthewyjiang/rho/issues/3007)) ([4fe2234](https://github.com/matthewyjiang/rho/commit/4fe223434ac397dfe41646a3e364037f1e3b5e24))
* **windows:** keep rho's state files readable while they are replaced ([#3024](https://github.com/matthewyjiang/rho/issues/3024)) ([d30023a](https://github.com/matthewyjiang/rho/commit/d30023af7ae0a336f2654c875a08e88a53db2d57))
* **worktree:** keep a folder any session worked in lately from unasked cleanup ([#2978](https://github.com/matthewyjiang/rho/issues/2978)) ([b517a3c](https://github.com/matthewyjiang/rho/commit/b517a3cb671dc87a222bfa61b856992991b43d97))
* **worktree:** keep commits on no branch from unasked cleanup ([#3012](https://github.com/matthewyjiang/rho/issues/3012)) ([a0f92b2](https://github.com/matthewyjiang/rho/commit/a0f92b2b7be57ac95fd9a4f8bf4856d65755c5bd))
* **worktree:** keep what a half-added checkout may hold ([#3030](https://github.com/matthewyjiang/rho/issues/3030)) ([07b78a5](https://github.com/matthewyjiang/rho/commit/07b78a53bbd26342596a68da682895b097a7f98d))
* **worktree:** start from the remote's commit when another fetch wins the ref ([#2999](https://github.com/matthewyjiang/rho/issues/2999)) ([1ad6476](https://github.com/matthewyjiang/rho/commit/1ad6476127e77593dbd415132a86abcc4366edfa))


### Performance Improvements

* **browser:** return on a page that keeps loading once it can be read ([#2970](https://github.com/matthewyjiang/rho/issues/2970)) ([30d02f3](https://github.com/matthewyjiang/rho/commit/30d02f31b8a31d3397067ce7ba8259325a506cc6))
* **search:** upgrade a version 7 search index in place ([#3002](https://github.com/matthewyjiang/rho/issues/3002)) ([8c2144b](https://github.com/matthewyjiang/rho/commit/8c2144b65c1360cb8c5e4dbd59c0f0367ab4d834))
* **sessions:** make a search's refresh cost what changed ([#2931](https://github.com/matthewyjiang/rho/issues/2931)) ([c26909b](https://github.com/matthewyjiang/rho/commit/c26909b073429598ef295878a3f529ca53f62fff))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 3.21.0 to 3.22.0
    * rho-a2ui bumped from 0.2.0 to 0.3.0

## [3.34.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.33.0...rho-coding-agent-v3.34.0) (2026-12-25)


### Features

* **agents:** compact quiet leads before their prompt cache runs out ([#2908](https://github.com/matthewyjiang/rho/issues/2908)) ([54f648b](https://github.com/matthewyjiang/rho/commit/54f648b9f4cf176241ad2f0e5d545b63b6cdd174))
* **browser:** read and act by ref in a page's frames ([#2899](https://github.com/matthewyjiang/rho/issues/2899)) ([ea0a238](https://github.com/matthewyjiang/rho/commit/ea0a2381bd29fa52e11b11a2411b55a4fca0dbfc))
* **compaction:** choose when to compact from the model's context window ([#2918](https://github.com/matthewyjiang/rho/issues/2918)) ([14b7324](https://github.com/matthewyjiang/rho/commit/14b7324188d837290f8c01d2259b9b254230e04f))
* **daemon:** listen on the network itself, from a private record ([#2893](https://github.com/matthewyjiang/rho/issues/2893)) ([2005fa5](https://github.com/matthewyjiang/rho/commit/2005fa5592a0aa86e2e6f266f283650ca38ddab0))
* **daemon:** name every session job's agent, engine and title ([#2816](https://github.com/matthewyjiang/rho/issues/2816)) ([b37b710](https://github.com/matthewyjiang/rho/commit/b37b7105fb9237f5b2f737ccd5754a2b37050e0c))
* **daemon:** suggest the next message ([#2916](https://github.com/matthewyjiang/rho/issues/2916)) ([a667257](https://github.com/matthewyjiang/rho/commit/a667257728d37906dd15780085548c2f9d6d855c))
* **lead:** keep a small brief in BRIEF.md ([#2938](https://github.com/matthewyjiang/rho/issues/2938)) ([b3c6bc3](https://github.com/matthewyjiang/rho/commit/b3c6bc3ef9a54c1fca08bb42c8a0725228eae1b4))
* **tui:** choose settings for new child sessions during a turn ([#2756](https://github.com/matthewyjiang/rho/issues/2756)) ([67e62b1](https://github.com/matthewyjiang/rho/commit/67e62b138645a93d10e174b8e3afd8538a9280ed))
* **tui:** make A2UI forms easier to read and navigate ([#2866](https://github.com/matthewyjiang/rho/issues/2866)) ([32e8503](https://github.com/matthewyjiang/rho/commit/32e8503f58ffc7b8c29ee2684c802a5122e682ed))
* **tui:** open /pr on a list when a session has many pull requests ([#2935](https://github.com/matthewyjiang/rho/issues/2935)) ([7236051](https://github.com/matthewyjiang/rho/commit/72360513b39c88e5e47842966ca0524a8c994e38))
* **tui:** show how a turn ended only when it was cut short ([#2936](https://github.com/matthewyjiang/rho/issues/2936)) ([01bade4](https://github.com/matthewyjiang/rho/commit/01bade477de0a3c3103001f1fc9161bb558cebfa))
* **tui:** show the pull requests of the repositories a folder holds ([#2898](https://github.com/matthewyjiang/rho/issues/2898)) ([e38754f](https://github.com/matthewyjiang/rho/commit/e38754fda016e8ac6a0debaa1520f4d0c255ab24))
* **tui:** show the suggested next message in the empty message box ([#2928](https://github.com/matthewyjiang/rho/issues/2928)) ([99e06f6](https://github.com/matthewyjiang/rho/commit/99e06f6535c3ca3fda3d27cbfb4cac35476951a8))
* **tui:** trust projects' hooks from /hooks and /config ([#2901](https://github.com/matthewyjiang/rho/issues/2901)) ([8560c0f](https://github.com/matthewyjiang/rho/commit/8560c0f60856522dbebb2f13b8be2b90e464b6e6))
* **worktree:** clean up, delete and bring back a folder of worktrees as one ([#2861](https://github.com/matthewyjiang/rho/issues/2861)) ([f47f106](https://github.com/matthewyjiang/rho/commit/f47f106d0c647a6792abbf34b15655d8a7150b90))


### Bug Fixes

* **auth:** name the place of a damaged sign-in instead of the parser's message ([#2926](https://github.com/matthewyjiang/rho/issues/2926)) ([011c2b3](https://github.com/matthewyjiang/rho/commit/011c2b3388c10f2c03c391b511d5c4f304ef6da0))
* **codemode:** tell the model which tool names a script takes ([#2927](https://github.com/matthewyjiang/rho/issues/2927)) ([733abb4](https://github.com/matthewyjiang/rho/commit/733abb4bdd8b650d565dde9cc561e0a1994d6a1c))
* **daemon:** keep a session's saves from holding up an async worker ([#2830](https://github.com/matthewyjiang/rho/issues/2830)) ([902bd04](https://github.com/matthewyjiang/rho/commit/902bd04f367b2be7886fe14f70f6059669d4dc0c))
* **daemon:** leave no job behind when a session is only looked at ([#2813](https://github.com/matthewyjiang/rho/issues/2813)) ([3ee05bb](https://github.com/matthewyjiang/rho/commit/3ee05bbc99278dd8e653298cfcabe34327aae57b))
* **daemon:** reopen a session another session prompts with the setup it had ([#2914](https://github.com/matthewyjiang/rho/issues/2914)) ([ffa77fd](https://github.com/matthewyjiang/rho/commit/ffa77fd38e6aaca3736d0a48311f6f6de214fbc0))
* **daemon:** restart while a client waits on a session ([#2904](https://github.com/matthewyjiang/rho/issues/2904)) ([7eb7748](https://github.com/matthewyjiang/rho/commit/7eb774852600580dbd3367ac8203cc99f7e81fdd))
* **daemon:** stop waiting minutes for a slow read at a restart ([#2806](https://github.com/matthewyjiang/rho/issues/2806)) ([54f97d0](https://github.com/matthewyjiang/rho/commit/54f97d0478fe15fa13b825658986cfb9ed5f8774))
* **pull-requests:** name the repositories the daemon knows when a folder's search is cut short ([#2933](https://github.com/matthewyjiang/rho/issues/2933)) ([75142e4](https://github.com/matthewyjiang/rho/commit/75142e435c87dccca43cf9bef3e99d2db5f4e477))
* **sessions:** count rho attach and editors as having seen a session ([#2890](https://github.com/matthewyjiang/rho/issues/2890)) ([ed27776](https://github.com/matthewyjiang/rho/commit/ed27776a65d2658881086ca82376154e108c8394))
* **tui:** load a reply's pictures only from this machine ([#2948](https://github.com/matthewyjiang/rho/issues/2948)) ([877c21c](https://github.com/matthewyjiang/rho/commit/877c21c3c0273947b1cd13db51aaee5b68cdbaca))
* **tui:** remove the cache_miss_notices setting, which did nothing ([#2925](https://github.com/matthewyjiang/rho/issues/2925)) ([13cf5d1](https://github.com/matthewyjiang/rho/commit/13cf5d1a288759400fe3564fac4077f72590e28c))
* **tui:** say a search's count once and drop running-only lines from stopped cards ([#2889](https://github.com/matthewyjiang/rho/issues/2889)) ([e52958a](https://github.com/matthewyjiang/rho/commit/e52958a46de70067df134b5e2610962c38d36734))
* **tui:** share only the permission mode the row showed ([#2945](https://github.com/matthewyjiang/rho/issues/2945)) ([dc5c48d](https://github.com/matthewyjiang/rho/commit/dc5c48d314e082e84ded895919a63098670cee72))


### Performance Improvements

* **daemon:** read a saved session once to show it ([#2913](https://github.com/matthewyjiang/rho/issues/2913)) ([905dc02](https://github.com/matthewyjiang/rho/commit/905dc0270e1d9da3fcf9db8138085178f11988e2))
* **session:** share repeated content in sessions opened from disk ([#2912](https://github.com/matthewyjiang/rho/issues/2912)) ([9dc54ee](https://github.com/matthewyjiang/rho/commit/9dc54ee48d39895093a5fd12f73bccefc16688cc))
* **tui:** show a long session at once and lay out older rows after ([#2897](https://github.com/matthewyjiang/rho/issues/2897)) ([7a8d0f4](https://github.com/matthewyjiang/rho/commit/7a8d0f41ca1e15cac5b1092d72a51a3b4abc6af4))
* **usage:** read only new ledger rows for a session's cost ([#2900](https://github.com/matthewyjiang/rho/issues/2900)) ([cfcd4e5](https://github.com/matthewyjiang/rho/commit/cfcd4e5dad18f16aa54da91e99d97d207f9fb63e))
* **usage:** sort routes, not the ledger, for usage reports ([#2911](https://github.com/matthewyjiang/rho/issues/2911)) ([252ae81](https://github.com/matthewyjiang/rho/commit/252ae814b86cc3ff29cf511d6fa32fdaeb87e5ab))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 3.20.0 to 3.21.0

## [3.33.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.32.0...rho-coding-agent-v3.33.0) (2026-12-24)


### Features

* **agents:** tell a pr-worker what wakes it and that done needs its own validation ([#2797](https://github.com/matthewyjiang/rho/issues/2797)) ([e8739a4](https://github.com/matthewyjiang/rho/commit/e8739a4c285b7292ac0a0e892ecdcab1cc0e3f19))
* **browser:** always show the live view where a page came to rest ([#2817](https://github.com/matthewyjiang/rho/issues/2817)) ([b0c482f](https://github.com/matthewyjiang/rho/commit/b0c482f8c110806c9ccdc24cd7ba3b47fc0a888a))
* **browser:** ask the policy about the frame that gets a click or a key ([#2869](https://github.com/matthewyjiang/rho/issues/2869)) ([a6601d2](https://github.com/matthewyjiang/rho/commit/a6601d275c6d2cadd91cf0b3110127daa815d2a8))
* **browser:** keep free space while downloads run ([#2824](https://github.com/matthewyjiang/rho/issues/2824)) ([8abd9b4](https://github.com/matthewyjiang/rho/commit/8abd9b43349b8ed2cbf8b859e8bb39d23eacc9d9))
* **codemode:** keep the surfaces a script shows ([#2804](https://github.com/matthewyjiang/rho/issues/2804)) ([35da279](https://github.com/matthewyjiang/rho/commit/35da2795a3df5e9f9ec8172eb231ef3d240daa3e))
* **daemon:** compact a quiet session before its prompt cache runs out ([#2854](https://github.com/matthewyjiang/rho/issues/2854)) ([c217041](https://github.com/matthewyjiang/rho/commit/c217041ad9e4add9a92ae0ef2d6b074da3d3489c))
* **daemon:** limit connections that have not signed in ([#2864](https://github.com/matthewyjiang/rho/issues/2864)) ([d0c21c0](https://github.com/matthewyjiang/rho/commit/d0c21c0d632d6eaa77de7a91ccc57fe2b5ac0109))
* **daemon:** open a closed session for news with no client connected ([#2814](https://github.com/matthewyjiang/rho/issues/2814)) ([1a95dea](https://github.com/matthewyjiang/rho/commit/1a95deabf19b14bf4bc3829fc8a65da11ccfe0ed))
* **daemon:** tell how each saved turn ended after a reopen ([#2867](https://github.com/matthewyjiang/rho/issues/2867)) ([7d2767b](https://github.com/matthewyjiang/rho/commit/7d2767b6a459020847fa63afacd20f8747dbd3ee))
* **forge:** let adapters find a checkout's pull request by its commit ([#2788](https://github.com/matthewyjiang/rho/issues/2788)) ([c857ec2](https://github.com/matthewyjiang/rho/commit/c857ec207972cf19ac44b59e186957dcc125c910))
* **forge:** let one pull request span several repositories ([#2785](https://github.com/matthewyjiang/rho/issues/2785)) ([1b52edb](https://github.com/matthewyjiang/rho/commit/1b52edb08877c2d3560589a8703a49f64c3f6d00))
* **hooks:** let a Rho setting decide whether projects' hooks run ([#2872](https://github.com/matthewyjiang/rho/issues/2872)) ([1454e3f](https://github.com/matthewyjiang/rho/commit/1454e3f1b85238bf23ba491773f0ae095b0f69c4))
* **lead:** condense the brief rarely and keep an archive ([#2812](https://github.com/matthewyjiang/rho/issues/2812)) ([5cab35f](https://github.com/matthewyjiang/rho/commit/5cab35f80ff5d26e59227be313475db7f5e02409))
* **lead:** keep what needs the user on a board ([#2674](https://github.com/matthewyjiang/rho/issues/2674)) ([91d38e8](https://github.com/matthewyjiang/rho/commit/91d38e81a391edbd5c211ec03939a60c59bb5f92))
* **machines:** sync settings from the command line ([#2766](https://github.com/matthewyjiang/rho/issues/2766)) ([1b255ee](https://github.com/matthewyjiang/rho/commit/1b255eef36badb2dfb21092db0c018259a597960))
* **mesh:** pass shared settings on between linked machines ([#2744](https://github.com/matthewyjiang/rho/issues/2744)) ([4ff277c](https://github.com/matthewyjiang/rho/commit/4ff277cea2309a8810ba2a3146b25575ac9b2f10))
* **providers:** let a custom host take its credential from a command ([#2792](https://github.com/matthewyjiang/rho/issues/2792)) ([f080f2b](https://github.com/matthewyjiang/rho/commit/f080f2b4c77db5da6d2b009f9dbbf30ca13e67f3))
* **pull-requests:** follow the repositories a session folder holds ([#2783](https://github.com/matthewyjiang/rho/issues/2783)) ([4661e76](https://github.com/matthewyjiang/rho/commit/4661e767b1769565fb687aca4b3ca1e322d28cb4))
* **session:** move compacted sessions to their agent's current instructions ([#2820](https://github.com/matthewyjiang/rho/issues/2820)) ([b421705](https://github.com/matthewyjiang/rho/commit/b4217052d3eacf2ea0c1dcff2608e4c5449768eb))
* **sessions:** apply child settings to the next start across the session tree ([#2727](https://github.com/matthewyjiang/rho/issues/2727)) ([8e7d924](https://github.com/matthewyjiang/rho/commit/8e7d924c961b1ae174fa64b854efc0fa655d5dd8))
* **settings:** preserve local edits when sharing settings across machines ([#2743](https://github.com/matthewyjiang/rho/issues/2743)) ([6ebe532](https://github.com/matthewyjiang/rho/commit/6ebe532aab11b805a74fff91beb37aa4e5f8d36a))
* **triggers:** run a prompt on a schedule or when a check prints something new ([#2846](https://github.com/matthewyjiang/rho/issues/2846)) ([be8ccce](https://github.com/matthewyjiang/rho/commit/be8cccefa90979c2512a6851cab5665743d2e496))
* **tui:** add a pull request view to read, merge and comment from ([#2769](https://github.com/matthewyjiang/rho/issues/2769)) ([b8ede14](https://github.com/matthewyjiang/rho/commit/b8ede14e3e41bf357b00daa6aba4b11452e20d28))
* **tui:** leave a session while its turn runs and keep unsent text ([#2776](https://github.com/matthewyjiang/rho/issues/2776)) ([401eed5](https://github.com/matthewyjiang/rho/commit/401eed57f3bb20eb74af56dd536c2bf58e14fd01))
* **tui:** link machines and change their access from /machines ([#2844](https://github.com/matthewyjiang/rho/issues/2844)) ([69eae36](https://github.com/matthewyjiang/rho/commit/69eae36b3b73e21e20152b121dcb29c7aefbed46))
* **tui:** list every session with its state on Ctrl+T ([#2780](https://github.com/matthewyjiang/rho/issues/2780)) ([2c9bfba](https://github.com/matthewyjiang/rho/commit/2c9bfba4dd111104ebd7e69d989e18bb95b1b29c))
* **tui:** list the pull requests of every session a session started ([#2885](https://github.com/matthewyjiang/rho/issues/2885)) ([7545a8a](https://github.com/matthewyjiang/rho/commit/7545a8ae105d7a2dd929435d856c92c35db0b2b1))
* **tui:** move through messages and cards from the keyboard ([#2767](https://github.com/matthewyjiang/rho/issues/2767)) ([5ba3f00](https://github.com/matthewyjiang/rho/commit/5ba3f00275515547f0e5548d8b32c59e976587cf))
* **tui:** open the list of sessions from /sessions, /jobs and /resume ([#2845](https://github.com/matthewyjiang/rho/issues/2845)) ([601da0a](https://github.com/matthewyjiang/rho/commit/601da0a0a1e6a3845fae66653c11afbca2e395a8))
* **tui:** show the end of long command output and find text in folded cards ([#2865](https://github.com/matthewyjiang/rho/issues/2865)) ([dbfe0f0](https://github.com/matthewyjiang/rho/commit/dbfe0f0b67d25889788058d03fbe0b6ab8b82a6b))
* **tui:** sync settings from /config and /machines ([#2871](https://github.com/matthewyjiang/rho/issues/2871)) ([954f14f](https://github.com/matthewyjiang/rho/commit/954f14f24ecd25a618297c01d1669bafb7e3b003))
* **ui:** expand details in place and keep answers on the right item ([#2808](https://github.com/matthewyjiang/rho/issues/2808)) ([52428f0](https://github.com/matthewyjiang/rho/commit/52428f0d0f25e39c1579b60cdd7f051014996b9a))


### Bug Fixes

* **agents:** report each ready pull request without waiting for the rest ([#2795](https://github.com/matthewyjiang/rho/issues/2795)) ([ed042fb](https://github.com/matthewyjiang/rho/commit/ed042fb6685bc1a897d83c0f4f0ce773eb2d1b91))
* **codemode:** say why a silent script's calls failed ([#2840](https://github.com/matthewyjiang/rho/issues/2840)) ([6580d9e](https://github.com/matthewyjiang/rho/commit/6580d9ed42ec688f0a9a7d091319a7e305778204))
* **config:** start with a 2.x config rho cannot write, and wait for a broken one's mode ([#2826](https://github.com/matthewyjiang/rho/issues/2826)) ([7364889](https://github.com/matthewyjiang/rho/commit/73648899e0dcd2d8f497b010f171f56da6691f8d))
* **config:** use a one-minute prompt cache lifetime for the ChatGPT sign-in ([#2839](https://github.com/matthewyjiang/rho/issues/2839)) ([55427e2](https://github.com/matthewyjiang/rho/commit/55427e243333f8771c03324e195a5c160f3d79fe))
* **credentials:** keep the old credential store choice until config has it ([#2849](https://github.com/matthewyjiang/rho/issues/2849)) ([d6ebfa1](https://github.com/matthewyjiang/rho/commit/d6ebfa126601ee4736746e493f6896ead3f9c43e))
* **daemon:** find the user's systemd manager when its variables are empty or unset ([#2829](https://github.com/matthewyjiang/rho/issues/2829)) ([2c20ddc](https://github.com/matthewyjiang/rho/commit/2c20ddc5f1b1d589dd1c2a22cb2bcea97b538f6e))
* **daemon:** keep a restart in place when a request is slow and sessions are loaded ([#2782](https://github.com/matthewyjiang/rho/issues/2782)) ([c8cb7f5](https://github.com/matthewyjiang/rho/commit/c8cb7f53d81d51479c56e7d4d4f83d3dcd901265))
* **daemon:** keep accepted messages and drop refused ones when the daemon stops ([#2822](https://github.com/matthewyjiang/rho/issues/2822)) ([f0505ac](https://github.com/matthewyjiang/rho/commit/f0505ac73b8ced02a150b3235678e3a6778f29c6))
* **daemon:** keep an edit of AGENTS.md and other text files saved while rho writes them ([#2842](https://github.com/matthewyjiang/rho/issues/2842)) ([b45ebbc](https://github.com/matthewyjiang/rho/commit/b45ebbc1f5963381e21fecb202fc41b615c40932))
* **daemon:** keep an edit of the hooks saved while rho writes them ([#2856](https://github.com/matthewyjiang/rho/issues/2856)) ([ba8121a](https://github.com/matthewyjiang/rho/commit/ba8121a573c0f14b834d005b3f12d0615f0d479b))
* **daemon:** keep running when the unit of a client without XDG_RUNTIME_DIR stops ([#2770](https://github.com/matthewyjiang/rho/issues/2770)) ([68a06a1](https://github.com/matthewyjiang/rho/commit/68a06a127d13a7174f75d5366e30cc95de2e1fba))
* **daemon:** start the daemon without the client's terminal ([#2851](https://github.com/matthewyjiang/rho/issues/2851)) ([cf6e858](https://github.com/matthewyjiang/rho/commit/cf6e8580106058c1a39b079d661e4a38a1a98dc0))
* **daemon:** tell clients how long a retry really waits ([#2838](https://github.com/matthewyjiang/rho/issues/2838)) ([853f1de](https://github.com/matthewyjiang/rho/commit/853f1de22f3b531584a50bdd7f744694ecc33f1d))
* **forge:** keep a hanging adapter from holding up the pull request list ([#2858](https://github.com/matthewyjiang/rho/issues/2858)) ([c4be72a](https://github.com/matthewyjiang/rho/commit/c4be72a6acdc71bf02d0593b51822562555f98c7))
* **machines:** name machines whose rho can't sync, and don't wait for them ([#2886](https://github.com/matthewyjiang/rho/issues/2886)) ([46748bd](https://github.com/matthewyjiang/rho/commit/46748bd6bf99124463c51087635581e87805dcf3))
* **machines:** say that a restore may bring Bypass back ([#2895](https://github.com/matthewyjiang/rho/issues/2895)) ([050971e](https://github.com/matthewyjiang/rho/commit/050971eda444549b2f122e230746805181a31b1d))
* **providers:** say when a content filter stopped the answer ([#2841](https://github.com/matthewyjiang/rho/issues/2841)) ([d5be836](https://github.com/matthewyjiang/rho/commit/d5be8367d246e6c7ccd56a5e31e8b98dfc21e1cc))
* **sdk:** keep a steer the model took when its response fails ([#2837](https://github.com/matthewyjiang/rho/issues/2837)) ([50da5c5](https://github.com/matthewyjiang/rho/commit/50da5c50d6a5d260d06daeec3eca399d4abcf53b))
* **sessions:** limit linked starts to the chosen child permission mode ([#2760](https://github.com/matthewyjiang/rho/issues/2760)) ([d16bd43](https://github.com/matthewyjiang/rho/commit/d16bd435eaa544f0d80dda09ab3942d8ba0fdeac))
* **sessions:** show a steer after the tool card a cancel interrupts ([#2850](https://github.com/matthewyjiang/rho/issues/2850)) ([2d9332e](https://github.com/matthewyjiang/rho/commit/2d9332e9fd86d25e8404400dcccd6710bc9e870d))
* **settings:** let a signed-in machine follow a shared model to another provider ([#2857](https://github.com/matthewyjiang/rho/issues/2857)) ([2340357](https://github.com/matthewyjiang/rho/commit/23403574ea3e3ed89763065586402c791180595d))
* **tui:** ask before a value kept here is shared with its group ([#2887](https://github.com/matthewyjiang/rho/issues/2887)) ([d0dfc75](https://github.com/matthewyjiang/rho/commit/d0dfc757b6270b7b2447f8073985936dddf4b828))
* **tui:** clear up five small terminal leftovers ([#2859](https://github.com/matthewyjiang/rho/issues/2859)) ([049788d](https://github.com/matthewyjiang/rho/commit/049788df147fe4cbf11a651e384736afc82e40e0))
* **tui:** give every item of a column the same button block ([#2860](https://github.com/matthewyjiang/rho/issues/2860)) ([a64a8f4](https://github.com/matthewyjiang/rho/commit/a64a8f47818a5930a59b387591fb4167a716f43f))
* **tui:** go on with an open session once a stopped daemon runs again ([#2745](https://github.com/matthewyjiang/rho/issues/2745)) ([ae76431](https://github.com/matthewyjiang/rho/commit/ae76431776e27bdbaeca5f724b7161032c42ee2a))
* **tui:** keep a change elsewhere from putting Enter on Bypass ([#2906](https://github.com/matthewyjiang/rho/issues/2906)) ([2f7e739](https://github.com/matthewyjiang/rho/commit/2f7e739c9687ea0ad108669ed6d464237a850e5e))
* **tui:** keep unsent text when the drafts file fails for a moment ([#2863](https://github.com/matthewyjiang/rho/issues/2863)) ([464241e](https://github.com/matthewyjiang/rho/commit/464241e23445a95c8d3fae88eb14cc43935263a7))
* **tui:** make tool cards say what happened ([#2728](https://github.com/matthewyjiang/rho/issues/2728)) ([f67fcc9](https://github.com/matthewyjiang/rho/commit/f67fcc93166116cef31a43f595b9b5da3f828827))
* **tui:** say what a session on another runtime can't do ([#2729](https://github.com/matthewyjiang/rho/issues/2729)) ([2857fc6](https://github.com/matthewyjiang/rho/commit/2857fc653df3f96c6d794c7d03c86542c351d518))
* **tui:** send the next message after an answer and an abort ([#2855](https://github.com/matthewyjiang/rho/issues/2855)) ([fc6c564](https://github.com/matthewyjiang/rho/commit/fc6c564ee4018626938401566886498346cd0620))
* **tui:** show the right lines and files in edit cards ([#2833](https://github.com/matthewyjiang/rho/issues/2833)) ([3bf8679](https://github.com/matthewyjiang/rho/commit/3bf86791acf4a330a2a9d8bcd568c4bd21c36820))
* **tui:** skip a saved draft that does not read and keep the others ([#2868](https://github.com/matthewyjiang/rho/issues/2868)) ([7c89147](https://github.com/matthewyjiang/rho/commit/7c891476611dfae3a55b17be39e20869cbc8736f))


### Performance Improvements

* **a2ui:** compile a catalog's schemas once for all its clones ([#2862](https://github.com/matthewyjiang/rho/issues/2862)) ([e2b69c5](https://github.com/matthewyjiang/rho/commit/e2b69c5eb66b53633b2ff13f9069fc2766354669))
* **process:** start children without forking a host that has no terminal ([#2796](https://github.com/matthewyjiang/rho/issues/2796)) ([3676372](https://github.com/matthewyjiang/rho/commit/367637242ae8fec0987d21634b7e394414bf2669))
* **sessions:** look a session up by id through an index ([#2801](https://github.com/matthewyjiang/rho/issues/2801)) ([c8d2086](https://github.com/matthewyjiang/rho/commit/c8d2086b1a4d4bf288ae09d456254b440f68da2e))
* **tools:** start rtk and process tool children without forking ([#2836](https://github.com/matthewyjiang/rho/issues/2836)) ([e23dd21](https://github.com/matthewyjiang/rho/commit/e23dd219ce65f9317b274639b3153ce03ae332d7))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.10.0 to 6.10.1
    * rho-providers bumped from 3.19.0 to 3.20.0

## [3.32.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.31.1...rho-coding-agent-v3.32.0) (2026-12-24)


### Features

* **agents:** run Kiro as a preview runtime ([#2641](https://github.com/matthewyjiang/rho/issues/2641)) ([d6285f7](https://github.com/matthewyjiang/rho/commit/d6285f704ec7ceb2c30b1cec997b932ce33b7a4e))
* **browser:** let agents download files into a private session directory ([#2754](https://github.com/matthewyjiang/rho/issues/2754)) ([c7121f7](https://github.com/matthewyjiang/rho/commit/c7121f729aaf589d93ae3b5c879be644f7c19baf))
* **browser:** show agents why a page failed to load ([#2741](https://github.com/matthewyjiang/rho/issues/2741)) ([ef04d52](https://github.com/matthewyjiang/rho/commit/ef04d5214d777abd5e42b73b9295f7daa350f120))
* **daemon:** list a session's turns while it works ([#2706](https://github.com/matthewyjiang/rho/issues/2706)) ([88c68db](https://github.com/matthewyjiang/rho/commit/88c68dba57e9eacef052f9d4d0db7730fb534132))
* **daemon:** list the turns of a session that is not loaded ([#2800](https://github.com/matthewyjiang/rho/issues/2800)) ([71c2f22](https://github.com/matthewyjiang/rho/commit/71c2f221efb0f47b0fa527a21fcc23e5a4f4f437))
* **daemon:** say in the pull request list what conflicts and what is ready to merge ([#2807](https://github.com/matthewyjiang/rho/issues/2807)) ([5d56f55](https://github.com/matthewyjiang/rho/commit/5d56f5518ed162f3ed829ee07df3dd20f9b834c7))
* **mesh:** let a machine vouch for an app on its own socket ([#2708](https://github.com/matthewyjiang/rho/issues/2708)) ([d1a1811](https://github.com/matthewyjiang/rho/commit/d1a1811492a41677d116cf264185b29f2cb60269))
* **protocol:** write a file's text on the daemon's machine ([#2705](https://github.com/matthewyjiang/rho/issues/2705)) ([b21fe29](https://github.com/matthewyjiang/rho/commit/b21fe2929690747cfe0878694449757acd3d1ce7))
* **sdk:** report a compaction's whole context so the meter reads right ([#2737](https://github.com/matthewyjiang/rho/issues/2737)) ([2780cd5](https://github.com/matthewyjiang/rho/commit/2780cd542b3b930ee87679f0739998d9a1435041))
* **session:** keep diffs and script call counts for resumed sessions ([#2764](https://github.com/matthewyjiang/rho/issues/2764)) ([ab52783](https://github.com/matthewyjiang/rho/commit/ab52783d238ceb85097bd806284d70781c3c4168))
* **tools:** refuse to overwrite a file that changed since the agent read it ([#2779](https://github.com/matthewyjiang/rho/issues/2779)) ([57d5b5a](https://github.com/matthewyjiang/rho/commit/57d5b5ab282b41c6624d9f035a45f0549524f3ea))
* **tui:** center A2UI surfaces in the transcript ([#2707](https://github.com/matthewyjiang/rho/issues/2707)) ([75d9b6c](https://github.com/matthewyjiang/rho/commit/75d9b6c8b82f0fba96444fa56882a3d7a7094ccb))
* **tui:** list, read and stop background work from the keyboard ([#2763](https://github.com/matthewyjiang/rho/issues/2763)) ([430f648](https://github.com/matthewyjiang/rho/commit/430f648ddea07ae8dbcb3107d94594694a1a4ffd))
* **tui:** read a whole plan and step out of questions ([#2762](https://github.com/matthewyjiang/rho/issues/2762)) ([f1ed1e5](https://github.com/matthewyjiang/rho/commit/f1ed1e5a4733d7bfb44ae5e1f11b32b63a7649f9))
* **tui:** say how a turn ended and when a retry comes ([#2765](https://github.com/matthewyjiang/rho/issues/2765)) ([90a0a67](https://github.com/matthewyjiang/rho/commit/90a0a673786a919074efbf0ffa79643ccf11f410))
* **tui:** tell when another session needs you, failed or finished ([#2772](https://github.com/matthewyjiang/rho/issues/2772)) ([acd966c](https://github.com/matthewyjiang/rho/commit/acd966c52dbef676b0c81fa1d01dff5b78e4ebf5))


### Bug Fixes

* **bridge:** never list a paired device without the client id it sent ([#2794](https://github.com/matthewyjiang/rho/issues/2794)) ([636e5b0](https://github.com/matthewyjiang/rho/commit/636e5b0f7d3526a0e5c31ab3dde63390ebdb0acd))
* **browser:** keep a request's kind when network capture restarts ([#2803](https://github.com/matthewyjiang/rho/issues/2803)) ([97ded64](https://github.com/matthewyjiang/rho/commit/97ded64b68f8af976aae906ce6e3b626e78a0b0a))
* **codemode:** keep scripts running past a failed call and keep their images ([#2736](https://github.com/matthewyjiang/rho/issues/2736)) ([6d7a587](https://github.com/matthewyjiang/rho/commit/6d7a5874296176a89da74f612f70b802d3374fbd))
* **config:** keep and notice edits made while rho runs ([#2784](https://github.com/matthewyjiang/rho/issues/2784)) ([e5378fd](https://github.com/matthewyjiang/rho/commit/e5378fd82cb9afffc719001e1f9a2c6415637f43))
* **config:** wait for a permission mode a starting rho may not see yet ([#2805](https://github.com/matthewyjiang/rho/issues/2805)) ([c6e158b](https://github.com/matthewyjiang/rho/commit/c6e158b2964dc953c9044d97a5b0b64f15f67a32))
* **daemon:** a report to a starter is no longer replaced by a later message ([#2759](https://github.com/matthewyjiang/rho/issues/2759)) ([c2a2ece](https://github.com/matthewyjiang/rho/commit/c2a2ece7b9db5c83863e5e84ade9ee080f62a556))
* **daemon:** leave auto out of rho's listed modes without a classifier ([#2747](https://github.com/matthewyjiang/rho/issues/2747)) ([1e0bbc0](https://github.com/matthewyjiang/rho/commit/1e0bbc00ed7c6c50b7704e1d5983a09f22f2305d))
* **daemon:** listen before waiting for a config being saved ([#2810](https://github.com/matthewyjiang/rho/issues/2810)) ([e9d56ec](https://github.com/matthewyjiang/rho/commit/e9d56ec5d4cf9bbd6e51223804de2caa6a90ae2f))
* **daemon:** show surfaces created before the part of a session a client loads ([#2799](https://github.com/matthewyjiang/rho/issues/2799)) ([7c755b0](https://github.com/matthewyjiang/rho/commit/7c755b02b8fe35ca3a5859d5dd400fc22259dbc0))
* **machines:** find rho over ssh and explain which links --all checks ([#2749](https://github.com/matthewyjiang/rho/issues/2749)) ([2d21120](https://github.com/matthewyjiang/rho/commit/2d21120bd9fe4741799bd5ba10c79e023d54c0b0))
* **tui:** keep the end of a long field in view in /jobs ([#2798](https://github.com/matthewyjiang/rho/issues/2798)) ([8f80b7c](https://github.com/matthewyjiang/rho/commit/8f80b7c5fa8eccb787b712e4bf95f6664b804d4c))
* **tui:** keep typed text out of requests and unknown commands ([#2730](https://github.com/matthewyjiang/rho/issues/2730)) ([501b10a](https://github.com/matthewyjiang/rho/commit/501b10a67340f939428979647d9bf3ff0ff09c97))
* **tui:** make /config and /theme do what they say ([#2740](https://github.com/matthewyjiang/rho/issues/2740)) ([4845e90](https://github.com/matthewyjiang/rho/commit/4845e9075db2d55f348ae38cb60ae19bfefaf23f))
* **tui:** make /tree and /rewind readable ([#2725](https://github.com/matthewyjiang/rho/issues/2725)) ([2df1bbb](https://github.com/matthewyjiang/rho/commit/2df1bbb20ff049336c21a1acda2a91a0c2dad3b3))
* **tui:** return to the provider list when a sign-in fails in setup ([#2738](https://github.com/matthewyjiang/rho/issues/2738)) ([1982d9c](https://github.com/matthewyjiang/rho/commit/1982d9c9b23bcfa8e33112e0580639f1fc9c6d4c))
* **tui:** say how a turn ended, name the session, and mark it seen ([#2721](https://github.com/matthewyjiang/rho/issues/2721)) ([1be8c14](https://github.com/matthewyjiang/rho/commit/1be8c1402b6ba934145611cb2418e10e863c2f24)), refs [#2712](https://github.com/matthewyjiang/rho/issues/2712)
* **tui:** show agents and turns that wait as waiting ([#2722](https://github.com/matthewyjiang/rho/issues/2722)) ([1b8412d](https://github.com/matthewyjiang/rho/commit/1b8412d74bc204a6bfb8dfbeaad42636f60c8b5a))
* **tui:** show failed hooks and skipped agent files where they are listed ([#2735](https://github.com/matthewyjiang/rho/issues/2735)) ([4fb806f](https://github.com/matthewyjiang/rho/commit/4fb806fb5c5af27570b4c45fe4b5304cb738c234))
* **tui:** show failed jobs, a stopped daemon and a refused start in /jobs ([#2720](https://github.com/matthewyjiang/rho/issues/2720)) ([995e21a](https://github.com/matthewyjiang/rho/commit/995e21abbf90b0c9949f6036100440fe1259aaba))
* **tui:** show the daemon's pull request on the status line ([#2726](https://github.com/matthewyjiang/rho/issues/2726)) ([e7baafc](https://github.com/matthewyjiang/rho/commit/e7baafcdbaa0649bfa5abb5cf38eb0da02fd5158))
* **update:** find the newest release without GitHub's limited API ([#2771](https://github.com/matthewyjiang/rho/issues/2771)) ([ad26427](https://github.com/matthewyjiang/rho/commit/ad26427910e6d0e30c584652494e679344792384))
* **worktrees:** compare files with hidden edits by content ([#2757](https://github.com/matthewyjiang/rho/issues/2757)) ([9aae000](https://github.com/matthewyjiang/rho/commit/9aae0004fec6c519e443c217a40c6d151387943d))


### Performance Improvements

* **browser:** merge wheel events so fast scrolling keeps up ([#2768](https://github.com/matthewyjiang/rho/issues/2768)) ([a96ef4b](https://github.com/matthewyjiang/rho/commit/a96ef4bdcbd06cb15213698976eaa15a594493b5))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 3.18.2 to 3.19.0

## [3.31.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.31.0...rho-coding-agent-v3.31.1) (2026-12-23)


### Bug Fixes

* **config:** wait for a config.toml save to finish before using it ([#2755](https://github.com/matthewyjiang/rho/issues/2755)) ([384654b](https://github.com/matthewyjiang/rho/commit/384654ba1e369c822c7865d600d906e7d7ec2b22))

## [3.31.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.30.0...rho-coding-agent-v3.31.0) (2026-12-23)


### Features

* **daemon:** list skills and manage the user's own from a frontend ([#2686](https://github.com/matthewyjiang/rho/issues/2686)) ([bda41e4](https://github.com/matthewyjiang/rho/commit/bda41e417b78c6de10ec5b90b2c345ae51d42201))
* **daemon:** list, edit and delete per-model prompts from a frontend ([#2685](https://github.com/matthewyjiang/rho/issues/2685)) ([e2352fd](https://github.com/matthewyjiang/rho/commit/e2352fdfc55349189bb095344d45a7bed77c6dcd))
* **forge:** let adapters offer custom actions and resolve their own links ([#2691](https://github.com/matthewyjiang/rho/issues/2691)) ([86e868c](https://github.com/matthewyjiang/rho/commit/86e868c32d930f7e3f16bb682608a5cbd305df75))
* **worktrees:** delete kept worktrees after showing what each loses ([#2676](https://github.com/matthewyjiang/rho/issues/2676)) ([f47b0e5](https://github.com/matthewyjiang/rho/commit/f47b0e5b05e04d2abee4d6fe8d9142c6f1b6dbaf))


### Bug Fixes

* **agent:** keep concurrent agent launches from failing on the run index ([#2701](https://github.com/matthewyjiang/rho/issues/2701)) ([b04d961](https://github.com/matthewyjiang/rho/commit/b04d961575c73b320a02607dfd091a5cf40f48e0)), refs [#2670](https://github.com/matthewyjiang/rho/issues/2670)
* **antigravity:** give agy plain run paths on windows ([#2694](https://github.com/matthewyjiang/rho/issues/2694)) ([cb632c0](https://github.com/matthewyjiang/rho/commit/cb632c091ccc3f25e1196d92e5c83dd40445d7f5))
* **daemon:** open sessions on other runtimes on the model their client names ([#2678](https://github.com/matthewyjiang/rho/issues/2678)) ([fc8454e](https://github.com/matthewyjiang/rho/commit/fc8454e20f12b5e467a50b43c93457a3ad394753))
* **forge:** link only pull requests, and let no hanging adapter block a session ([#2704](https://github.com/matthewyjiang/rho/issues/2704)) ([86d025a](https://github.com/matthewyjiang/rho/commit/86d025a0581b5686a3f0ee6ef7f31aa813785e46))
* **mesh:** finish what runs on a link before two machines switch to another ([#2690](https://github.com/matthewyjiang/rho/issues/2690)) ([14b5d50](https://github.com/matthewyjiang/rho/commit/14b5d50f2f7685df9a85e24bbb426fa1f15bbbf7))
* **sdk:** retry a compaction the provider refuses ([#2697](https://github.com/matthewyjiang/rho/issues/2697)) ([75bb1fe](https://github.com/matthewyjiang/rho/commit/75bb1fe2e4ef9943625d02d76e67bb78a3bbeead))
* **sessions:** keep one spelling of the home in the session index ([#2696](https://github.com/matthewyjiang/rho/issues/2696)) ([d6c3146](https://github.com/matthewyjiang/rho/commit/d6c3146deb8d3d22b7fb8aa317c426754f2f65d3))
* **tui:** keep a paste that arrives in the same read as Esc whole ([#2699](https://github.com/matthewyjiang/rho/issues/2699)) ([663c745](https://github.com/matthewyjiang/rho/commit/663c745cd756d8936fa5cc6d1d6fdd06608ed030))
* **tui:** keep first-run setup off a resumed session with its own model ([#2679](https://github.com/matthewyjiang/rho/issues/2679)) ([680cc97](https://github.com/matthewyjiang/rho/commit/680cc9771281f72a32894ebc5f0c64720b034edf))
* **worktrees:** keep a worktree from a prune unless nothing in it is lost ([#2703](https://github.com/matthewyjiang/rho/issues/2703)) ([789330a](https://github.com/matthewyjiang/rho/commit/789330a88d564fcbbf300c1658a004c03cdc2fe1))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.9.0 to 6.9.1
    * rho-providers bumped from 3.18.1 to 3.18.2

## [3.30.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.29.0...rho-coding-agent-v3.30.0) (2026-12-23)


### Features

* **acp:** remind an agent of its instructions after it compacts ([#2634](https://github.com/matthewyjiang/rho/issues/2634)) ([1a842d2](https://github.com/matthewyjiang/rho/commit/1a842d24d4c86bb14ac22d57700b5570d7dbf29a))
* **antigravity:** keep your own MCP servers out of delegated runs ([#2684](https://github.com/matthewyjiang/rho/issues/2684)) ([f370a9e](https://github.com/matthewyjiang/rho/commit/f370a9eda9265cbae27f301d624a2b89c9fed1e0))
* **claude:** tell the sign-in on macOS and Windows too ([#2675](https://github.com/matthewyjiang/rho/issues/2675)) ([507f9d3](https://github.com/matthewyjiang/rho/commit/507f9d3da395007ce361bd8233f2e3b7cdcd60fe))
* **daemon:** leads on Claude Code can work across added directories ([#2688](https://github.com/matthewyjiang/rho/issues/2688)) ([7fed218](https://github.com/matthewyjiang/rho/commit/7fed218b4f92ed1d7f30d6638d966373f8ccd76a))
* **daemon:** say when Claude Code or Antigravity is signed out ([#2671](https://github.com/matthewyjiang/rho/issues/2671)) ([103dad7](https://github.com/matthewyjiang/rho/commit/103dad7b23a50223dc3ca07f3e635a07cb898c85))
* **daemon:** sign Claude Code and Antigravity in for a client ([#2672](https://github.com/matthewyjiang/rho/issues/2672)) ([c898028](https://github.com/matthewyjiang/rho/commit/c898028a95e60a74f698fd43ffbe24fadc681b26))
* **sessions:** let rho's agents on Claude Code report, ask and lead ([#2642](https://github.com/matthewyjiang/rho/issues/2642)) ([d3971b4](https://github.com/matthewyjiang/rho/commit/d3971b4b5e2bf5333df1f55d49e1342d168eb67e))
* **sessions:** run rho's agents, such as lead, on Claude Code ([#2631](https://github.com/matthewyjiang/rho/issues/2631)) ([1ae95bd](https://github.com/matthewyjiang/rho/commit/1ae95bd5a7824a956c10f7a2c399894142a2027b))
* **sessions:** switch on rho's agents on Claude Code ([#2645](https://github.com/matthewyjiang/rho/issues/2645)) ([bd72f86](https://github.com/matthewyjiang/rho/commit/bd72f864ebba272656ab51f68ec481772a44be79))


### Bug Fixes

* **antigravity:** list rho's MCP server in the form agy accepts ([#2680](https://github.com/matthewyjiang/rho/issues/2680)) ([d6a4090](https://github.com/matthewyjiang/rho/commit/d6a409029613d8ca2f497324f521f05002e968fc))
* **antigravity:** load rho's tools eagerly in agy sessions ([#2668](https://github.com/matthewyjiang/rho/issues/2668)) ([27304a6](https://github.com/matthewyjiang/rho/commit/27304a6d49564a98e195419a6816f6b7f09f1ca0))
* **antigravity:** refuse a run that agy keeps off rho's agent ([#2682](https://github.com/matthewyjiang/rho/issues/2682)) ([17c1117](https://github.com/matthewyjiang/rho/commit/17c1117a39881c69fbca3fd7b768c41ecb804302))
* **config:** keep file text out of settings errors ([#2663](https://github.com/matthewyjiang/rho/issues/2663)) ([236f6c2](https://github.com/matthewyjiang/rho/commit/236f6c2ba2adef285e6b122beaf40fe7bb54b14b))
* **daemon:** deliver a pairing's answer when a stop or upgrade begins ([#2664](https://github.com/matthewyjiang/rho/issues/2664)) ([a300e9d](https://github.com/matthewyjiang/rho/commit/a300e9df65319739907d8cdbb13a755b573d7bfe))
* **daemon:** keep guest links and agents' tools when out of open files ([#2653](https://github.com/matthewyjiang/rho/issues/2653)) ([24d18fa](https://github.com/matthewyjiang/rho/commit/24d18fa683a329bee66a92960cc2b18d4a81c13e))
* **daemon:** keep request handlers off the dispatcher's stack ([#2644](https://github.com/matthewyjiang/rho/issues/2644)) ([ad29551](https://github.com/matthewyjiang/rho/commit/ad29551d51cfb1e546168fff41d5ecaf275a4347))
* **daemon:** stop a read early when an adapter's forge is unreachable ([#2655](https://github.com/matthewyjiang/rho/issues/2655)) ([290130e](https://github.com/matthewyjiang/rho/commit/290130e3bc13df877ccd8c502e3bef5fab768012))
* **mesh:** keep pair --all waiting for a machine whose bridge is starting ([#2654](https://github.com/matthewyjiang/rho/issues/2654)) ([c47a636](https://github.com/matthewyjiang/rho/commit/c47a6365a154b922acc3ed6fbaf681a419c193b9))
* **prompt:** stop only the sessions of the model a broken prompt file names ([#2667](https://github.com/matthewyjiang/rho/issues/2667)) ([2203616](https://github.com/matthewyjiang/rho/commit/22036164bdaea31962410338baaadf08c9e27297))
* **tls:** open sessions on a machine without CA certificates ([#2666](https://github.com/matthewyjiang/rho/issues/2666)) ([f016cdb](https://github.com/matthewyjiang/rho/commit/f016cdb478c3aec1f5bbe46d161595229f3c40ee))
* **tui:** delete saved sessions and workflows with Delete, not d ([#2665](https://github.com/matthewyjiang/rho/issues/2665)) ([767d4a2](https://github.com/matthewyjiang/rho/commit/767d4a2b1ea4fa5e2e17b6144f8e825ee7fe7c47))
* **tui:** keep the screen when a picture can't be shown ([#2681](https://github.com/matthewyjiang/rho/issues/2681)) ([dd751c7](https://github.com/matthewyjiang/rho/commit/dd751c70f07757937bdeea688d034989209b5e69))
* **tui:** show the cache-warming counter in the status line ([#2662](https://github.com/matthewyjiang/rho/issues/2662)) ([5077103](https://github.com/matthewyjiang/rho/commit/5077103248a7dfa8277fe738318542b1b1101354))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.8.0 to 6.9.0
    * rho-providers bumped from 3.18.0 to 3.18.1

## [3.29.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.28.0...rho-coding-agent-v3.29.0) (2026-12-22)


### Features

* **agents:** raise the concurrent agent cap to 512 and let it be turned off ([#2635](https://github.com/matthewyjiang/rho/issues/2635)) ([6df99ab](https://github.com/matthewyjiang/rho/commit/6df99ab59afe6ab3db9f974c181be9528c41b33d))
* **daemon:** act on a pull request by its id alone, on GitHub Enterprise too ([#2627](https://github.com/matthewyjiang/rho/issues/2627)) ([8d28de6](https://github.com/matthewyjiang/rho/commit/8d28de6ebc46898339a84e149083d0a289cde327))
* **daemon:** connect any source control forge with a small adapter program ([#2638](https://github.com/matthewyjiang/rho/issues/2638)) ([c85b92b](https://github.com/matthewyjiang/rho/commit/c85b92bc0e95fa8e4d80781e93c54a7bbabfeb8b))
* **daemon:** read and edit global instructions and prompt templates from a frontend ([#2640](https://github.com/matthewyjiang/rho/issues/2640)) ([8e6e1be](https://github.com/matthewyjiang/rho/commit/8e6e1be0e6c06fd39162e68510f64878b49248d4))
* **sessions:** give a lead started by another session its own folder ([#2632](https://github.com/matthewyjiang/rho/issues/2632)) ([b3e97c1](https://github.com/matthewyjiang/rho/commit/b3e97c123dc0e426ae7b80d59f88dab42e092d97))
* **ui:** let external agents read the form notation when they need it ([#2652](https://github.com/matthewyjiang/rho/issues/2652)) ([1b45b2f](https://github.com/matthewyjiang/rho/commit/1b45b2f2ce57f846b7d8111d6e7c7d11c84a2059))
* wait out provider outages with a configurable retry limit ([#2637](https://github.com/matthewyjiang/rho/issues/2637)) ([992a09f](https://github.com/matthewyjiang/rho/commit/992a09fe21ddf3a2102176a6c28c2557f9715f5e))


### Bug Fixes

* **browser:** keep a person's hold on the browser they drive ([#2629](https://github.com/matthewyjiang/rho/issues/2629)) ([c374d82](https://github.com/matthewyjiang/rho/commit/c374d8271717669f9c464c84a746b0f1e800db8d))
* **daemon:** keep running when out of open files ([#2650](https://github.com/matthewyjiang/rho/issues/2650)) ([7512469](https://github.com/matthewyjiang/rho/commit/75124691b12010d918567720f6747b9572b990c8))
* **session:** list sessions without the index's write lock ([#2639](https://github.com/matthewyjiang/rho/issues/2639)) ([ce2aef6](https://github.com/matthewyjiang/rho/commit/ce2aef646c0f90466f3bc057d00de9bf8585ce4a))


### Performance Improvements

* **worktree:** check worktrees in parallel and skip patches that cannot match ([#2648](https://github.com/matthewyjiang/rho/issues/2648)) ([17bc6dc](https://github.com/matthewyjiang/rho/commit/17bc6dc227065b037b25aa34541696b6a63a89a6))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 3.17.0 to 3.18.0
    * rho-browser bumped from 0.2.0 to 0.2.1

## [3.28.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.27.0...rho-coding-agent-v3.28.0) (2026-12-22)


### Features

* **acp:** reopen sessions with session/load ([#2628](https://github.com/matthewyjiang/rho/issues/2628)) ([73bb755](https://github.com/matthewyjiang/rho/commit/73bb755870a8563e17964578eab5b836a4d26192))
* **daemon:** answer each folder of rho/git/repos separately ([#2623](https://github.com/matthewyjiang/rho/issues/2623)) ([27488dd](https://github.com/matthewyjiang/rho/commit/27488dde25b6ce25be8840661e9a2956c1aeef17))
* **daemon:** install Claude Code's adapter for a frontend ([#2610](https://github.com/matthewyjiang/rho/issues/2610)) ([69dc503](https://github.com/matthewyjiang/rho/commit/69dc503c39301a3fe911cfac11083179549d7bd8))
* **daemon:** say who prompted each session's turn ([#2626](https://github.com/matthewyjiang/rho/issues/2626)) ([fa2a1d6](https://github.com/matthewyjiang/rho/commit/fa2a1d660642a69326d95bf3a0e3bd19857b4d09))
* **sync:** copy an MCP server's stored secrets with it ([#2613](https://github.com/matthewyjiang/rho/issues/2613)) ([89e04d1](https://github.com/matthewyjiang/rho/commit/89e04d1e938704df16a6f604bd0bf65437a06f8e))


### Bug Fixes

* **daemon:** remove the empty folder left by a session that never saved ([#2619](https://github.com/matthewyjiang/rho/issues/2619)) ([45f8e49](https://github.com/matthewyjiang/rho/commit/45f8e491a21048b1da39c57103048247b3cce1dd))
* **mcp:** answer calls already sent when an upgrade begins ([#2614](https://github.com/matthewyjiang/rho/issues/2614)) ([5e7de29](https://github.com/matthewyjiang/rho/commit/5e7de299f0fe8d775c560af2422225e54260f2b8)), refs [#2010](https://github.com/matthewyjiang/rho/issues/2010)
* **mcp:** stop agents sending a moved server's new secret to its old address ([#2618](https://github.com/matthewyjiang/rho/issues/2618)) ([5dd2074](https://github.com/matthewyjiang/rho/commit/5dd20743710cb9a54b9672d350331077b62dc8db))
* **tui:** take input while an external login is checked after the handoff ([#2625](https://github.com/matthewyjiang/rho/issues/2625)) ([1012bc0](https://github.com/matthewyjiang/rho/commit/1012bc090bc2588bb3b5b4660350140d845bf5f8))

## [3.27.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.26.3...rho-coding-agent-v3.27.0) (2026-12-21)


### Features

* **daemon:** keep guest links alive after the owner disconnects ([#2607](https://github.com/matthewyjiang/rho/issues/2607)) ([b5ba0b5](https://github.com/matthewyjiang/rho/commit/b5ba0b5b57ec869b8a882f7dcdf44408f39a71bd))

## [3.26.3](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.26.2...rho-coding-agent-v3.26.3) (2026-12-21)


### Bug Fixes

* **daemon:** prune nested worktrees after their parent is gone ([#2598](https://github.com/matthewyjiang/rho/issues/2598)) ([fd77e36](https://github.com/matthewyjiang/rho/commit/fd77e36c88bd83c0cf3950d1fc874b138915acb8))
* **limits:** estimate weekly Fable capacity for known Claude Max tiers ([#2601](https://github.com/matthewyjiang/rho/issues/2601)) ([3a2de46](https://github.com/matthewyjiang/rho/commit/3a2de46328860b6df956b9b69c9cf10cdc4662e2))
* **tui:** offer Auto after saving a classifier mid-session ([#2602](https://github.com/matthewyjiang/rho/issues/2602)) ([e45102e](https://github.com/matthewyjiang/rho/commit/e45102e0e9daa3eeb183fc5159f6615fcbec5182))

## [3.26.2](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.26.1...rho-coding-agent-v3.26.2) (2026-12-20)


### Bug Fixes

* **agents:** route open-ended work through an orchestrator by default ([#2594](https://github.com/matthewyjiang/rho/issues/2594)) ([225f31e](https://github.com/matthewyjiang/rho/commit/225f31eacbd1eda3cb5b7be61f366f58bbf18af0))

## [3.26.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.26.0...rho-coding-agent-v3.26.1) (2026-12-19)


### Bug Fixes

* **daemon:** skip redundant default prompt notices on model switches ([#2589](https://github.com/matthewyjiang/rho/issues/2589)) ([147d407](https://github.com/matthewyjiang/rho/commit/147d407375fd9c605259a9f893cd8015be1d3011))

## [3.26.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.25.0...rho-coding-agent-v3.26.0) (2026-12-19)


### Features

* **agents:** keep workstreams moving without routine updates to the lead ([#2588](https://github.com/matthewyjiang/rho/issues/2588)) ([320fd54](https://github.com/matthewyjiang/rho/commit/320fd54833aabdf504e15d1fa1f31ae2705ef224))
* **limits:** expose local CLIProxyAPI window weights for plan estimates ([#2585](https://github.com/matthewyjiang/rho/issues/2585)) ([9ab9fa1](https://github.com/matthewyjiang/rho/commit/9ab9fa1c72d9d17ba872a332c87ee3aa0ebab73f))
* **prompt:** show agents how to share short videos in replies ([#2583](https://github.com/matthewyjiang/rho/issues/2583)) ([51bd031](https://github.com/matthewyjiang/rho/commit/51bd0318ad44d2ddbbcb0367af04f078b8863ffc))


### Bug Fixes

* **limits:** estimate weekly Codex Pro 200 capacity relative to Plus ([#2587](https://github.com/matthewyjiang/rho/issues/2587)) ([b56344f](https://github.com/matthewyjiang/rho/commit/b56344fc20ed32c67ecb15233e04cc82433cfa13))

## [3.25.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.24.0...rho-coding-agent-v3.25.0) (2026-12-18)


### Features

* **daemon:** download saved session transcripts ([#2580](https://github.com/matthewyjiang/rho/issues/2580)) ([70d7906](https://github.com/matthewyjiang/rho/commit/70d7906facdd30fcacca64f136d7dffa7530ab86))
* **export:** share active transcripts in an offline reader ([#2579](https://github.com/matthewyjiang/rho/issues/2579)) ([faed9cc](https://github.com/matthewyjiang/rho/commit/faed9cca19caba8cdbe8343168e1b3e4150c970b))


### Bug Fixes

* **limits:** keep CLIProxyAPI quota when reopening Limits ([#2578](https://github.com/matthewyjiang/rho/issues/2578)) ([2c12b5d](https://github.com/matthewyjiang/rho/commit/2c12b5d20d55141ef73df14119c234e60703fd35))
* **limits:** show Claude and Codex usage through CLIProxyAPI ([#2576](https://github.com/matthewyjiang/rho/issues/2576)) ([30286b2](https://github.com/matthewyjiang/rho/commit/30286b2e3383d5d046a641ddb44b5b1c713349f8))

## [3.24.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.23.0...rho-coding-agent-v3.24.0) (2026-12-17)


### Features

* **daemon:** let direct frontends read aggregate usage history ([#2571](https://github.com/matthewyjiang/rho/issues/2571)) ([e21e482](https://github.com/matthewyjiang/rho/commit/e21e482513f34a9f41cb1a817f23b299d7dc8050))

## [3.23.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.22.0...rho-coding-agent-v3.23.0) (2026-12-14)


### Features

* **daemon:** let frontends configure CLIProxyAPI inference on the selected machine ([#2562](https://github.com/matthewyjiang/rho/issues/2562)) ([232ece3](https://github.com/matthewyjiang/rho/commit/232ece371bd8b73f2811db4e70810db6f066f736))
* **lead:** hand back recoverable blockers without a public reply ([#2559](https://github.com/matthewyjiang/rho/issues/2559)) ([5b90fdb](https://github.com/matthewyjiang/rho/commit/5b90fdb43ff12289e22706b2cadffb6e8e6e2504))
* **limits:** validate CLIProxyAPI monitoring before enabling it ([#2565](https://github.com/matthewyjiang/rho/issues/2565)) ([c436d8f](https://github.com/matthewyjiang/rho/commit/c436d8fa520c679277d9a68b58e76558bc7dc88f))
* **tui:** offer optional quota monitoring after CLIProxyAPI login ([#2567](https://github.com/matthewyjiang/rho/issues/2567)) ([7e6754f](https://github.com/matthewyjiang/rho/commit/7e6754f3555ebbc61daa076c763f831faaf2f7f8))


### Bug Fixes

* **limits:** identify local CLIProxyAPI windows and explain skipped accounts ([#2563](https://github.com/matthewyjiang/rho/issues/2563)) ([6860d03](https://github.com/matthewyjiang/rho/commit/6860d0354785ac572b9709081902e36586394f68))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 3.15.0 to 3.16.0

## [3.22.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.21.0...rho-coding-agent-v3.22.0) (2026-12-13)


### Features

* **daemon:** send session attachments over existing frontend connections ([#2554](https://github.com/matthewyjiang/rho/issues/2554)) ([c0f7562](https://github.com/matthewyjiang/rho/commit/c0f75625bff0748dc90e566d342fb7e070bc6136))
* **daemon:** store verified attachment batches for the lifetime of a session ([#2546](https://github.com/matthewyjiang/rho/issues/2546)) ([3ee6633](https://github.com/matthewyjiang/rho/commit/3ee6633f472d5b51d30cca791380485d53819622))
* **limits:** monitor CLIProxyAPI quota on explicit daemon opt-in ([#2552](https://github.com/matthewyjiang/rho/issues/2552)) ([e173083](https://github.com/matthewyjiang/rho/commit/e173083b3c80194d94041edb8fd4434c4935d88a))
* **limits:** share monitored CLIProxyAPI quota with paired model users ([#2553](https://github.com/matthewyjiang/rho/issues/2553)) ([799991e](https://github.com/matthewyjiang/rho/commit/799991ec81e1cf2e51cbda35e9753bdd25a834c0))
* **login:** set up CLIProxyAPI from first launch or login ([#2541](https://github.com/matthewyjiang/rho/issues/2541)) ([42b1ab7](https://github.com/matthewyjiang/rho/commit/42b1ab7829967fd3f1b18d86119eb520c9764145))
* **protocol:** read provider limits through the daemon ([#2542](https://github.com/matthewyjiang/rho/issues/2542)) ([d52fd56](https://github.com/matthewyjiang/rho/commit/d52fd564a7ff3031ad8914267b0dd5f0a85a490a))
* **providers:** add an opt-in CLIProxyAPI profile ([#2539](https://github.com/matthewyjiang/rho/issues/2539)) ([9aa592b](https://github.com/matthewyjiang/rho/commit/9aa592beb8bc5786ca8d604c40b81f5565646216))
* **sessions:** keep delayed steers on the intended turn ([#2521](https://github.com/matthewyjiang/rho/issues/2521)) ([407d231](https://github.com/matthewyjiang/rho/commit/407d231ed2279e48bbb1dbba8f466ce4879f8e25))


### Bug Fixes

* **cli:** show the port to forward for loopback logins over SSH ([#2532](https://github.com/matthewyjiang/rho/issues/2532)) ([fe28c78](https://github.com/matthewyjiang/rho/commit/fe28c787c8c279c503908095a69e88517b2e0d57))
* **cli:** start detached turns before printing the worktree hint ([#2538](https://github.com/matthewyjiang/rho/issues/2538)) ([2d60515](https://github.com/matthewyjiang/rho/commit/2d605155a328eb20b65abbbac8cecbd2bc8778b2)), closes [#2447](https://github.com/matthewyjiang/rho/issues/2447)
* **daemon:** honor agent model and reasoning overrides in started sessions ([#2527](https://github.com/matthewyjiang/rho/issues/2527)) ([ca6cdc6](https://github.com/matthewyjiang/rho/commit/ca6cdc6136d0e237928dad666ddcb0eba8101666))
* **daemon:** keep nested rho commands on the session's daemon ([#2528](https://github.com/matthewyjiang/rho/issues/2528)) ([6278e95](https://github.com/matthewyjiang/rho/commit/6278e959c0ae82b2eb5eadda726cb8bd8c54189b))
* **daemon:** keep unsaved uploads owned when retirement fails ([#2550](https://github.com/matthewyjiang/rho/issues/2550)) ([52d5d17](https://github.com/matthewyjiang/rho/commit/52d5d17bb01fd020bd8a27ecd4dc532c54466338))
* **daemon:** preserve lead folders when discarding unsaved sessions ([#2533](https://github.com/matthewyjiang/rho/issues/2533)) ([c02cf51](https://github.com/matthewyjiang/rho/commit/c02cf51f39224b49ed67d5c87f3f0b5514aa1746))
* **daemon:** reject unsupported runtime modes before adding a worktree ([#2537](https://github.com/matthewyjiang/rho/issues/2537)) ([71fd590](https://github.com/matthewyjiang/rho/commit/71fd590b4c068d95f2fe673de9223d4db0d3c290)), closes [#2494](https://github.com/matthewyjiang/rho/issues/2494)
* **tui:** carry a confirmed model pick into an immediate /new ([#2544](https://github.com/matthewyjiang/rho/issues/2544)) ([d4d8844](https://github.com/matthewyjiang/rho/commit/d4d884496ae3c93cfd7787b8f83baf096cc9c21c))
* **tui:** let Esc cancel provider login before the first prompt ([#2535](https://github.com/matthewyjiang/rho/issues/2535)) ([30044e5](https://github.com/matthewyjiang/rho/commit/30044e52ab82f8dc8e1f49fafd7124b2f12e30f8))
* **tui:** show subagents that reach the rail after the turn ends ([#2545](https://github.com/matthewyjiang/rho/issues/2545)) ([57a8066](https://github.com/matthewyjiang/rho/commit/57a8066b76e530a286e76f6951bd25d43b48160c))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 3.14.0 to 3.15.0

## [3.21.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.20.0...rho-coding-agent-v3.21.0) (2026-12-12)


### Features

* **protocol:** show when Devin needs a sign-in in the runtime list ([#2513](https://github.com/matthewyjiang/rho/issues/2513)) ([84e172a](https://github.com/matthewyjiang/rho/commit/84e172aaba720e2e1cc20e62d086ad77326868d3))
* **providers:** support persistent reasoning for up to 24 hours on GPT-6.3 Astra ([#2518](https://github.com/matthewyjiang/rho/issues/2518)) ([6096b5d](https://github.com/matthewyjiang/rho/commit/6096b5d1c9b6cf3d8ea755ce20832a3199185949))
* **session:** offer persistent reasoning for long GPT-6.3 Astra turns ([#2519](https://github.com/matthewyjiang/rho/issues/2519)) ([3f2ee38](https://github.com/matthewyjiang/rho/commit/3f2ee389b68d822f50fd60ff6372bf34f770fdb3))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 3.13.0 to 3.14.0

## [3.20.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.19.0...rho-coding-agent-v3.20.0) (2026-12-11)


### Features

* **cli:** join once ([#2499](https://github.com/matthewyjiang/rho/issues/2499)) ([11ed293](https://github.com/matthewyjiang/rho/commit/11ed293bc0cfeda10bb1657a00f911c5fc7ee35a))
* **daemon:** make a resent steer apply once ([#2507](https://github.com/matthewyjiang/rho/issues/2507)) ([5b0942e](https://github.com/matthewyjiang/rho/commit/5b0942e563e89820df6db2a2e9011078da7a5c96))
* **daemon:** warn when Windows Firewall blocks the bridge ([#2493](https://github.com/matthewyjiang/rho/issues/2493)) ([7a5359a](https://github.com/matthewyjiang/rho/commit/7a5359a52af5158d365d1532970e59087a35fb06))
* **protocol:** add check_push_token beside check_push_key ([#2508](https://github.com/matthewyjiang/rho/issues/2508)) ([55ca176](https://github.com/matthewyjiang/rho/commit/55ca17695e2c8d094a4d5ad848aa1c4d2fa0b31a))
* **protocol:** check a push's fingerprint when answering from the lock screen ([#2505](https://github.com/matthewyjiang/rho/issues/2505)) ([993f878](https://github.com/matthewyjiang/rho/commit/993f878ece3927ad35023c30b233dd769f72fb97))
* **protocol:** list the permission modes each runtime takes ([#2509](https://github.com/matthewyjiang/rho/issues/2509)) ([35b40be](https://github.com/matthewyjiang/rho/commit/35b40beedec24cb16e4f3f26fc7985655ddf3f9b))


### Bug Fixes

* **daemon:** count an allow rule for the bridge's own address ([#2506](https://github.com/matthewyjiang/rho/issues/2506)) ([367738e](https://github.com/matthewyjiang/rho/commit/367738e40fd37a34dc0094c314808dd777d6c607))
* **daemon:** remove a discarded unsaved lead's empty folder ([#2510](https://github.com/matthewyjiang/rho/issues/2510)) ([53e17c3](https://github.com/matthewyjiang/rho/commit/53e17c340963686b21137ca492fb81356b222639))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 3.12.0 to 3.13.0

## [3.19.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.18.0...rho-coding-agent-v3.19.0) (2026-12-11)


### Features

* **daemon:** let a linked machine vouch for a device, so it pairs once for all ([#2474](https://github.com/matthewyjiang/rho/issues/2474)) ([9b911ae](https://github.com/matthewyjiang/rho/commit/9b911aef5d44bdb5340cc9d349b93276c6361904))
* **daemon:** link a new machine with all of them ([#2485](https://github.com/matthewyjiang/rho/issues/2485)) ([00d828b](https://github.com/matthewyjiang/rho/commit/00d828b802cef0f07255f96675339a1cc31d81e9))
* **daemon:** revoke a device everywhere ([#2489](https://github.com/matthewyjiang/rho/issues/2489)) ([2b20d59](https://github.com/matthewyjiang/rho/commit/2b20d5939c467f34b3c469c4aef054cc27400e6a))
* **daemon:** set the bridge up as a scheduled task on Windows ([#2496](https://github.com/matthewyjiang/rho/issues/2496)) ([71bdd70](https://github.com/matthewyjiang/rho/commit/71bdd70be28ec026affde019bfc6a339eb2a9f6a))
* **devin:** open a new session on the workspace's repository ([#2487](https://github.com/matthewyjiang/rho/issues/2487)) ([1daaf0c](https://github.com/matthewyjiang/rho/commit/1daaf0c83be78d2ce9debd9bc47fecea32c1800f))
* **mcp:** sign MCP servers in with OAuth from a client ([#2491](https://github.com/matthewyjiang/rho/issues/2491)) ([41c8745](https://github.com/matthewyjiang/rho/commit/41c87458391b9611510df98152e40789e10548f5))
* **protocol:** list only the runtime options a person chooses ([#2483](https://github.com/matthewyjiang/rho/issues/2483)) ([3e0ba5e](https://github.com/matthewyjiang/rho/commit/3e0ba5e3e3e05e17a08db06c18a15ccc14b4a179))
* **protocol:** open a session in the permission mode its new asks for ([#2492](https://github.com/matthewyjiang/rho/issues/2492)) ([a1fb21d](https://github.com/matthewyjiang/rho/commit/a1fb21de15429a31f2358bec9116b63c6726a312))
* **tui:** pick up prompt templates added while rho runs ([#2488](https://github.com/matthewyjiang/rho/issues/2488)) ([9b84bd5](https://github.com/matthewyjiang/rho/commit/9b84bd56b0d353b8ea577c51e1a2c46bb7269a24))
* **tui:** sign an MCP server in with /mcp login ([#2495](https://github.com/matthewyjiang/rho/issues/2495)) ([bf01b39](https://github.com/matthewyjiang/rho/commit/bf01b395e98feda9948542c6a5fcfe3080378834))


### Bug Fixes

* **browser:** hold the browser for a person who took it over ([#2477](https://github.com/matthewyjiang/rho/issues/2477)) ([502bf8c](https://github.com/matthewyjiang/rho/commit/502bf8c26f1545afd807ac25b02c457d5850459b))
* **daemon:** count a running bridge on every OS ([#2490](https://github.com/matthewyjiang/rho/issues/2490)) ([11b0d04](https://github.com/matthewyjiang/rho/commit/11b0d04174fbc5a7059bf9f8a1678d3f13a858dd))
* **mcp:** log the requests rho mcp serve rejects ([#2486](https://github.com/matthewyjiang/rho/issues/2486)) ([e18858f](https://github.com/matthewyjiang/rho/commit/e18858fd875e0e5e7090bcf9509d9c23b1d15e39))
* **tui:** /permissions auto asks for a classifier model in daemon sessions ([#2481](https://github.com/matthewyjiang/rho/issues/2481)) ([ce589cd](https://github.com/matthewyjiang/rho/commit/ce589cd7c88a3345c98399670b37b738c68bbd62))

## [3.18.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.17.0...rho-coding-agent-v3.18.0) (2026-12-10)


### Features

* **daemon:** count every MCP server's sessions in one daemon table ([#2434](https://github.com/matthewyjiang/rho/issues/2434)) ([c73ae07](https://github.com/matthewyjiang/rho/commit/c73ae07423fc227e7517e3d9123656c87f365185))
* **daemon:** let a linked machine start sessions without a session ([#2433](https://github.com/matthewyjiang/rho/issues/2433)) ([259e0d7](https://github.com/matthewyjiang/rho/commit/259e0d71426cf758525cf98eda9d7bab890190c0))
* **daemon:** say when the macOS firewall blocks the bridge ([#2438](https://github.com/matthewyjiang/rho/issues/2438)) ([4caf002](https://github.com/matthewyjiang/rho/commit/4caf0020eaecf69439acfb69a386347ad3abd5a2))
* **devin:** cancel cleanup and between-turn questions ([#2451](https://github.com/matthewyjiang/rho/issues/2451)) ([7614ac8](https://github.com/matthewyjiang/rho/commit/7614ac87b3ee8dc9ad94a66b7215cf98b9e89a63))
* **devin:** hand a Rho session off to Devin ([#2464](https://github.com/matthewyjiang/rho/issues/2464)) ([ef957a5](https://github.com/matthewyjiang/rho/commit/ef957a5a02652e6ce70f2eb6c46f82e87346f283))
* **devin:** mark the Devin runtime as a preview ([#2461](https://github.com/matthewyjiang/rho/issues/2461)) ([696ceb7](https://github.com/matthewyjiang/rho/commit/696ceb7f531b73ffab64f73031446b3a7f02f977))
* **devin:** refuse turns on an unpushed worktree ([#2446](https://github.com/matthewyjiang/rho/issues/2446)) ([26978ad](https://github.com/matthewyjiang/rho/commit/26978ad51eee61e25c80383fa46147703358c677))
* **devin:** run sessions on Devin Cloud over ACP v2 ([#2439](https://github.com/matthewyjiang/rho/issues/2439)) ([e6619d2](https://github.com/matthewyjiang/rho/commit/e6619d28e0b2b4f35bee7be61e168f62f5cd467f))
* **devin:** sign in with /login devin and rho login devin ([#2462](https://github.com/matthewyjiang/rho/issues/2462)) ([17d4a9b](https://github.com/matthewyjiang/rho/commit/17d4a9b24cafd61951aaa5f32215086638e0eff7))
* **mcp:** reach linked machines ([#2460](https://github.com/matthewyjiang/rho/issues/2460)) ([4217110](https://github.com/matthewyjiang/rho/commit/42171104c4680826e06fe3055dd3634439f6411e))
* **mcp:** report the server to its daemon ([#2473](https://github.com/matthewyjiang/rho/issues/2473)) ([958fc2f](https://github.com/matthewyjiang/rho/commit/958fc2f12155d01d23ee97744d615d9a1f6c5bdf))
* **protocol:** let a person choose the reasoning level of the sessions a session starts ([#2457](https://github.com/matthewyjiang/rho/issues/2457)) ([b27c8b3](https://github.com/matthewyjiang/rho/commit/b27c8b3acae5c747de1af08bedfdb29beeb1ef7f))
* **protocol:** list each model's reasoning levels ([#2454](https://github.com/matthewyjiang/rho/issues/2454)) ([a5481f2](https://github.com/matthewyjiang/rho/commit/a5481f27ab7f30848a648c5ccf7d6af4647d1ed7))
* **runtime:** set an external agent's session options from definitions, sessions and the protocol ([#2452](https://github.com/matthewyjiang/rho/issues/2452)) ([9608fae](https://github.com/matthewyjiang/rho/commit/9608faeb77b648c2f420d7051ce78f54776f2483))
* **tui:** confirm before a model switch hands off ([#2443](https://github.com/matthewyjiang/rho/issues/2443)) ([d75a4c8](https://github.com/matthewyjiang/rho/commit/d75a4c866974c55749272cc337954ac098f1cd2f))


### Bug Fixes

* **daemon:** bound every dial on the link path and name what timed out ([#2441](https://github.com/matthewyjiang/rho/issues/2441)) ([f85e952](https://github.com/matthewyjiang/rho/commit/f85e952e44f848ea2a97f533159a020af44ffcfd))
* **daemon:** check the bridge without reaching this machine's own overlay address ([#2440](https://github.com/matthewyjiang/rho/issues/2440)) ([5b0739f](https://github.com/matthewyjiang/rho/commit/5b0739fcbcff82d731a753e2c08f324d3c5666d6))
* **mesh:** close a link's session routes when its teardown aborts them ([#2472](https://github.com/matthewyjiang/rho/issues/2472)) ([9ab7b00](https://github.com/matthewyjiang/rho/commit/9ab7b001b64f93955e52721580a1eb04e9381a79))
* **runtime:** let an option value the cache hasn't seen reach the turn's check ([#2455](https://github.com/matthewyjiang/rho/issues/2455)) ([d52b41a](https://github.com/matthewyjiang/rho/commit/d52b41ac0d0d5fff961d6b7b491da9a9cf15225c))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 3.11.0 to 3.12.0

## [3.17.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.16.0...rho-coding-agent-v3.17.0) (2026-12-09)


### Features

* **agents:** keep a lead's brief under 64 KiB ([#2431](https://github.com/matthewyjiang/rho/issues/2431)) ([8e3f003](https://github.com/matthewyjiang/rho/commit/8e3f003fa2bfca2d46a9d3e08c785d65e5c8448b))
* **daemon:** hand a Rho session off to Claude Code or Antigravity ([#2421](https://github.com/matthewyjiang/rho/issues/2421)) ([2cbe1db](https://github.com/matthewyjiang/rho/commit/2cbe1dbe416aa2c0d8f7fcdc4c73e832299d090c))
* **protocol:** change one part of a link's grant ([#2430](https://github.com/matthewyjiang/rho/issues/2430)) ([8ca0d7e](https://github.com/matthewyjiang/rho/commit/8ca0d7ec91de3ae07b84bb7b056c4cc13878169d))


### Bug Fixes

* **cli:** don't point at a Rho UI action that doesn't exist ([#2429](https://github.com/matthewyjiang/rho/issues/2429)) ([f10b155](https://github.com/matthewyjiang/rho/commit/f10b155e0ae5e3a443b0f26428e0fed889bec5b0))
* **daemon:** show asleep on a goodbye and log which machines answered it ([#2420](https://github.com/matthewyjiang/rho/issues/2420)) ([0535d04](https://github.com/matthewyjiang/rho/commit/0535d04ec9ebdc73b6701c2876d3aa5850b1ff77))

## [3.16.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.15.0...rho-coding-agent-v3.16.0) (2026-12-09)


### Features

* **cli:** deprecate rho daemon bridge pair in favour of rho machines pair ([#2406](https://github.com/matthewyjiang/rho/issues/2406)) ([2a49f3a](https://github.com/matthewyjiang/rho/commit/2a49f3a8ec3ee7015f64210a9bb3ed6cd5ade405))
* **cli:** rho machines, and rho/mesh/listen to turn a machine's bridge on ([#2389](https://github.com/matthewyjiang/rho/issues/2389)) ([8311780](https://github.com/matthewyjiang/rho/commit/83117809b9e267e4472b848782226f759757d15f))
* **daemon:** a model switch hands off ([#2397](https://github.com/matthewyjiang/rho/issues/2397)) ([6e2f0cf](https://github.com/matthewyjiang/rho/commit/6e2f0cf04abea381904e4d239364afe61ddb60ef))
* **daemon:** keep a link up ([#2393](https://github.com/matthewyjiang/rho/issues/2393)) ([cbe125a](https://github.com/matthewyjiang/rho/commit/cbe125aa772f26e36f5a70db006235894fd2364b))
* **daemon:** let linked machines control sessions within their grant ([#2391](https://github.com/matthewyjiang/rho/issues/2391)) ([173f992](https://github.com/matthewyjiang/rho/commit/173f992ddbafeb8b657a37d1a8be58fca717141d))
* **daemon:** link two machines with a one-time link string ([#2385](https://github.com/matthewyjiang/rho/issues/2385)) ([0f30abc](https://github.com/matthewyjiang/rho/commit/0f30abc5706701e276d983bd4789a7d00f6648ab))
* **daemon:** no turn starts on history its model can't read ([#2403](https://github.com/matthewyjiang/rho/issues/2403)) ([2cfe404](https://github.com/matthewyjiang/rho/commit/2cfe404c6719f0565f68d615163db201d8852950))
* **daemon:** reopen a session handed off to another runtime on it ([#2413](https://github.com/matthewyjiang/rho/issues/2413)) ([9b66a8e](https://github.com/matthewyjiang/rho/commit/9b66a8ead325b0139dd1977baeab896fc49f6a44))
* **daemon:** say goodbye before sleeping and show a link's path ([#2399](https://github.com/matthewyjiang/rho/issues/2399)) ([e3c3dd3](https://github.com/matthewyjiang/rho/commit/e3c3dd3a6128d67b594ad52c83fdaa43bbe31871))
* **daemon:** tell starters on linked machines how their turns ended ([#2404](https://github.com/matthewyjiang/rho/issues/2404)) ([e3cf365](https://github.com/matthewyjiang/rho/commit/e3cf36546f998f36806194b150275795a779fad3))
* **permissions:** tell the auto classifier which secrets the session's commands hold ([#2419](https://github.com/matthewyjiang/rho/issues/2419)) ([9b80cc6](https://github.com/matthewyjiang/rho/commit/9b80cc640ae7665719ff6ef454e41acb541ef1d3))
* **protocol:** ask a person for a secret for a session's commands ([#2416](https://github.com/matthewyjiang/rho/issues/2416)) ([e241f29](https://github.com/matthewyjiang/rho/commit/e241f29ad34f99b081887c07dabc868db22b2551))
* **protocol:** name each daemon and add SessionAddress ([#2381](https://github.com/matthewyjiang/rho/issues/2381)) ([e9adf6f](https://github.com/matthewyjiang/rho/commit/e9adf6ff80d17e0b00a1042a6119cd79549aa210))
* **session:** engine changes within a session ([#2401](https://github.com/matthewyjiang/rho/issues/2401)) ([3a9246e](https://github.com/matthewyjiang/rho/commit/3a9246ebbb55d541d9fc05c2743302a53c0fdb31))
* **sessions:** guard peer conversations ([#2390](https://github.com/matthewyjiang/rho/issues/2390)) ([569f19f](https://github.com/matthewyjiang/rho/commit/569f19f300f062f687daded13e63f30f08c5668e))
* **sessions:** keep prompted sessions at their own depth and make the depth limit a setting ([#2387](https://github.com/matthewyjiang/rho/issues/2387)) ([dbfd651](https://github.com/matthewyjiang/rho/commit/dbfd651f357c73c4147a1d4490a9294274534d98))
* **sessions:** route session control across linked machines ([#2398](https://github.com/matthewyjiang/rho/issues/2398)) ([7cb2fe2](https://github.com/matthewyjiang/rho/commit/7cb2fe233ae43ad5befdee307c9b6d42c9eb2e55))
* **tools:** request_secret gives commands a secret the agent never sees ([#2418](https://github.com/matthewyjiang/rho/issues/2418)) ([d47ad2d](https://github.com/matthewyjiang/rho/commit/d47ad2d8fbc40e46cb7bdfe4e9d139b0da84ef96))
* **tui:** handoff card, /handoff ([#2409](https://github.com/matthewyjiang/rho/issues/2409)) ([9f1a9ce](https://github.com/matthewyjiang/rho/commit/9f1a9cefec2341a2513412f8625268c73a7991d2))
* **update:** update a Scoop install unattended from the daemon ([#2386](https://github.com/matthewyjiang/rho/issues/2386)) ([977e6fc](https://github.com/matthewyjiang/rho/commit/977e6fce13c65cbdf221097d72614873b101b045))


### Bug Fixes

* **acp:** follow a started child's turn from where the host left it ([#2405](https://github.com/matthewyjiang/rho/issues/2405)) ([3b73ecc](https://github.com/matthewyjiang/rho/commit/3b73ecc1c8415fc7bd03d59ece9091c48d5e7352))
* **daemon:** continue only restart-interrupted turns that began ([#2417](https://github.com/matthewyjiang/rho/issues/2417)) ([5147662](https://github.com/matthewyjiang/rho/commit/5147662a0df34b9485a29ce23e5ed4c742a655c1))
* **daemon:** keep notice numbering sound across an unlink ([#2412](https://github.com/matthewyjiang/rho/issues/2412)) ([40ce0f8](https://github.com/matthewyjiang/rho/commit/40ce0f88bc709b8adbc9f6d44cf35b101b74b72d))
* **daemon:** match client environment variable names case-insensitively on Windows ([#2407](https://github.com/matthewyjiang/rho/issues/2407)) ([5986fde](https://github.com/matthewyjiang/rho/commit/5986fde6a641b3870cb5d439f9818fb29d32fcce))
* **daemon:** name the question a restart interrupted mid-turn ([#2402](https://github.com/matthewyjiang/rho/issues/2402)) ([d3195dc](https://github.com/matthewyjiang/rho/commit/d3195dc6d7e01fc01d87ed25e8e7b4d49f7ab1d9))
* **daemon:** refuse renumbering notices up to the highest number ([#2408](https://github.com/matthewyjiang/rho/issues/2408)) ([91ab361](https://github.com/matthewyjiang/rho/commit/91ab36103bd1eafe6b54b30732a3889c11150c06))
* **daemon:** run the bridge from a copy on a Scoop install ([#2388](https://github.com/matthewyjiang/rho/issues/2388)) ([e063a87](https://github.com/matthewyjiang/rho/commit/e063a8742f0b411ab8d410f6ed4a33c9bb1a59d9))
* **sessions:** count a reply its run sends before the host commits the notice ([#2414](https://github.com/matthewyjiang/rho/issues/2414)) ([ec3de2c](https://github.com/matthewyjiang/rho/commit/ec3de2c07cea58a000a810ae0e07947fd1a5e131))
* **tests:** gate the Linux-only listen test's imports so macOS clippy passes ([#2392](https://github.com/matthewyjiang/rho/issues/2392)) ([e8c4a6a](https://github.com/matthewyjiang/rho/commit/e8c4a6ac791cf433f852e47476b623778d1bcaf8))
* **tests:** stop a test's daemon when the test process dies ([#2411](https://github.com/matthewyjiang/rho/issues/2411)) ([be49969](https://github.com/matthewyjiang/rho/commit/be4996932d7a327d85ccc5e942144fe0aa7b0311))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.4.0 to 6.5.0
    * rho-providers bumped from 3.10.0 to 3.11.0

## [3.15.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.14.0...rho-coding-agent-v3.15.0) (2026-12-07)


### Features

* **protocol:** list agents and edit agent files over the daemon ([#2379](https://github.com/matthewyjiang/rho/issues/2379)) ([b01a3fd](https://github.com/matthewyjiang/rho/commit/b01a3fd8533504f339098754ad4f7cf97c276355))


### Bug Fixes

* **session:** let a delivery turn continue an empty conversation ([#2377](https://github.com/matthewyjiang/rho/issues/2377)) ([47b09cc](https://github.com/matthewyjiang/rho/commit/47b09ccd485b519cfd174963d1d0a1f5e6aee478))

## [3.14.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.13.0...rho-coding-agent-v3.14.0) (2026-12-07)


### Features

* **agents:** trim the lead, orchestrator and pr-worker texts to what drives behavior ([#2350](https://github.com/matthewyjiang/rho/issues/2350)) ([72153fb](https://github.com/matthewyjiang/rho/commit/72153fbd65111ab58a4ab0b5a91dd0791a64ece3))
* **codemode:** keep rarely used tools behind codemode so searches never break the prompt cache ([#2362](https://github.com/matthewyjiang/rho/issues/2362)) ([e3a9f9f](https://github.com/matthewyjiang/rho/commit/e3a9f9f62706cd50b5915e92d97a8280c38c03f9))
* **daemon:** keep and list each session's ended background work ([#2372](https://github.com/matthewyjiang/rho/issues/2372)) ([bc6d770](https://github.com/matthewyjiang/rho/commit/bc6d770c3758835c98ca1c59bf8097e52bad7027))
* **daemon:** keep each session's seen state so Done is the same on every client ([#2373](https://github.com/matthewyjiang/rho/issues/2373)) ([6c435f5](https://github.com/matthewyjiang/rho/commit/6c435f50010babcee828102abb5aa94ff6a7e1df))
* **daemon:** push when a question a session held comes back to the person ([#2333](https://github.com/matthewyjiang/rho/issues/2333)) ([4fa06f2](https://github.com/matthewyjiang/rho/commit/4fa06f26b0a6bfeb71101b65fbfaa13d77107542))
* **daemon:** send push notifications through APNs when a session needs you ([#2324](https://github.com/matthewyjiang/rho/issues/2324)) ([57e5f8b](https://github.com/matthewyjiang/rho/commit/57e5f8b7fc99d5d8afc7d16a957323abacfe0e87))
* **prompt:** trim the base prompt and the longest tool descriptions ([#2356](https://github.com/matthewyjiang/rho/issues/2356)) ([b3cd446](https://github.com/matthewyjiang/rho/commit/b3cd4460eb290a92d3da78d0b9fce3b4cd8811c0))
* **protocol:** register a device for push, with content sealed to its own key ([#2323](https://github.com/matthewyjiang/rho/issues/2323)) ([7b596c8](https://github.com/matthewyjiang/rho/commit/7b596c87304066383f7d05b6f6be2d147cfd68e9))


### Bug Fixes

* **codemode:** name the tool a script likely meant when it calls an unregistered name ([#2369](https://github.com/matthewyjiang/rho/issues/2369)) ([426722c](https://github.com/matthewyjiang/rho/commit/426722cd09a9ee8764a1abc6764d4e40a7970cc0))
* **daemon:** harden POST /pair: parse first, save only a take, cap redeems, drain them ([#2353](https://github.com/matthewyjiang/rho/issues/2353)) ([3b023f6](https://github.com/matthewyjiang/rho/commit/3b023f6e91b10378d8452dc1f2ac4337e1cd3919))
* **daemon:** name Rho UI in the bridge pairing output ([#2375](https://github.com/matthewyjiang/rho/issues/2375)) ([33e105c](https://github.com/matthewyjiang/rho/commit/33e105c8d2bf2c928f612b5716b1a0cd27a682a6))
* **daemon:** never reuse an input request id within a session ([#2360](https://github.com/matthewyjiang/rho/issues/2360)) ([870b97d](https://github.com/matthewyjiang/rho/commit/870b97de573d7e128334c57ca15fcf46615b91f2))
* **daemon:** pair, list and revoke devices in the bridge's credential store ([#2352](https://github.com/matthewyjiang/rho/issues/2352)) ([4a6b517](https://github.com/matthewyjiang/rho/commit/4a6b517a5571e92131fe2f239cd8ad0a876a2e29))
* **daemon:** say a missing agent program was looked for on the client's PATH ([#2361](https://github.com/matthewyjiang/rho/issues/2361)) ([c8ae97e](https://github.com/matthewyjiang/rho/commit/c8ae97ed4720f764a8b35ff41d6a54ce0ea5259f))
* **daemon:** start the login shell from the system's PATH, not the daemon's ([#2364](https://github.com/matthewyjiang/rho/issues/2364)) ([f6c65aa](https://github.com/matthewyjiang/rho/commit/f6c65aa3b755ff8746104b7ef894b0fc2e3bbd21))
* **tui:** show a started session as starting, not finished, before its first turn ([#2374](https://github.com/matthewyjiang/rho/issues/2374)) ([4d5ef18](https://github.com/matthewyjiang/rho/commit/4d5ef18e77c97ee2e0f38acc1e3dfdd8ad07fcdb))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 3.9.0 to 3.10.0
    * rho-a2ui bumped from 0.1.0 to 0.1.1

## [3.13.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.12.0...rho-coding-agent-v3.13.0) (2026-12-06)


### Features

* **daemon:** mark messages other sessions and rho send ([#2345](https://github.com/matthewyjiang/rho/issues/2345)) ([d9fe6a6](https://github.com/matthewyjiang/rho/commit/d9fe6a6cf6752073df37ee4d2a40721d3d5dd9ea))
* **protocol:** name the device API's setters and keep the pairing code out of Debug ([#2341](https://github.com/matthewyjiang/rho/issues/2341)) ([7e66966](https://github.com/matthewyjiang/rho/commit/7e66966cc4e166372789aa109ff4883091ee819a))
* **tui:** show who sent a message from another session, or from rho ([#2346](https://github.com/matthewyjiang/rho/issues/2346)) ([bc5c14f](https://github.com/matthewyjiang/rho/commit/bc5c14f2d10e12753a26b5da775592efe3a36c74))


### Bug Fixes

* **daemon:** mark a reporting session done when it reports done ([#2340](https://github.com/matthewyjiang/rho/issues/2340)) ([4aef895](https://github.com/matthewyjiang/rho/commit/4aef8957bf70a74c4544685d5f9b62c3ef203e84))
* **daemon:** tell a lead about a daemon restart even when it stopped none of its sessions ([#2343](https://github.com/matthewyjiang/rho/issues/2343)) ([2ef2e14](https://github.com/matthewyjiang/rho/commit/2ef2e1431f555206c21b6858abfc6f2c87a817bd))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 3.8.0 to 3.9.0

## [3.12.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.11.0...rho-coding-agent-v3.12.0) (2026-12-05)


### Features

* **acp:** record a delegated Claude run's v2 subagents as its child jobs ([#2304](https://github.com/matthewyjiang/rho/issues/2304)) ([f03dfef](https://github.com/matthewyjiang/rho/commit/f03dfefdb1e51ffcc11d90b15aa0e6ca43693353))
* **acp:** record Claude Code's v2 subagents as runs of their own ([#2292](https://github.com/matthewyjiang/rho/issues/2292)) ([ae0ad15](https://github.com/matthewyjiang/rho/commit/ae0ad1507228c615e8a26e691b743acd8590de18))
* **acp:** show Claude Code's v2 subagents as child jobs of their session ([#2294](https://github.com/matthewyjiang/rho/issues/2294)) ([50cd4fa](https://github.com/matthewyjiang/rho/commit/50cd4fa43f8664f301e01fa0886d621dd03a4c90))
* **agents:** add the orchestrator and pr-worker agents and a lead that uses them ([#2337](https://github.com/matthewyjiang/rho/issues/2337)) ([29aafb1](https://github.com/matthewyjiang/rho/commit/29aafb1945297312741ce4e33dbec6a4a6e617f1))
* **browser:** send the page's cursor under a person's pointer to the tab's watches ([#2312](https://github.com/matthewyjiang/rho/issues/2312)) ([79348b3](https://github.com/matthewyjiang/rho/commit/79348b357e493006e79100b9939095e2e7167216))
* **daemon:** keep a reporting session's questions across a daemon restart ([#2335](https://github.com/matthewyjiang/rho/issues/2335)) ([9dd9df9](https://github.com/matthewyjiang/rho/commit/9dd9df98a90f4d0c9c5fb55afa975a6564092c62))
* **daemon:** keep what a reporting session owes its starter across a restart ([#2334](https://github.com/matthewyjiang/rho/issues/2334)) ([f73513a](https://github.com/matthewyjiang/rho/commit/f73513ac5c3b4251ad259e78763242568d0bfb26))
* **daemon:** name the program in a shell's foreground (rho/host/shell/foreground) ([#2310](https://github.com/matthewyjiang/rho/issues/2310)) ([e24e94b](https://github.com/matthewyjiang/rho/commit/e24e94b105584a1948de551818ed9dd4fa2b66d7))
* **daemon:** pair each device with the bridge under its own token ([#2317](https://github.com/matthewyjiang/rho/issues/2317)) ([b590d36](https://github.com/matthewyjiang/rho/commit/b590d36709e717ffa98c5262041855915f447e6d))
* **daemon:** pass a question its holder leaves unanswered up to the session it reports to ([#2332](https://github.com/matthewyjiang/rho/issues/2332)) ([a3c5425](https://github.com/matthewyjiang/rho/commit/a3c5425062c0ae96201b4c6085a7153ad7f7e842))
* **daemon:** redeem a pairing code for a device's own bridge token ([#2321](https://github.com/matthewyjiang/rho/issues/2321)) ([138c325](https://github.com/matthewyjiang/rho/commit/138c3258f07c9606f19a5c1e7a5278a41559aff9))
* **daemon:** report a reporting session's work to its starter ([#2329](https://github.com/matthewyjiang/rho/issues/2329)) ([7ae6041](https://github.com/matthewyjiang/rho/commit/7ae60417b47cd60f18ce585d5890e95c8cad69e4))
* **daemon:** run a session that reports to its starter on the daemon's turns ([#2328](https://github.com/matthewyjiang/rho/issues/2328)) ([42d643e](https://github.com/matthewyjiang/rho/commit/42d643e3bd0505b798c017521c28d23d87efe220))
* **daemon:** run a terminal's shell on the daemon's machine (rho/host/shell/*) ([#2307](https://github.com/matthewyjiang/rho/issues/2307)) ([a090bfe](https://github.com/matthewyjiang/rho/commit/a090bfea87bc747216c632fe23951c5e45a17914))
* **daemon:** set up rho-ui's WebSocket bridge with one command ([#2302](https://github.com/matthewyjiang/rho/issues/2302)) ([e0c36db](https://github.com/matthewyjiang/rho/commit/e0c36db39be917d3f14ff67ab2d35332f0b54a07))
* **daemon:** show whether a bridge machine has a newer rho (rho/daemon/update/check) ([#2298](https://github.com/matthewyjiang/rho/issues/2298)) ([8a4a1a8](https://github.com/matthewyjiang/rho/commit/8a4a1a8333e27e7a9629ac01f5e6a0ec070aa341))
* **protocol:** let a host stream's reads queue behind one another ([#2309](https://github.com/matthewyjiang/rho/issues/2309)) ([d4eb8be](https://github.com/matthewyjiang/rho/commit/d4eb8be59cb4ab77d5e53402c3141b9f561027b6))
* **protocol:** list and revoke the devices paired with the bridge ([#2322](https://github.com/matthewyjiang/rho/issues/2322)) ([05fc271](https://github.com/matthewyjiang/rho/commit/05fc2718723a48226f051e2dc612ba0d4376fe65))
* **protocol:** pair a device from a connected client with a one-time code ([#2320](https://github.com/matthewyjiang/rho/issues/2320)) ([4827bd1](https://github.com/matthewyjiang/rho/commit/4827bd172eb53703886e97e40efe1f934a6fa686))
* **session:** reopen a session with the instructions it was created with ([#2336](https://github.com/matthewyjiang/rho/issues/2336)) ([da420c6](https://github.com/matthewyjiang/rho/commit/da420c6681837a97a14da966c13ac5009f5b4e96))


### Bug Fixes

* **agents:** reopen a session under the built-in text it was created with ([#2326](https://github.com/matthewyjiang/rho/issues/2326)) ([dbb531f](https://github.com/matthewyjiang/rho/commit/dbb531fdd5b7f59b59bcd3cae876c08c30d3cbee))
* **browser:** let a person drive a session's browser when its agent has no browser tools ([#2300](https://github.com/matthewyjiang/rho/issues/2300)) ([9afd9b2](https://github.com/matthewyjiang/rho/commit/9afd9b273f98d4637bd8dd51c87c8beb0ad16b8e))
* **browser:** tab chips follow a title the page sets while a person drives ([#2308](https://github.com/matthewyjiang/rho/issues/2308)) ([5e0fb9b](https://github.com/matthewyjiang/rho/commit/5e0fb9b4d9941c1eb5aa289e414ef74378ac4174))
* **daemon:** ask the account's login shell for gh when the daemon has no SHELL ([#2319](https://github.com/matthewyjiang/rho/issues/2319)) ([68bdee9](https://github.com/matthewyjiang/rho/commit/68bdee92d55ec67b73ba61552e850e549a6a51cd))
* **daemon:** settle a worker whose own pull request merged while no client listed it ([#2316](https://github.com/matthewyjiang/rho/issues/2316)) ([9b43bcf](https://github.com/matthewyjiang/rho/commit/9b43bcfbe8477cc13e211d8bc081111756ab291e))
* **daemon:** start the daemon in your GUI login on macOS so its tools can use the keychain ([#2327](https://github.com/matthewyjiang/rho/issues/2327)) ([02e6ee0](https://github.com/matthewyjiang/rho/commit/02e6ee01d68bfbcbe0524d608a531bda658118a5))
* **daemon:** tell a lead which of its workers' turns a restart interrupted ([#2325](https://github.com/matthewyjiang/rho/issues/2325)) ([a7518f0](https://github.com/matthewyjiang/rho/commit/a7518f03ab79a2dad8beee9812936df352bb904d))
* **subagents:** stop a finishing run from erasing its generated title ([#2331](https://github.com/matthewyjiang/rho/issues/2331)) ([89ddeb1](https://github.com/matthewyjiang/rho/commit/89ddeb145761be9a45ee021e9e971665c013e662))


### Performance Improvements

* **browser:** merge a person's mouse moves so input waits behind at most one ([#2303](https://github.com/matthewyjiang/rho/issues/2303)) ([1859ea0](https://github.com/matthewyjiang/rho/commit/1859ea0db47bdba098ab7ef21d7141073f77229a))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 3.7.0 to 3.8.0

## [3.11.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.10.0...rho-coding-agent-v3.11.0) (2026-12-04)


### Features

* **acp:** accept image attachments in Claude Code and Antigravity sessions ([#2253](https://github.com/matthewyjiang/rho/issues/2253)) ([b1aa7a5](https://github.com/matthewyjiang/rho/commit/b1aa7a55a1ae98be2523d729cc14862eb51f7868))
* **acp:** answer asks and questions, steer by prompt, and run Claude on v2 ([#2252](https://github.com/matthewyjiang/rho/issues/2252)) ([891ae54](https://github.com/matthewyjiang/rho/commit/891ae54c0de6d30c7da8017ade24c5367a43086b))
* **browser:** render a person's tabs at the size they view them ([#2228](https://github.com/matthewyjiang/rho/issues/2228)) ([f64b316](https://github.com/matthewyjiang/rho/commit/f64b316e9eaae58a26edc2fd3916a160a050eb09))
* **daemon:** answer forge calls on the daemon's machine for a person's frontend ([#2248](https://github.com/matthewyjiang/rho/issues/2248)) ([8a33ee9](https://github.com/matthewyjiang/rho/commit/8a33ee9b020f427837d30daec88b0050464ada28))
* **daemon:** answer host info for a person's frontend and log each host call ([#2235](https://github.com/matthewyjiang/rho/issues/2235)) ([2e4f61e](https://github.com/matthewyjiang/rho/commit/2e4f61ec246c163b7173db2d905bdecbfabad3fd))
* **daemon:** fetch deferred tool output by ref and defer it per subscriber ([#2249](https://github.com/matthewyjiang/rho/issues/2249)) ([9d8bb96](https://github.com/matthewyjiang/rho/commit/9d8bb96d3acde0d2b9828117f8c372d3df5a8f4e))
* **daemon:** let sessions on Claude Code and Antigravity hand the started-session choice down ([#2278](https://github.com/matthewyjiang/rho/issues/2278)) ([7735c9a](https://github.com/matthewyjiang/rho/commit/7735c9a1bed8c291e30ec7791b394974695a7341))
* **daemon:** mark a question given to the starting session, and give it only to one that may answer ([#2283](https://github.com/matthewyjiang/rho/issues/2283)) ([78f2f3c](https://github.com/matthewyjiang/rho/commit/78f2f3c81c3914802eb1c23cc08a16f5d07e084d))
* **daemon:** move an HTTP server onto a replaced rho on Windows too ([#2284](https://github.com/matthewyjiang/rho/issues/2284)) ([baec3fd](https://github.com/matthewyjiang/rho/commit/baec3fdb3791606363b1a6846b6fa0a26c462075))
* **daemon:** read and clone git repositories on the daemon's machine for a person's frontend ([#2247](https://github.com/matthewyjiang/rho/issues/2247)) ([64f2b50](https://github.com/matthewyjiang/rho/commit/64f2b50f973dea6d79bf84a83ee21f82d4e142af))
* **daemon:** read and make files on the daemon's machine for a person's frontend ([#2244](https://github.com/matthewyjiang/rho/issues/2244)) ([6951265](https://github.com/matthewyjiang/rho/commit/6951265567ff8a840f48c9dce87310757b818abf))
* **daemon:** relay the daemon's zstd stream over the WebSocket bridge ([#2287](https://github.com/matthewyjiang/rho/issues/2287)) ([499019f](https://github.com/matthewyjiang/rho/commit/499019f47188f72042a2c26c0b35accf1522aaea))
* **daemon:** replay the newest saved entries first and page history ([#2242](https://github.com/matthewyjiang/rho/issues/2242)) ([0155a46](https://github.com/matthewyjiang/rho/commit/0155a463b5fc98925658b67d45c757266b8d5f71))
* **daemon:** settle a session when its own branch's pull request merges ([#2282](https://github.com/matthewyjiang/rho/issues/2282)) ([53e5ff6](https://github.com/matthewyjiang/rho/commit/53e5ff68ab6ed53b0d35749f27410346825b567e))
* **daemon:** stamp saved entries and resume an attach after one ([#2237](https://github.com/matthewyjiang/rho/issues/2237)) ([29d72cf](https://github.com/matthewyjiang/rho/commit/29d72cfc8995c1b93bc816eba0442742ce6673d7))
* **daemon:** start sessions on the runtime a person chose for them ([#2273](https://github.com/matthewyjiang/rho/issues/2273)) ([db0c9a5](https://github.com/matthewyjiang/rho/commit/db0c9a5fc882ca0a73ac17ee6fc9017263aab47d))
* **daemon:** steer a running turn with pasted images and files ([#2271](https://github.com/matthewyjiang/rho/issues/2271)) ([4871731](https://github.com/matthewyjiang/rho/commit/48717316801c97ea027617b39c9d109b5236ee23))
* **daemon:** steer Claude Code sessions over ACP v2, with images ([#2279](https://github.com/matthewyjiang/rho/issues/2279)) ([a8d01a5](https://github.com/matthewyjiang/rho/commit/a8d01a5af0ea5c4600cf634fedfa8265d5e88fe6))
* **daemon:** update rho on the daemon's machine for a person's frontend ([#2250](https://github.com/matthewyjiang/rho/issues/2250)) ([bd48006](https://github.com/matthewyjiang/rho/commit/bd4800679ace26655ee51fb25bd2566c9159da1d))
* **protocol:** add a child role for children the agent runtime started ([#2231](https://github.com/matthewyjiang/rho/issues/2231)) ([0c363f8](https://github.com/matthewyjiang/rho/commit/0c363f86c48c71307fbc559dedfe033f3fad6db2))
* **protocol:** compress the daemon's stream with zstd ([#2260](https://github.com/matthewyjiang/rho/issues/2260)) ([9a4c702](https://github.com/matthewyjiang/rho/commit/9a4c7028a807db8180e991fadb0553a30e6648b7))
* **protocol:** let a person choose the runtime of the sessions a session starts ([#2264](https://github.com/matthewyjiang/rho/issues/2264)) ([8d0881e](https://github.com/matthewyjiang/rho/commit/8d0881e0e77b7409164844ec8d2740ab748b8a6a))
* **protocol:** let a person's client size the browser it drives ([#2226](https://github.com/matthewyjiang/rho/issues/2226)) ([4c177be](https://github.com/matthewyjiang/rho/commit/4c177bedc19c5488f66012eb5f16439acec7cbfe))
* **protocol:** update rho on the daemon's machine, also from a refused hello ([#2243](https://github.com/matthewyjiang/rho/issues/2243)) ([7d190c6](https://github.com/matthewyjiang/rho/commit/7d190c62d8572212ea0255f539cfbc1e905f1303))
* **tui:** show a question the lead will answer as asking it, and give it to the user when it's theirs ([#2285](https://github.com/matthewyjiang/rho/issues/2285)) ([890acac](https://github.com/matthewyjiang/rho/commit/890acac6b17a469ea813a9e2cf711059326799cb))


### Bug Fixes

* **acp:** apply v2 setup answers and config updates in order for the mode fence ([#2266](https://github.com/matthewyjiang/rho/issues/2266)) ([490a056](https://github.com/matthewyjiang/rho/commit/490a056638ada5198d7465ee3bdfa1847420d0ec))
* **acp:** keep the Claude agent while its background work may report ([#2254](https://github.com/matthewyjiang/rho/issues/2254)) ([286f38a](https://github.com/matthewyjiang/rho/commit/286f38a4dff2e90992c7fdfbb8d992056223b757))
* **acp:** remember what each adapter said: v1-only adapters start once, image-less ones stop offering attachments ([#2276](https://github.com/matthewyjiang/rho/issues/2276)) ([1054c6f](https://github.com/matthewyjiang/rho/commit/1054c6fe8753162d3567ff46797a8f5fc3c8cbc5))
* **acp:** skip the follow-up wait when Claude's turn took in an ended background command ([#2261](https://github.com/matthewyjiang/rho/issues/2261)) ([118c340](https://github.com/matthewyjiang/rho/commit/118c3405e889b1d360a72f0253c602eeba14164b))
* **credentials:** never prompt to unlock the OS keyring on reads ([#2255](https://github.com/matthewyjiang/rho/issues/2255)) ([c872281](https://github.com/matthewyjiang/rho/commit/c872281036e2bd45d624ed4d44a6a81cb57391c1))
* **daemon:** close a revoked token's open WebSockets ([#2234](https://github.com/matthewyjiang/rho/issues/2234)) ([b5ca640](https://github.com/matthewyjiang/rho/commit/b5ca6409983a92052917ffa71b7eae8106710eed))
* **daemon:** close a token's WebSockets at once and when its store can't be read ([#2262](https://github.com/matthewyjiang/rho/issues/2262)) ([5e24fbb](https://github.com/matthewyjiang/rho/commit/5e24fbb05b4146186063e944f92657e3fc67e6bc))
* **daemon:** keep a WebSocket client alive while any of its bytes arrive ([#2263](https://github.com/matthewyjiang/rho/issues/2263)) ([677ded7](https://github.com/matthewyjiang/rho/commit/677ded75d8b73cda466bbae3a0c120fc417a8193))
* **daemon:** start a session's prompts and changes in the order the daemon read them ([#2291](https://github.com/matthewyjiang/rho/issues/2291)) ([d7dc215](https://github.com/matthewyjiang/rho/commit/d7dc2153fb41a332ee0561f808dcb99fff4afbb3))
* **daemon:** title started sessions and subagents by their prompt's plain first line ([#2270](https://github.com/matthewyjiang/rho/issues/2270)) ([2e7ab47](https://github.com/matthewyjiang/rho/commit/2e7ab47522eb52e328c5b161787fa9f8b29bf309))
* **diagnostics:** report the model a session switched to in rho info ([#2290](https://github.com/matthewyjiang/rho/issues/2290)) ([943f8f2](https://github.com/matthewyjiang/rho/commit/943f8f23ce1f671c8f2e0f55aa9e46cf49227580))
* **tui:** name untitled sessions by their first message as plain text everywhere ([#2280](https://github.com/matthewyjiang/rho/issues/2280)) ([2e0a4a1](https://github.com/matthewyjiang/rho/commit/2e0a4a1742a1bda13b0eac23ffa7526411959fba))
* **tui:** stop /rewind's first confirm bouncing after a ! command ([#2241](https://github.com/matthewyjiang/rho/issues/2241)) ([c3bc63f](https://github.com/matthewyjiang/rho/commit/c3bc63f7a8f65df077f417f611eb50b95b50bf93))


### Performance Improvements

* **daemon:** hash deferrable tool output only once a client defers ([#2275](https://github.com/matthewyjiang/rho/issues/2275)) ([1917c30](https://github.com/matthewyjiang/rho/commit/1917c30a370042c8f3b028159be2ae1220330da2))
* **daemon:** read rho/git/repos from .git files instead of running git ([#2288](https://github.com/matthewyjiang/rho/issues/2288)) ([e5cc595](https://github.com/matthewyjiang/rho/commit/e5cc595296ffa158b8f667682020437003e33baf))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 3.6.0 to 3.7.0

## [3.10.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.9.0...rho-coding-agent-v3.10.0) (2026-12-03)


### Features

* **acp-runtime:** follow an external subagent run as a session ([#2140](https://github.com/matthewyjiang/rho/issues/2140)) ([5208d72](https://github.com/matthewyjiang/rho/commit/5208d723ae08ab8839a233cdee54f698f99392f5))
* **acp-runtime:** save an external subagent run's session and replay it from its journal ([#2143](https://github.com/matthewyjiang/rho/issues/2143)) ([5657dfa](https://github.com/matthewyjiang/rho/commit/5657dfa30eba574bd24de08d102e9514d17bdd61))
* **acp:** announce started sessions to v2 hosts ([#2196](https://github.com/matthewyjiang/rho/issues/2196)) ([aec25ec](https://github.com/matthewyjiang/rho/commit/aec25ecbdfc1043e1234b29c1d28500b79f18dd4))
* **acp:** ask a started child's approvals and questions of the v2 host ([#2213](https://github.com/matthewyjiang/rho/issues/2213)) ([e051c07](https://github.com/matthewyjiang/rho/commit/e051c07dc957c893afd7c53d6174c249d68d5cbb))
* **acp:** serve rho's tools to an ACP agent over its connection ([#2160](https://github.com/matthewyjiang/rho/issues/2160)) ([de89b52](https://github.com/matthewyjiang/rho/commit/de89b527e3351287d451f65d32aa576287ec4689))
* **agent:** follow up a finished subagent ([#2137](https://github.com/matthewyjiang/rho/issues/2137)) ([76042b7](https://github.com/matthewyjiang/rho/commit/76042b7730c01aafa2f7ff60cc08b345cfdad43a))
* **agent:** run a subagent in its own worktree ([#2134](https://github.com/matthewyjiang/rho/issues/2134)) ([704f6cd](https://github.com/matthewyjiang/rho/commit/704f6cd826206e8ff2464ac94e0853691ae8debf))
* **agents:** give a subagent's slot back while it waits for an answer ([#2183](https://github.com/matthewyjiang/rho/issues/2183)) ([8804164](https://github.com/matthewyjiang/rho/commit/88041647b296bc54ca03cffef7e104d86a4d9886))
* **antigravity:** serve rho's tools to Antigravity sessions over a stdio bridge ([#2198](https://github.com/matthewyjiang/rho/issues/2198)) ([d9a4cb3](https://github.com/matthewyjiang/rho/commit/d9a4cb33626ff64eef42ed8d6b2d4a6c3d5058ca))
* **browser:** share a lazy, idle-closing browser and add rho browser install ([#2136](https://github.com/matthewyjiang/rho/issues/2136)) ([faf80e2](https://github.com/matthewyjiang/rho/commit/faf80e239dc28195d53a8708b5991fc0aec30abd))
* **config:** stop choosing a conversation model nobody picked ([#2216](https://github.com/matthewyjiang/rho/issues/2216)) ([90fa868](https://github.com/matthewyjiang/rho/commit/90fa86869fced83c2df13b00284f63e1d467ad5e))
* **daemon:** deliver served background results to Claude Code sessions ([#2182](https://github.com/matthewyjiang/rho/issues/2182)) ([88715cd](https://github.com/matthewyjiang/rho/commit/88715cdddf9c5f0b8df9d3ee5bc3ddaeb17d28fd))
* **daemon:** give Claude Code and Antigravity sessions rho's instructions ([#2164](https://github.com/matthewyjiang/rho/issues/2164)) ([2f50cf8](https://github.com/matthewyjiang/rho/commit/2f50cf8a95b7172e45ebdb60577e3c50947a6a95))
* **daemon:** let a person answer what an agent's session asks ([#2157](https://github.com/matthewyjiang/rho/issues/2157)) ([39bd1e9](https://github.com/matthewyjiang/rho/commit/39bd1e97c32f57dd88b5b120f624c17a76f94f53))
* **daemon:** let a person drive a session's browser ([#2177](https://github.com/matthewyjiang/rho/issues/2177)) ([d3efdaa](https://github.com/matthewyjiang/rho/commit/d3efdaa8abff8f61d838fea9f07ddfbe11c42550))
* **daemon:** let a person follow up a finished subagent ([#2145](https://github.com/matthewyjiang/rho/issues/2145)) ([eccac63](https://github.com/matthewyjiang/rho/commit/eccac6363f40606de89b823167c9452868338a77))
* **daemon:** let a person take a session's browser over ([#2176](https://github.com/matthewyjiang/rho/issues/2176)) ([a305e33](https://github.com/matthewyjiang/rho/commit/a305e336016d39e2940899fbecd26c5b6515100b))
* **daemon:** link a served call's subagent, process or session on its card, live and on replay ([#2211](https://github.com/matthewyjiang/rho/issues/2211)) ([523db1d](https://github.com/matthewyjiang/rho/commit/523db1d3e9b7145b33789d72a3f9d8e0921474e0))
* **daemon:** list antigravity's models from its last session and a refresh probe ([#2163](https://github.com/matthewyjiang/rho/issues/2163)) ([5dc8440](https://github.com/matthewyjiang/rho/commit/5dc84409267fbf46ea6e105791abaea77e592a96))
* **daemon:** list the providers a setup screen offers with rho/provider/list ([#2212](https://github.com/matthewyjiang/rho/issues/2212)) ([551ffb0](https://github.com/matthewyjiang/rho/commit/551ffb0b4be5532efd5a73c169ffa843b9aa5641))
* **daemon:** make a started session's turn take a slot before each model request ([#2181](https://github.com/matthewyjiang/rho/issues/2181)) ([c588fc9](https://github.com/matthewyjiang/rho/commit/c588fc96a2efbbe0790461241c3fcf0a85cbafbc))
* **daemon:** name the browser in the hello and start it when a person takes over ([#2220](https://github.com/matthewyjiang/rho/issues/2220)) ([28693db](https://github.com/matthewyjiang/rho/commit/28693db34c35dbafa4c634a12baac13e5bac262c))
* **daemon:** report a session's browser ([#2161](https://github.com/matthewyjiang/rho/issues/2161)) ([f7902ad](https://github.com/matthewyjiang/rho/commit/f7902ad16a1acedc484cd783d12157031a4bca32))
* **daemon:** run a daemon session on a Claude Code or Antigravity agent ([#2147](https://github.com/matthewyjiang/rho/issues/2147)) ([6eb6ee9](https://github.com/matthewyjiang/rho/commit/6eb6ee92026550d29b3f43edcfc487c84547ad06))
* **daemon:** serve rho's tools to Claude Code sessions as the session's own calls ([#2173](https://github.com/matthewyjiang/rho/issues/2173)) ([4889b2e](https://github.com/matthewyjiang/rho/commit/4889b2ebdf1c1cc418d6256aa39507955ae45cf8))
* **daemon:** show an external agent's plan as the session's plan ([#2171](https://github.com/matthewyjiang/rho/issues/2171)) ([38f1b3c](https://github.com/matthewyjiang/rho/commit/38f1b3c2ee9c2f109c0b00ffed286c9dec6634df))
* **daemon:** show served calls with rho's cards and serve ui to Claude Code sessions ([#2179](https://github.com/matthewyjiang/rho/issues/2179)) ([1966927](https://github.com/matthewyjiang/rho/commit/1966927d7233d6c9027b3e2dd5ce4a147a45ae7e))
* **daemon:** stream a session's browser tab ([#2167](https://github.com/matthewyjiang/rho/issues/2167)) ([221bb1c](https://github.com/matthewyjiang/rho/commit/221bb1cea5ae50dcc40015ea4fd9cd1b5ae3bdd3))
* **daemon:** wake idle Claude Code sessions for served background results ([#2185](https://github.com/matthewyjiang/rho/issues/2185)) ([37850c9](https://github.com/matthewyjiang/rho/commit/37850c9bcdf68c669fc12f1cfc5b2a86cf1f08f6))
* **hooks:** read and write one hook at a time with rho/hooks/config/* ([#2153](https://github.com/matthewyjiang/rho/issues/2153)) ([07950b3](https://github.com/matthewyjiang/rho/commit/07950b340f86fb1d7bb903e8c6831c84e03c83e8))
* **limits:** read exact claude usage from the structured report, not panel text ([#2219](https://github.com/matthewyjiang/rho/issues/2219)) ([2031854](https://github.com/matthewyjiang/rho/commit/20318549aa7129630555448b4462c2180db050ca))
* **mcp:** let MCP clients answer a session's questions ([#2120](https://github.com/matthewyjiang/rho/issues/2120)) ([36c7736](https://github.com/matthewyjiang/rho/commit/36c7736993b05aa10ad99a5550059c9991459523))
* **mcp:** show each server's last status from any session in rho/mcp/list ([#2150](https://github.com/matthewyjiang/rho/issues/2150)) ([a34c66b](https://github.com/matthewyjiang/rho/commit/a34c66be1105b05ba0f4a22b7bbcfa24f24321a2))
* **mcp:** test an MCP server's connection before saving it with rho/mcp/probe ([#2151](https://github.com/matthewyjiang/rho/issues/2151)) ([d7671ec](https://github.com/matthewyjiang/rho/commit/d7671ec85616ff31555a406befe21617e0ac6097))
* **prompt:** tell the model when to use an agent or a session ([#2190](https://github.com/matthewyjiang/rho/issues/2190)) ([ad6dffd](https://github.com/matthewyjiang/rho/commit/ad6dffdbd2c1f21b1faaad7feb25e1e9907fdeb2))
* **protocol:** add the wire shapes for setting up a machine with no conversation model ([#2210](https://github.com/matthewyjiang/rho/issues/2210)) ([647ebf9](https://github.com/matthewyjiang/rho/commit/647ebf934675fee02566dc6e7b52014a8ffcbc8f))
* **protocol:** describe every child job and list a session's owned sessions ([#2162](https://github.com/matthewyjiang/rho/issues/2162)) ([f96319b](https://github.com/matthewyjiang/rho/commit/f96319b2d715b1d95c003b3afed581a45e0515d4))
* **protocol:** let additive protocol changes merge cleanly in any order ([#2172](https://github.com/matthewyjiang/rho/issues/2172)) ([1c75dba](https://github.com/matthewyjiang/rho/commit/1c75dba7dd4a6f12332e040f01d8ad6e6b52627d))
* **protocol:** mark browser tool cards and promise request write order ([#2189](https://github.com/matthewyjiang/rho/issues/2189)) ([4cc8e4c](https://github.com/matthewyjiang/rho/commit/4cc8e4cc6f1a518f39572ace26750bd1c0e65675))
* **protocol:** name each child job's title and the session call that started a session ([#2174](https://github.com/matthewyjiang/rho/issues/2174)) ([bd8879b](https://github.com/matthewyjiang/rho/commit/bd8879b401a7a6c25fc2ddb94a0248561bd3ae7a))
* **protocol:** open daemon sessions by runtime and type what each engine can't do ([#2158](https://github.com/matthewyjiang/rho/issues/2158)) ([265a3ce](https://github.com/matthewyjiang/rho/commit/265a3ce67167985df091fccf7056199dfff706b0))
* **protocol:** push job changes to subscribed connections ([#2130](https://github.com/matthewyjiang/rho/issues/2130)) ([30aa073](https://github.com/matthewyjiang/rho/commit/30aa0732fe575c6fc71ea064470a529ba61df0a8))
* **protocol:** save a subagent call's reference, with its title, for replay ([#2195](https://github.com/matthewyjiang/rho/issues/2195)) ([e3b7aa3](https://github.com/matthewyjiang/rho/commit/e3b7aa32c6f9401d14b7a8e627aa88e60c11d46c))
* **protocol:** say where the element a browser click by ref acted on was ([#2184](https://github.com/matthewyjiang/rho/issues/2184)) ([372fa0e](https://github.com/matthewyjiang/rho/commit/372fa0e4bf30f41109b035a2945c56137ce247ef))
* **protocol:** say which secrets an MCP server is missing ([#2126](https://github.com/matthewyjiang/rho/issues/2126)) ([6aae0bb](https://github.com/matthewyjiang/rho/commit/6aae0bb82591efc7c5c435c33493147a324ae7f6))
* **protocol:** stream the browser to clients ([#2156](https://github.com/matthewyjiang/rho/issues/2156)) ([0ea3f87](https://github.com/matthewyjiang/rho/commit/0ea3f87d37a42ec84deb88a53cdd94d7b3e42005))
* **sessions:** queue the sessions a daemon session starts past the agent budget ([#2178](https://github.com/matthewyjiang/rho/issues/2178)) ([a5323c2](https://github.com/matthewyjiang/rho/commit/a5323c246d69cb6f3b33157ff47ac8e73ef7f614))
* **tools:** add browser page actions ([#2152](https://github.com/matthewyjiang/rho/issues/2152)) ([f11ef0c](https://github.com/matthewyjiang/rho/commit/f11ef0c28f2e3c5e172c7a52de40a8371c693263))
* **tools:** give daemon sessions browser tools ([#2142](https://github.com/matthewyjiang/rho/issues/2142)) ([5230ebd](https://github.com/matthewyjiang/rho/commit/5230ebdaa003639fa54a8e89dad1d4d653c686b4))
* **tools:** opt-in javascript_exec and file_upload ([#2180](https://github.com/matthewyjiang/rho/issues/2180)) ([0ec80b0](https://github.com/matthewyjiang/rho/commit/0ec80b03ad45dde4da514b998a2d76afed6e00ba))
* **tools:** take tabs a page opens into the session ([#2154](https://github.com/matthewyjiang/rho/issues/2154)) ([f4077ad](https://github.com/matthewyjiang/rho/commit/f4077ad76dd033e78f587d5278423c042038305c))
* **tui:** attach any child from /attach and /jobs ([#2223](https://github.com/matthewyjiang/rho/issues/2223)) ([d1ff2f4](https://github.com/matthewyjiang/rho/commit/d1ff2f4d06f088eacce5c394b9dfc8496bb5c6f8))
* **tui:** count and list started sessions on the agent rail ([#2206](https://github.com/matthewyjiang/rho/issues/2206)) ([a977188](https://github.com/matthewyjiang/rho/commit/a977188748bf70f136723f7ac869566e80cc047f))
* **tui:** fold finished agents into one rail row ([#2224](https://github.com/matthewyjiang/rho/issues/2224)) ([8396464](https://github.com/matthewyjiang/rho/commit/8396464ea96bf06def35430c5553015b1692ee57))
* **tui:** label /jobs rows by agent and title ([#2203](https://github.com/matthewyjiang/rho/issues/2203)) ([c6e9346](https://github.com/matthewyjiang/rho/commit/c6e934684b4b560da1935b53ae6e4f1a73741047))
* **tui:** open setup while no conversation model is set up ([#2217](https://github.com/matthewyjiang/rho/issues/2217)) ([c09ac94](https://github.com/matthewyjiang/rho/commit/c09ac945cb9f32dc6bd1fde877ab52403c540856))
* **tui:** show a started session's card as an agent call's ([#2221](https://github.com/matthewyjiang/rho/issues/2221)) ([da6af86](https://github.com/matthewyjiang/rho/commit/da6af86c800efbc4599dd6c9d2af11068012fbc8))
* **tui:** show antigravity quota in /limits and read claude usage without a pty ([#2214](https://github.com/matthewyjiang/rho/issues/2214)) ([ea295a7](https://github.com/matthewyjiang/rho/commit/ea295a7669098f4c3d7ef8cd456ddc3c8e847e30))
* **update:** update rho in place on Windows ([#2139](https://github.com/matthewyjiang/rho/issues/2139)) ([c10a64a](https://github.com/matthewyjiang/rho/commit/c10a64aa201093025831f1f96adce2135aefd492))


### Bug Fixes

* **browser:** connect only to addresses rho checked, through its own proxy ([#2148](https://github.com/matthewyjiang/rho/issues/2148)) ([d0bdc92](https://github.com/matthewyjiang/rho/commit/d0bdc920afb30979367218f6ea2bd1c60a5cefa5))
* **build:** give rho.exe the 8 MiB main-thread stack other systems get ([#2155](https://github.com/matthewyjiang/rho/issues/2155)) ([3c5b825](https://github.com/matthewyjiang/rho/commit/3c5b825713c3dbae8576d863c5a9b52868d31efd))
* **config:** drop self-evident setting help strings ([#2209](https://github.com/matthewyjiang/rho/issues/2209)) ([5df7e1d](https://github.com/matthewyjiang/rho/commit/5df7e1d407430a7a424e4ab31d7b467948b1461e))
* **daemon:** lend a Claude Code or Antigravity turn's slot while the agent waits on a served call ([#2215](https://github.com/matthewyjiang/rho/issues/2215)) ([736de3f](https://github.com/matthewyjiang/rho/commit/736de3fddfdbdcaa8ee42a13c99cf0824bccdd21))
* **daemon:** list a queued subagent by its task ([#2186](https://github.com/matthewyjiang/rho/issues/2186)) ([7fb2297](https://github.com/matthewyjiang/rho/commit/7fb2297f6335b48c380025fdf8b8d362949c3a10))
* **daemon:** list a worktree subagent's job under its repository ([#2138](https://github.com/matthewyjiang/rho/issues/2138)) ([b20fd51](https://github.com/matthewyjiang/rho/commit/b20fd51d51a7027cf34c2bf8e78341d26ead9fbf))
* **daemon:** name an untitled started session by its first message ([#2200](https://github.com/matthewyjiang/rho/issues/2200)) ([7d16110](https://github.com/matthewyjiang/rho/commit/7d16110e842e56ec6af23583594506b794dc7a52))
* **daemon:** refuse a new session on a runtime the machine cannot run ([#2197](https://github.com/matthewyjiang/rho/issues/2197)) ([cb32d68](https://github.com/matthewyjiang/rho/commit/cb32d680069d26d8d252ca3e9590260824aa9905))
* **daemon:** release the daemon lock at once, and wait out a brief hold before refusing it ([#2207](https://github.com/matthewyjiang/rho/issues/2207)) ([7772f0a](https://github.com/matthewyjiang/rho/commit/7772f0a9f56f65e12b15187cfebc58b5a88a07b5))
* **daemon:** set TCP_NODELAY on bridged WebSockets ([#2125](https://github.com/matthewyjiang/rho/issues/2125)) ([059873a](https://github.com/matthewyjiang/rho/commit/059873a765e80bac02b97b5d5c654281b63114a3))
* **daemon:** tell a job's new state to attaching clients before the job list ([#2187](https://github.com/matthewyjiang/rho/issues/2187)) ([5fc2241](https://github.com/matthewyjiang/rho/commit/5fc2241931676a626304e725b77e059bb14acaf0))
* **daemon:** tell a moved conversation's and a subagent's job state with the job ([#2188](https://github.com/matthewyjiang/rho/issues/2188)) ([9116e9a](https://github.com/matthewyjiang/rho/commit/9116e9a131cadb3ea7beb678b5b40ccf1203adb2))
* **daemon:** title a session an agent of another runtime runs ([#2201](https://github.com/matthewyjiang/rho/issues/2201)) ([46c2900](https://github.com/matthewyjiang/rho/commit/46c29004247dfe6a4c835263f2d33694948e21e8))
* **hooks:** list hooks files without the Windows verbatim prefix ([#2149](https://github.com/matthewyjiang/rho/issues/2149)) ([83cf218](https://github.com/matthewyjiang/rho/commit/83cf218d827d123d0909d19ab6749112651d834d))
* **mcp:** redact every value a probed server is given, not only stored secrets ([#2166](https://github.com/matthewyjiang/rho/issues/2166)) ([99d2b45](https://github.com/matthewyjiang/rho/commit/99d2b459154acb1a4aff5c02679afcaa17102ded))
* **tui:** label claude code and antigravity logins as agent runtimes ([#2202](https://github.com/matthewyjiang/rho/issues/2202)) ([014f344](https://github.com/matthewyjiang/rho/commit/014f344c87392fd2715ffcd953be51d5c1629f4a))
* **tui:** say a daemon's login is cancelled only once the daemon says so ([#2199](https://github.com/matthewyjiang/rho/issues/2199)) ([61295a3](https://github.com/matthewyjiang/rho/commit/61295a3b32df386b475b5fc11eff274c699f3bfa))


### Performance Improvements

* **daemon:** replay a finished tool call as one event ([#2131](https://github.com/matthewyjiang/rho/issues/2131)) ([ef12ab1](https://github.com/matthewyjiang/rho/commit/ef12ab14351b040fe2ba627f543779fb22d7850d))
* **tui:** send the startup reads together ([#2127](https://github.com/matthewyjiang/rho/issues/2127)) ([2422c3a](https://github.com/matthewyjiang/rho/commit/2422c3a5f007e4a8b4b5d51e3dcd98f92363ba74))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.3.0 to 6.4.0
    * rho-providers bumped from 3.5.0 to 3.6.0

## [3.9.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.8.0...rho-coding-agent-v3.9.0) (2026-12-01)


### Features

* **daemon:** report a version mismatch from rho daemon start --json ([#2109](https://github.com/matthewyjiang/rho/issues/2109)) ([d3ec001](https://github.com/matthewyjiang/rho/commit/d3ec001dc751ad1a2a8e5f036c530212bfd9dca6))
* **daemon:** rewind a turn with every turn after it ([#2117](https://github.com/matthewyjiang/rho/issues/2117)) ([e2a6252](https://github.com/matthewyjiang/rho/commit/e2a6252d66ebe29c03ab89d12d9919abc1904a00))
* **mcp:** let MCP servers read API keys stored on the daemon ([#2104](https://github.com/matthewyjiang/rho/issues/2104)) ([e875a57](https://github.com/matthewyjiang/rho/commit/e875a5706cbd4676917c9bd0a6f212ee83b283b8))
* **mcp:** let the agent ask the user for an MCP server's secret ([#2107](https://github.com/matthewyjiang/rho/issues/2107)) ([d40e3bf](https://github.com/matthewyjiang/rho/commit/d40e3bf95d52e7d54de18a17b1e554677aab0359))
* **mcp:** let the agent reload its MCP servers ([#2106](https://github.com/matthewyjiang/rho/issues/2106)) ([d3342fd](https://github.com/matthewyjiang/rho/commit/d3342fd589f6b400fcfb00f3a7ce38d6c1711174))
* **mcp:** reload a session's MCP servers in place ([#2105](https://github.com/matthewyjiang/rho/issues/2105)) ([5366fe1](https://github.com/matthewyjiang/rho/commit/5366fe1eb9014ac2742ab3aa13a611733d61f5b1))
* **protocol:** answer a workspace rewind with what it did ([#2119](https://github.com/matthewyjiang/rho/issues/2119)) ([39cd850](https://github.com/matthewyjiang/rho/commit/39cd850725dc9bbe2cc6da34891deeaa1fad3487))
* **protocol:** count the other connected clients in rho/daemon/status ([#2108](https://github.com/matthewyjiang/rho/issues/2108)) ([f51f24b](https://github.com/matthewyjiang/rho/commit/f51f24b35d3235fc9aa7d5998be05abbdc7ea9b8))
* **protocol:** list a session's conversation tree and preview a workspace rewind ([#2110](https://github.com/matthewyjiang/rho/issues/2110)) ([06b4fee](https://github.com/matthewyjiang/rho/commit/06b4feef72c71481a5e9dc4f8ef0440c57d2cf16))
* **protocol:** say which background work a session waits on ([#2112](https://github.com/matthewyjiang/rho/issues/2112)) ([9df75b8](https://github.com/matthewyjiang/rho/commit/9df75b8e6f6698069c6848c623319967b49edd6b))


### Bug Fixes

* **tui:** keep a mid-turn change's notice when the turn rests ([#2118](https://github.com/matthewyjiang/rho/issues/2118)) ([fd611cb](https://github.com/matthewyjiang/rho/commit/fd611cb8a42dfee3ee71005e2fb226044514f8c3))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 3.4.0 to 3.5.0

## [3.8.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.7.0...rho-coding-agent-v3.8.0) (2026-11-30)


### Features

* **prompt:** ask models to name files by path ([#2098](https://github.com/matthewyjiang/rho/issues/2098)) ([6ee3e39](https://github.com/matthewyjiang/rho/commit/6ee3e3960902c81c0b75368366889e7046ca1145))
* **protocol:** start a queued timed questionnaire's clock when it reaches the front ([#2096](https://github.com/matthewyjiang/rho/issues/2096)) ([898d988](https://github.com/matthewyjiang/rho/commit/898d9888593ddd32d9fd7f5fd30c041a00705797))
* **protocol:** tell every client when the daemon stops or restarts ([#2099](https://github.com/matthewyjiang/rho/issues/2099)) ([1a44d6a](https://github.com/matthewyjiang/rho/commit/1a44d6a5edefc7ad4c9fface9f3836bfb840dad2))
* **tui:** link file paths in the transcript to their files ([#2100](https://github.com/matthewyjiang/rho/issues/2100)) ([5cd88b1](https://github.com/matthewyjiang/rho/commit/5cd88b181d8f8e328b719a3207f62a1bcb871d35))
* **tui:** show nerd font file-type icons before linked paths ([#2101](https://github.com/matthewyjiang/rho/issues/2101)) ([c7db566](https://github.com/matthewyjiang/rho/commit/c7db5667ab8203fe5f2596efd1b36a810a9182f6))

## [3.7.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.6.0...rho-coding-agent-v3.7.0) (2026-11-29)


### Features

* **acp:** end ACP v2 replays with replay_complete and resync state on resume ([#2074](https://github.com/matthewyjiang/rho/issues/2074)) ([d1cb432](https://github.com/matthewyjiang/rho/commit/d1cb432258928a5012d024eaab5a9f6a8decc781))
* **acp:** expose delegated agents as ACP v2 child sessions ([#2084](https://github.com/matthewyjiang/rho/issues/2084)) ([5803126](https://github.com/matthewyjiang/rho/commit/5803126a2e39591c3ed31f2d0e49cf6252724085))
* **acp:** hold ACP v2 prompts that arrive while a turn runs ([#2072](https://github.com/matthewyjiang/rho/issues/2072)) ([9f5ecf5](https://github.com/matthewyjiang/rho/commit/9f5ecf55df9d640c70dd094d62e404adc04b7bc2))
* **acp:** show background processes as ACP v2 terminals with live output ([#2081](https://github.com/matthewyjiang/rho/issues/2081)) ([60c951f](https://github.com/matthewyjiang/rho/commit/60c951f5f395069ab6af7620ac68dacd6bb5dcad))
* **acp:** stop an ACP v2 session's work when the host closes or deletes it ([#2077](https://github.com/matthewyjiang/rho/issues/2077)) ([9bf38c5](https://github.com/matthewyjiang/rho/commit/9bf38c54caac0490af6ad3a67bb149757a93b2da))
* **commands:** keep orchestration-only /agent commands out of TUI and rho-ui suggestions ([#2089](https://github.com/matthewyjiang/rho/issues/2089)) ([ffb5fe9](https://github.com/matthewyjiang/rho/commit/ffb5fe960ed013dde89db865d1d467a31c2f0853))
* **config:** mark settings that belong to one machine or that only another method changes ([#2061](https://github.com/matthewyjiang/rho/issues/2061)) ([5f68b84](https://github.com/matthewyjiang/rho/commit/5f68b8486c40f6ba1f1569a84cab8bf2f0b5a57f))
* **daemon:** apply a host's system prompt to ACP v2 sessions ([#2076](https://github.com/matthewyjiang/rho/issues/2076)) ([72e6a51](https://github.com/matthewyjiang/rho/commit/72e6a51ea2106277ed0ef96b69574cf013605a76))
* **daemon:** name the child behind a subagent's question and agent call ([#2083](https://github.com/matthewyjiang/rho/issues/2083)) ([4d3eeb8](https://github.com/matthewyjiang/rho/commit/4d3eeb83bbbde75a9a4867e803fd2e881d489253))
* **daemon:** recognize retried prompts by idempotency key ([#2079](https://github.com/matthewyjiang/rho/issues/2079)) ([e2cf841](https://github.com/matthewyjiang/rho/commit/e2cf84123a76a6a25001ac6a5a588437d14d99aa))
* **protocol:** copy MCP servers between daemons with sealed secrets ([#2067](https://github.com/matthewyjiang/rho/issues/2067)) ([9650b2a](https://github.com/matthewyjiang/rho/commit/9650b2aec4d2491c0540754692be26f499a10add))
* **protocol:** import sealed API keys and revert them ([#2065](https://github.com/matthewyjiang/rho/issues/2065)) ([19ce4a0](https://github.com/matthewyjiang/rho/commit/19ce4a0da45714a896c43c34d89aafc63654fbe3))
* **protocol:** read and write provider profiles, model aliases and favorites ([#2064](https://github.com/matthewyjiang/rho/issues/2064)) ([b4ab852](https://github.com/matthewyjiang/rho/commit/b4ab85206cdedff4faeb6e31210262d93e289c59))
* **protocol:** read and write the user's hooks file ([#2062](https://github.com/matthewyjiang/rho/issues/2062)) ([24c068c](https://github.com/matthewyjiang/rho/commit/24c068cdc8611fffe7927dee6c69da85168d7927))
* **protocol:** say when a questionnaire timeout has no assumption ([#2094](https://github.com/matthewyjiang/rho/issues/2094)) ([b8aa8d3](https://github.com/matthewyjiang/rho/commit/b8aa8d321ea062f5ff80475e9a6b31a6da3dd6e8))
* **protocol:** seal saved API keys to another daemon ([#2063](https://github.com/matthewyjiang/rho/issues/2063)) ([44775ef](https://github.com/matthewyjiang/rho/commit/44775ef15cfd7175e0b98581327b642dc0296883))
* **questionnaire:** let the model choose forms that expire with its own fallback answers ([#2086](https://github.com/matthewyjiang/rho/issues/2086)) ([40c3ab6](https://github.com/matthewyjiang/rho/commit/40c3ab6e1d1bf67a9772520deac1d63c7f3dceae))
* **sdk:** add ToolResult::interrupted and ToolResult::is_interrupted ([13f94ea](https://github.com/matthewyjiang/rho/commit/13f94eafb427db32c8934bdf1ffb3900e8366c36))
* **tui:** give sessions tool calls their own cards ([#2091](https://github.com/matthewyjiang/rho/issues/2091)) ([c8dee75](https://github.com/matthewyjiang/rho/commit/c8dee7533d3276b0d03e5f73bcc23226a74b629e))


### Bug Fixes

* **acp:** follow the ACP v2 Preview error and validation rules ([#2073](https://github.com/matthewyjiang/rho/issues/2073)) ([2128acc](https://github.com/matthewyjiang/rho/commit/2128acc71aed7fd627d36c1895407ec1eb93f155))
* **acp:** report ACP v2 tool calls, plans, diffs and elicitations in their Preview shapes ([#2080](https://github.com/matthewyjiang/rho/issues/2080)) ([8429455](https://github.com/matthewyjiang/rho/commit/8429455eeb246e0efbd6396449081bf643deca72))
* **acp:** send a reply that only arrives at turn end ([#2092](https://github.com/matthewyjiang/rho/issues/2092)) ([a65ccf3](https://github.com/matthewyjiang/rho/commit/a65ccf38d7681efbffae2cd6b1cdc1f95488b5d6))
* **acp:** send a resumed child's current state before the resume answers ([#2090](https://github.com/matthewyjiang/rho/issues/2090)) ([82bed90](https://github.com/matthewyjiang/rho/commit/82bed904d2e73cb0f5f176870acf063285c231ee))
* **daemon:** don't replay a compaction summary as a reply ([#2093](https://github.com/matthewyjiang/rho/issues/2093)) ([66c0846](https://github.com/matthewyjiang/rho/commit/66c08462538675d2f67692d6ac0f6259054226d8))
* **sdk:** report a call whose approval a cancel withdrew as cancelled ([#2082](https://github.com/matthewyjiang/rho/issues/2082)) ([84055be](https://github.com/matthewyjiang/rho/commit/84055be967554c12cf71dbc6971d784eb1c3dd31))
* **session:** replay a call a cancelled turn interrupted as cancelled ([13f94ea](https://github.com/matthewyjiang/rho/commit/13f94eafb427db32c8934bdf1ffb3900e8366c36))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.2.0 to 6.3.0
    * rho-providers bumped from 3.3.1 to 3.4.0

## [3.6.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.5.0...rho-coding-agent-v3.6.0) (2026-11-27)


### Features

* **lead:** report only what changed at the end of a turn ([#2042](https://github.com/matthewyjiang/rho/issues/2042)) ([200d7b4](https://github.com/matthewyjiang/rho/commit/200d7b4968d3611e0ca235b270ece901f368583d))
* **lead:** reread the brief only after compaction ([#2039](https://github.com/matthewyjiang/rho/issues/2039)) ([c52a705](https://github.com/matthewyjiang/rho/commit/c52a70562a5c63247550268b374d04c6ce32c072))
* **protocol:** carry a questionnaire's reason to whoever answers it ([#2056](https://github.com/matthewyjiang/rho/issues/2056)) ([048d5ea](https://github.com/matthewyjiang/rho/commit/048d5ea5afbf92e8f4120c06db698ab5c39077a9))
* **protocol:** give each notification item its own tone ([#2054](https://github.com/matthewyjiang/rho/issues/2054)) ([551667b](https://github.com/matthewyjiang/rho/commit/551667b497f4d50f71a22adfe4dabf9b7435e8f0))
* **protocol:** manage agent plugins over the daemon ([#2055](https://github.com/matthewyjiang/rho/issues/2055)) ([8e7a278](https://github.com/matthewyjiang/rho/commit/8e7a278d440e339ec81cf9c0586d0dfa11fe60b0))
* **protocol:** polish session MCP errors, notification item urgency and hooks errors before 1.6.0 ([#2052](https://github.com/matthewyjiang/rho/issues/2052)) ([65fff27](https://github.com/matthewyjiang/rho/commit/65fff27a677c64e6de7122bbf8553a7651001839))
* **protocol:** read configured MCP servers and hooks without a session ([#2045](https://github.com/matthewyjiang/rho/issues/2045)) ([2fa1597](https://github.com/matthewyjiang/rho/commit/2fa159719ab0577e0b4fc98da3144c80f65123f1))
* **protocol:** search saved sessions' transcripts ([#2053](https://github.com/matthewyjiang/rho/issues/2053)) ([ba586be](https://github.com/matthewyjiang/rho/commit/ba586bec824a02bece67af51989377c72afad239))
* **protocol:** time session events and structure notification cards ([#2048](https://github.com/matthewyjiang/rho/issues/2048)) ([fed8b6b](https://github.com/matthewyjiang/rho/commit/fed8b6ba282e0ee00a08718e0e3d7e35c78d84d1))
* **protocol:** type the session inspect reports ([#2040](https://github.com/matthewyjiang/rho/issues/2040)) ([51013f4](https://github.com/matthewyjiang/rho/commit/51013f45787dcf22050c551018a1ff9a905a5493))
* **update:** ship rho as a Fedora RPM and update it through dnf ([#2051](https://github.com/matthewyjiang/rho/issues/2051)) ([d4a0fe1](https://github.com/matthewyjiang/rho/commit/d4a0fe131b2ed4334964000efe84323e20bc8666))


### Bug Fixes

* **auth:** start a session on the provider auth that has credentials ([#2050](https://github.com/matthewyjiang/rho/issues/2050)) ([b5a3d8d](https://github.com/matthewyjiang/rho/commit/b5a3d8d61b7ecada2574eb06e1aa52c0a84a008c))
* **hooks:** read the hooks report without reloading the session's hooks ([#2049](https://github.com/matthewyjiang/rho/issues/2049)) ([d70d6ed](https://github.com/matthewyjiang/rho/commit/d70d6ed41ef78b56fafa0d0f18f23abfd8ca53a1))
* **pull-requests:** find a mise-installed gh ([#2043](https://github.com/matthewyjiang/rho/issues/2043)) ([cb55b47](https://github.com/matthewyjiang/rho/commit/cb55b47e978ec344857bcfe58e65abf68c3ed004))
* **pull-requests:** wait for queued workflows before reporting checks passed ([#2047](https://github.com/matthewyjiang/rho/issues/2047)) ([4615cdb](https://github.com/matthewyjiang/rho/commit/4615cdb8e9431f658c6ca3fb999f0412eef9318a))
* **sdk:** answer a steer while the run waits on its host ([#2044](https://github.com/matthewyjiang/rho/issues/2044)) ([deba19b](https://github.com/matthewyjiang/rho/commit/deba19b1dc59f78c0cc4ef3d5e6a21c939c09cc9))
* **session:** keep a message's live id on replay ([#2058](https://github.com/matthewyjiang/rho/issues/2058)) ([149f21c](https://github.com/matthewyjiang/rho/commit/149f21c44b4c8924736234ace03a948852378eec))
* **sessions:** size the sessions budget from agent_concurrency ([#2046](https://github.com/matthewyjiang/rho/issues/2046)) ([009f17f](https://github.com/matthewyjiang/rho/commit/009f17f08b0004332c28d92442d9db087c40764f))
* take every sessions message as prompt and give each session its own temp dir ([#2057](https://github.com/matthewyjiang/rho/issues/2057)) ([a259250](https://github.com/matthewyjiang/rho/commit/a259250df2632c7e0e5f109816f197d8d92020b0))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.1.0 to 6.2.0
    * rho-providers bumped from 3.3.0 to 3.3.1

## [3.5.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.4.0...rho-coding-agent-v3.5.0) (2026-11-25)


### Features

* **agents:** add a built-in lead agent that runs a goal through other sessions ([#2028](https://github.com/matthewyjiang/rho/issues/2028)) ([826672a](https://github.com/matthewyjiang/rho/commit/826672ac0d2ab17ca63d81ab4b0e9e3eec0a0f94))
* **agents:** have the lead take its added directories as its repositories ([#2034](https://github.com/matthewyjiang/rho/issues/2034)) ([65596cb](https://github.com/matthewyjiang/rho/commit/65596cb675ebff104541b82622958716c5458be1))
* **daemon:** fork a saved session into a supervised side session ([#2017](https://github.com/matthewyjiang/rho/issues/2017)) ([166fa2b](https://github.com/matthewyjiang/rho/commit/166fa2bcf0899bd7f9626ef2cecff63123de32cb))
* **daemon:** keep session marks on the daemon and mark a session done when its pull request merges ([#2027](https://github.com/matthewyjiang/rho/issues/2027)) ([eba0536](https://github.com/matthewyjiang/rho/commit/eba05366f69ff9a7fe2e3abb012a3cdffe8f72f9))
* **daemon:** let a person choose the permission mode and model of the sessions a session starts ([#2025](https://github.com/matthewyjiang/rho/issues/2025)) ([af3f686](https://github.com/matthewyjiang/rho/commit/af3f686b67749218a774f614f46ff11906b6519a))
* **daemon:** let a session answer the questions of sessions it started ([#2023](https://github.com/matthewyjiang/rho/issues/2023)) ([e23a34a](https://github.com/matthewyjiang/rho/commit/e23a34ac172b761113ecb792a84fcadcacdd0150))
* **daemon:** mark a session done when all its linked pull requests have merged, watched or not ([#2029](https://github.com/matthewyjiang/rho/issues/2029)) ([8913bf5](https://github.com/matthewyjiang/rho/commit/8913bf54e07bd84e97873ea9054b36c889385a9f))
* **daemon:** replay a saved compaction as a compaction event ([#2033](https://github.com/matthewyjiang/rho/issues/2033)) ([07f5560](https://github.com/matthewyjiang/rho/commit/07f55600aeda3c399be28b31aa1e0ef0f861195a))
* **daemon:** wake a session when a session it started ends or asks a question ([#2026](https://github.com/matthewyjiang/rho/issues/2026)) ([efff3d7](https://github.com/matthewyjiang/rho/commit/efff3d7ffdf86c1be5bb1b54b048583f424c65cb))
* **mcp:** let hosts find and pick up the sessions a person opened ([#2018](https://github.com/matthewyjiang/rho/issues/2018)) ([32c88a4](https://github.com/matthewyjiang/rho/commit/32c88a4716e8c252b099d64503bb8eeb029726cc))
* **protocol:** list sessions with their agent and the session that started them ([#2024](https://github.com/matthewyjiang/rho/issues/2024)) ([910fd2a](https://github.com/matthewyjiang/rho/commit/910fd2a596158a188e75ab48cba422e056594780))
* **titles:** name sessions seconds into the first turn, from images and files too ([#2015](https://github.com/matthewyjiang/rho/issues/2015)) ([ac61f78](https://github.com/matthewyjiang/rho/commit/ac61f78aba50ea70f898ae0c3f3f4ba72faf35c4))
* **tui:** run /side in a daemon fork of the session ([#2019](https://github.com/matthewyjiang/rho/issues/2019)) ([0243687](https://github.com/matthewyjiang/rho/commit/024368762e12e5dcdef6f9dc1e51f1fddf4a5afd))


### Bug Fixes

* **agents:** stop rho contradicting a lead about worktrees, delegation, and its tools ([#2035](https://github.com/matthewyjiang/rho/issues/2035)) ([7a00817](https://github.com/matthewyjiang/rho/commit/7a00817fba37744827285d54deafac1d64c4777c))
* **config:** offer only rho's models for the permission classifier ([#2014](https://github.com/matthewyjiang/rho/issues/2014)) ([1dc41b2](https://github.com/matthewyjiang/rho/commit/1dc41b261a7a24c4b7b03eabdea2d5f84594dd59))
* **daemon:** forget the pull requests of a session deleted without the daemon ([#2030](https://github.com/matthewyjiang/rho/issues/2030)) ([be00250](https://github.com/matthewyjiang/rho/commit/be00250c218ec95fe169ae7570f88cdf230f1d33))
* **daemon:** mark no session done for a merge while work it started is in progress ([#2032](https://github.com/matthewyjiang/rho/issues/2032)) ([a781e62](https://github.com/matthewyjiang/rho/commit/a781e626c7b11179689c92dfad1273a00f466d1c))
* **sessions:** stop repeating identical argument descriptions in the sessions tool schema ([#2036](https://github.com/matthewyjiang/rho/issues/2036)) ([479563e](https://github.com/matthewyjiang/rho/commit/479563e7fc8ecf5c4aa18a35c4cc7295da56704a))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.0.1 to 6.1.0
    * rho-providers bumped from 3.2.0 to 3.3.0

## [3.4.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.3.0...rho-coding-agent-v3.4.0) (2026-11-24)


### Features

* **daemon:** serve rho-protocol over HTTP WebSockets so hosts can skip SSH ([#2000](https://github.com/matthewyjiang/rho/issues/2000)) ([18c36d6](https://github.com/matthewyjiang/rho/commit/18c36d68ec4930227905d07e0ca91b3bd9720c78))
* **daemon:** watch GitHub pull requests and wake the session on changes ([#2007](https://github.com/matthewyjiang/rho/issues/2007)) ([834500f](https://github.com/matthewyjiang/rho/commit/834500f0da63b436281dd28a9730a6bcf7ca7ada))
* **protocol:** let clients list and refresh available models ([#2005](https://github.com/matthewyjiang/rho/issues/2005)) ([7623f23](https://github.com/matthewyjiang/rho/commit/7623f23f25512834d3666ecea5c5803532ae0783))
* **protocol:** let clients list and show a session's pull requests from the daemon ([#2009](https://github.com/matthewyjiang/rho/issues/2009)) ([472467e](https://github.com/matthewyjiang/rho/commit/472467e152c0a8969b01d6b64c103f9bbc3db0fd))
* **protocol:** report the agent a session runs as ([#2001](https://github.com/matthewyjiang/rho/issues/2001)) ([255bbb4](https://github.com/matthewyjiang/rho/commit/255bbb454a90dfd3b9c744320fd75cda1a494c36))
* **tui:** add minimal mode that keeps the transcript in native scrollback ([#1993](https://github.com/matthewyjiang/rho/issues/1993)) ([7714be3](https://github.com/matthewyjiang/rho/commit/7714be3868ee87dbbba3b372d0882bd5f1af1c08))


### Bug Fixes

* **daemon:** let scoop update rho while the daemon runs ([#1999](https://github.com/matthewyjiang/rho/issues/1999)) ([2137288](https://github.com/matthewyjiang/rho/commit/213728884df2c48774cc022268ea6b643727804b))
* **mcp:** close gaps in the Grok Bot hub setup ([#2008](https://github.com/matthewyjiang/rho/issues/2008)) ([969737b](https://github.com/matthewyjiang/rho/commit/969737bec2803e6f96b9af6f52aff21ecd45bae3))

## [3.3.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.2.0...rho-coding-agent-v3.3.0) (2026-11-18)


### Features

* **codex:** add gpt-6.2-astra and gpt-6.2-sol, drop retired gpt-5.5 ([#1987](https://github.com/matthewyjiang/rho/issues/1987)) ([b6a50b8](https://github.com/matthewyjiang/rho/commit/b6a50b8c6e45de4d669db15f4d6655a7ae8d1651))
* **daemon:** clean up squash-merged and foreground worktrees and show their disk use ([#1990](https://github.com/matthewyjiang/rho/issues/1990)) ([8189050](https://github.com/matthewyjiang/rho/commit/81890506342f8185287706b7417617ea65e6d59e))
* **mcp:** drive every machine's sessions from one rho mcp serve ([#1986](https://github.com/matthewyjiang/rho/issues/1986)) ([a83957f](https://github.com/matthewyjiang/rho/commit/a83957f822e510f5ac0e35f0e699a5b304c9da4e))
* **mcp:** upgrade rho mcp serve in place after rho update ([#1988](https://github.com/matthewyjiang/rho/issues/1988)) ([6a711d9](https://github.com/matthewyjiang/rho/commit/6a711d9c7b421c5fff8684501b98fd7298a81b54))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 3.1.0 to 3.2.0

## [3.2.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.1.1...rho-coding-agent-v3.2.0) (2026-11-16)


### Features

* **daemon:** continue turns a restart in place interrupted ([#1970](https://github.com/matthewyjiang/rho/issues/1970)) ([b0cda89](https://github.com/matthewyjiang/rho/commit/b0cda8911b4a4438962755b348855720f6011a21))
* **daemon:** report when a session settles and add process kinds ([#1973](https://github.com/matthewyjiang/rho/issues/1973)) ([6d371fc](https://github.com/matthewyjiang/rho/commit/6d371fc21c5b289a2064db90e71259ca85f0e930))
* **mcp:** notify a webhook when a watched session settles ([#1974](https://github.com/matthewyjiang/rho/issues/1974)) ([8e2aac9](https://github.com/matthewyjiang/rho/commit/8e2aac94253c514a127fbda5724a18c1deb6b832))
* **protocol:** let LocalDaemon reach the daemon on Windows ([#1972](https://github.com/matthewyjiang/rho/issues/1972)) ([0bffb06](https://github.com/matthewyjiang/rho/commit/0bffb06ae314e5eccb6d547531589ea3e2b71675))
* **protocol:** list every loaded session's background work in one request ([#1978](https://github.com/matthewyjiang/rho/issues/1978)) ([076ac6e](https://github.com/matthewyjiang/rho/commit/076ac6eacf6da35cd75f37935e221fe7f9ac96e1))
* **tools:** let the model show the user a form or choice and get the answer back ([#1977](https://github.com/matthewyjiang/rho/issues/1977)) ([c99b141](https://github.com/matthewyjiang/rho/commit/c99b141ae65e54097d6a6909cfad84db1f36243e))
* **tui:** draw ui surfaces in the terminal and operate them from the keyboard ([#1979](https://github.com/matthewyjiang/rho/issues/1979)) ([93d243f](https://github.com/matthewyjiang/rho/commit/93d243f7ec4d8ddc221a3af25b510899d943a87c))
* **update:** add `rho update --check [--json]` to report available updates ([#1969](https://github.com/matthewyjiang/rho/issues/1969)) ([6e774d9](https://github.com/matthewyjiang/rho/commit/6e774d90e8c7b6cb7dea4ca8520a3871070da40c))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 6.0.0 to 6.0.1
    * rho-providers bumped from 3.0.2 to 3.1.0

## [3.1.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.1.0...rho-coding-agent-v3.1.1) (2026-11-15)


### Bug Fixes

* **prompt:** tell the model it can show the user images ([#1966](https://github.com/matthewyjiang/rho/issues/1966)) ([71f395f](https://github.com/matthewyjiang/rho/commit/71f395f4196a05c5d1a78c34bfcc5b472f9e104e))

## [3.1.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v3.0.0...rho-coding-agent-v3.1.0) (2026-11-14)


### Features

* **acp:** keep T3 Code's injected context out of session titles and user messages ([#1961](https://github.com/matthewyjiang/rho/issues/1961)) ([5b8d93f](https://github.com/matthewyjiang/rho/commit/5b8d93f69eec162d39024ead8c4c44dccd95fbb5))
* **daemon:** start session worktrees from the remote's default branch ([#1963](https://github.com/matthewyjiang/rho/issues/1963)) ([99a5b83](https://github.com/matthewyjiang/rho/commit/99a5b83e553c868c8f7cf7e83f22137b2f50b991))


### Bug Fixes

* **codemode:** let scripts chain read_file lines without parsing text ([#1959](https://github.com/matthewyjiang/rho/issues/1959)) ([cbdecad](https://github.com/matthewyjiang/rho/commit/cbdecad862981f9e839ec3d2004f39a8a59bafd2))
* **tools:** allow multiple in-progress todo items ([#1958](https://github.com/matthewyjiang/rho/issues/1958)) ([cc71fde](https://github.com/matthewyjiang/rho/commit/cc71fde8ddf4486f3f4946bc5d5c20009ffbbd0c))
* **tui:** open any project's session from /jobs, moving the TUI there ([#1962](https://github.com/matthewyjiang/rho/issues/1962)) ([e0de10f](https://github.com/matthewyjiang/rho/commit/e0de10f6a5021ab5cf0228761e26b2c13a006bba))
* **tui:** show an aliased current model once in daemon model pickers ([#1957](https://github.com/matthewyjiang/rho/issues/1957)) ([78ff2d8](https://github.com/matthewyjiang/rho/commit/78ff2d81cee03cdf7b61bf5930d2760701121ddd))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 3.0.1 to 3.0.2

## [3.0.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.33.0...rho-coding-agent-v3.0.0) (2026-11-13)


### ⚠ BREAKING CHANGES

* **daemon:** Message::User, Message::Assistant and Message::BoundaryInput hold Arc<[ContentBlock]> instead of Vec<ContentBlock>; Message::ToolResult holds Arc<ToolResult>; Message::EnrichedAssistant and Message::AbortedAssistant hold Arc instead of Box. Build them with `.into()` and change a shared payload with Arc::make_mut.
* **sdk:** Message::User, Message::Assistant and Message::BoundaryInput hold Arc<[ContentBlock]> instead of Vec<ContentBlock>; Message::ToolResult holds Arc<ToolResult>; Message::EnrichedAssistant and Message::AbortedAssistant hold Arc instead of Box. Build them with `.into()` and change a shared payload with Arc::make_mut.
* **tui:** `RHO_TUI_DAEMON=0` no longer keeps a session in the TUI's own process; rho ignores the variable. MCP `sampling/createMessage`, which only the in-process session answered, is no longer answered.
* **hooks:** HookCapability::ExecuteProcess gains a requested_command field and HOOK_SCHEMA_VERSION is now 3.
* **sdk:** Message gains CompactionSummary, ModelContext, BoundaryInput, and ReasoningShift variants rendered through Message::wire(); ToolCall.execution replaces async marker blocks; ModelEvent gains ToolCallAccepted, Stopped, and ProviderContext with a ReplayScope; ProviderContextBlock.replay replaces the hard-coded Codex replay exception; the session snapshot schema is now 3. Saved 5.x history loads as typed entries.
* **sdk:** ToolResult carries status: ToolResultStatus and images instead of ok: bool; the tool image supplement message API is removed; ToolCompletion::Completed replaces Success and CompletedFailure; RunEvent::ToolStarted carries execution and replaces ToolDetached; ToolProgress uses new/with_metadata with getters. Saved 2.x sessions still load.
* **sdk:** ModelProvider has one send_turn_stream(request, ProviderTurnContext) and native_compact takes ModelRequestOptions; provider_steering_channel returns ProviderSteeringSender; StepStarted carries context_estimate; SteeringRetraction gains Delivered; InvalidConfiguration, Persistence, and Interrupted errors are struct variants with an optional source; host input and tool host builders use with_* setters and unsuffixed getters; AfterToolUsePayload carries capability and process.
* **sdk:** QuestionKind, DefaultSelection, HostInputSource, CompactorCancellationMode, HookSessionFailureKind, and ScriptedToolOutcome are now #[non_exhaustive]; exhaustive matches outside rho-sdk need a wildcard arm. Decision adapters should reject unknown question kinds with InvalidRequest::UnsupportedQuestionKind.
* **tools:** the hashline edit format and its `edit` tool are gone; `edit_tool = "hashline"` (global or per custom provider) now loads as `str_replace` with a migration warning. rho-agent-tools drops `EditFormat::Hashline`, the `hashline` module, `FileViewPolicy`/`FileViewStyle`, the public `rtk` module, the `Bash::new`/`PowerShell::new` RTK argument, and the `ToolCard` match_* fields, which move into the new `ToolBody::Search` variant alongside a new `ToolBody::Code` variant.
* **workflow:** workflow plan/status JSON no longer includes graph, graph_digest, or flat node status fields (read program/program_digest and state.scopes instead), root task instance IDs are now `s0.<definition>` with JSONL wire version 2, and plans and runs saved before Rho 2.15 must be inspected with Rho 2.x.
* **providers:** rho-providers removes run_codex_oauth_flow, run_xai_oauth_flow, run_openrouter_oauth_flow, the OAuth and Ollama device Browser error variants, start_ollama_device_login's open_browser argument, InteractiveUserAction, InteractiveLogin::user_action, accept_unconfirmed_login and the image_input lookup; start_interactive_login now takes BrowserAvailability (replacing start_interactive_login_with_availability), InteractiveLoginCompletion::Unconfirmed carries an UnconfirmedAuthentication handle to accept, and ModelMetadata gains image_input and reasoning_control. ModelMetadata, ProviderId, ProviderRuntime, ModelSelectionError, CatalogSdkAdapter and the new ReasoningControl are #[non_exhaustive], so downstream code must build ModelMetadata from Default and keep wildcard match arms.
* **subagents:** result.json now writes runtime_session_id and runtime_model instead of claude_session_id and claude_model (old files still read), and Antigravity agent definitions no longer accept the view_file and create_file tool aliases; use read_file and write_file.

### Features

* **acp:** label T3 subagent threads with the per-call model ([#1786](https://github.com/matthewyjiang/rho/issues/1786)) ([d9eafe4](https://github.com/matthewyjiang/rho/commit/d9eafe480d8baa7e02970e75169c219fc4144546))
* **acp:** report and cancel background work over ACP v2 ([#1947](https://github.com/matthewyjiang/rho/issues/1947)) ([bc47bd7](https://github.com/matthewyjiang/rho/commit/bc47bd773a8431638aac618dc558c8b3bfb201fa))
* **acp:** run T3 Code child threads from daemon sessions ([#1750](https://github.com/matthewyjiang/rho/issues/1750)) ([33f646f](https://github.com/matthewyjiang/rho/commit/33f646fb9a069e0e9fdbeabadac440f3c67147e0))
* **acp:** wake T3 Code threads for background results from daemon sessions ([#1755](https://github.com/matthewyjiang/rho/issues/1755)) ([924dd29](https://github.com/matthewyjiang/rho/commit/924dd29647237f786310683dd792a928be01bf90))
* **attach:** answer, steer, and cancel a daemon session's turn from the terminal ([#1727](https://github.com/matthewyjiang/rho/issues/1727)) ([f4fba7e](https://github.com/matthewyjiang/rho/commit/f4fba7e259ce6e6c1ae0a2f64be1bd2733f94bb5))
* **attach:** follow a daemon session's turn over the protocol ([#1726](https://github.com/matthewyjiang/rho/issues/1726)) ([c3bf68e](https://github.com/matthewyjiang/rho/commit/c3bf68e72a65b0b0ddbf72f04ced8b9c2fa25e1e))
* **context:** timestamp user messages and assistant text sent to the model ([#1903](https://github.com/matthewyjiang/rho/issues/1903)) ([39a30ad](https://github.com/matthewyjiang/rho/commit/39a30ad2719f4882988b353a6100bf0f04904a34))
* **daemon:** add the rho daemon and the rho-protocol crate ([#1698](https://github.com/matthewyjiang/rho/issues/1698)) ([e0a4e35](https://github.com/matthewyjiang/rho/commit/e0a4e355e290f7ff3dc1bcb97c9779e8bba9a603))
* **daemon:** catch client and daemon version skew at the handshake, not at the first failed request ([#1784](https://github.com/matthewyjiang/rho/issues/1784)) ([6230b86](https://github.com/matthewyjiang/rho/commit/6230b867f3fc2f30cfa5cc17433bb2acee4810aa))
* **daemon:** clean up merged session worktrees and flag stale ones ([#1933](https://github.com/matthewyjiang/rho/issues/1933)) ([4a57c7d](https://github.com/matthewyjiang/rho/commit/4a57c7de30fc93facbc8269448efe1a1e76df8d9))
* **daemon:** configure a session's model, reasoning, fast mode and permission mode ([#1740](https://github.com/matthewyjiang/rho/issues/1740)) ([a6c9e39](https://github.com/matthewyjiang/rho/commit/a6c9e39f05d7905014456b44cf2ed62941dfbd7a))
* **daemon:** control daemon sessions over MCP and ensure startup ([#1763](https://github.com/matthewyjiang/rho/issues/1763)) ([83d23d1](https://github.com/matthewyjiang/rho/commit/83d23d1c3a073ffbaed8dc8f28ebb0c08f0a383e))
* **daemon:** declare a role and capabilities at the handshake and refuse answers from agents ([#1794](https://github.com/matthewyjiang/rho/issues/1794)) ([b270df3](https://github.com/matthewyjiang/rho/commit/b270df3c7d9cb24b3b4f444725b4f96a56fff740)), closes [#1780](https://github.com/matthewyjiang/rho/issues/1780)
* **daemon:** hold agent-started sessions to the grant they started with ([#1803](https://github.com/matthewyjiang/rho/issues/1803)) ([b2f1748](https://github.com/matthewyjiang/rho/commit/b2f17481cdaf7e92eade6ca0832796bf2b4787f3))
* **daemon:** hold each session's grant on its job record ([#1795](https://github.com/matthewyjiang/rho/issues/1795)) ([a49b012](https://github.com/matthewyjiang/rho/commit/a49b012fa86f0107268108300a3aeb97f3a6793e)), closes [#1780](https://github.com/matthewyjiang/rho/issues/1780)
* **daemon:** host sessions with a durable job registry ([#1712](https://github.com/matthewyjiang/rho/issues/1712)) ([985e9c8](https://github.com/matthewyjiang/rho/commit/985e9c8df206baab73e1c8338502a3238b3d71f8))
* **daemon:** host workflow runs as jobs on the shared agent budget ([#1718](https://github.com/matthewyjiang/rho/issues/1718)) ([34ad7b7](https://github.com/matthewyjiang/rho/commit/34ad7b74855a1901067c57c1b7a2384875e047f8))
* **daemon:** identify turns on the wire and make prompts safe to send again ([#1788](https://github.com/matthewyjiang/rho/issues/1788)) ([4d8e517](https://github.com/matthewyjiang/rho/commit/4d8e5170010b067fc6ae78d99633441d42f6c703))
* **daemon:** keep a session's prompt cache warm from the daemon ([#1878](https://github.com/matthewyjiang/rho/issues/1878)) ([79a6949](https://github.com/matthewyjiang/rho/commit/79a694966933646ab6d3010d855e9eda5f9381bd))
* **daemon:** keep the daemon in step with rho update and rho uninstall ([#1912](https://github.com/matthewyjiang/rho/issues/1912)) ([656b3f3](https://github.com/matthewyjiang/rho/commit/656b3f3b51b189d6ec7211774e8c0a8e0b42f0b9))
* **daemon:** let a session work in its own git worktree ([#1917](https://github.com/matthewyjiang/rho/issues/1917)) ([3431642](https://github.com/matthewyjiang/rho/commit/3431642ed7aa1135de8e533badc7bca6c2238069))
* **daemon:** let clients choose a session's agent, directories, MCP servers and parts ([#1747](https://github.com/matthewyjiang/rho/issues/1747)) ([0d4b7de](https://github.com/matthewyjiang/rho/commit/0d4b7de26d683303f9d6a59fb04ab73d801838a2))
* **daemon:** let rho attach follow a subagent job ([#1896](https://github.com/matthewyjiang/rho/issues/1896)) ([35105b2](https://github.com/matthewyjiang/rho/commit/35105b29444485ff93814b0937baf02058e6493b))
* **daemon:** list, rename and delete sessions ([#1741](https://github.com/matthewyjiang/rho/issues/1741)) ([464f770](https://github.com/matthewyjiang/rho/commit/464f77063a431de09d52d099853bf1c1a16b4a47))
* **daemon:** log in through the daemon and relay prompts to the client ([#1743](https://github.com/matthewyjiang/rho/issues/1743)) ([f158118](https://github.com/matthewyjiang/rho/commit/f15811877996ef7251a7afa754028677226d9d70))
* **daemon:** queue a settings change behind the turn instead of refusing it ([#1744](https://github.com/matthewyjiang/rho/issues/1744)) ([22c0292](https://github.com/matthewyjiang/rho/commit/22c029264d7cb6f65dda415b59a05ae469f6fbc3))
* **daemon:** queue a turn's approvals and questions for any client to answer ([#1719](https://github.com/matthewyjiang/rho/issues/1719)) ([5e7672a](https://github.com/matthewyjiang/rho/commit/5e7672ae142f548d4729c3c0d3d1000d2162da7c))
* **daemon:** read and change settings through the daemon protocol ([#1771](https://github.com/matthewyjiang/rho/issues/1771)) ([479d789](https://github.com/matthewyjiang/rho/commit/479d7890f4928cb097397f51912e086c99cd00a3))
* **daemon:** record who started a session and queue its turns on the shared budget ([fc949a1](https://github.com/matthewyjiang/rho/commit/fc949a1aa4a55d80bb9ef2b305eff09112145adf))
* **daemon:** reopen saved sessions on demand ([#1729](https://github.com/matthewyjiang/rho/issues/1729)) ([42d3c87](https://github.com/matthewyjiang/rho/commit/42d3c87838f761fbc90b204e7b44feaa715f321d))
* **daemon:** report the daemon's credential store and let clients choose it ([#1766](https://github.com/matthewyjiang/rho/issues/1766)) ([b9b0486](https://github.com/matthewyjiang/rho/commit/b9b0486556c39065f25d394976987263a82c72e0))
* **daemon:** restore a conversation tree node in a daemon session ([#1804](https://github.com/matthewyjiang/rho/issues/1804)) ([9f06eba](https://github.com/matthewyjiang/rho/commit/9f06ebab254ab8c987ba9a4b099f891aaa43a709))
* **daemon:** run /compact, /workflow and /agent: in daemon sessions ([#1748](https://github.com/matthewyjiang/rho/issues/1748)) ([d14c9fb](https://github.com/matthewyjiang/rho/commit/d14c9fb56ba0220afa899127ae5f28bd72be8040))
* **daemon:** run a session's CLI agents and workflow runs with its client's environment ([#1735](https://github.com/matthewyjiang/rho/issues/1735)) ([4265791](https://github.com/matthewyjiang/rho/commit/42657918ce8373ccf9492b7424f5eb73cbf6c660))
* **daemon:** run a session's commands with its client's environment ([#1733](https://github.com/matthewyjiang/rho/issues/1733)) ([0833ae2](https://github.com/matthewyjiang/rho/commit/0833ae2a9b11bf3979fb1cbbee47668c3090ed46))
* **daemon:** run a session's MCP servers, hooks, and OpenAPI sources with its client's environment ([#1734](https://github.com/matthewyjiang/rho/issues/1734)) ([20bf354](https://github.com/matthewyjiang/rho/commit/20bf354e3ef7ed09ef18f85ab0d328bc197f784c))
* **daemon:** run the daemon and the daemon TUI on Windows ([#1893](https://github.com/matthewyjiang/rho/issues/1893)) ([3777838](https://github.com/matthewyjiang/rho/commit/37778387e9180448b3098382d2c1bddaf39c049f))
* **daemon:** share one agent budget across sessions and list subagents as child jobs ([#1717](https://github.com/matthewyjiang/rho/issues/1717)) ([77dd2fe](https://github.com/matthewyjiang/rho/commit/77dd2fe6b533234e95da10a2085b15d28f9a410c))
* **daemon:** show cost and tool calls while a response streams ([#1809](https://github.com/matthewyjiang/rho/issues/1809)) ([b15909e](https://github.com/matthewyjiang/rho/commit/b15909ed44039d95b9f7ea94493fe42dd112ca84))
* **daemon:** sign the daemon in and out over its socket and let every session follow credential writes ([#1737](https://github.com/matthewyjiang/rho/issues/1737)) ([f0ad271](https://github.com/matthewyjiang/rho/commit/f0ad2710fa6ce454aba211e7fd90b667a36c6fbf))
* **daemon:** stream session events to attached clients ([#1715](https://github.com/matthewyjiang/rho/issues/1715)) ([198bfa3](https://github.com/matthewyjiang/rho/commit/198bfa3a334f5a71e5d41b88ea9828d060ea2bf5))
* **daemon:** take a subagent's question whether or not a turn runs ([#1838](https://github.com/matthewyjiang/rho/issues/1838)) ([abb432c](https://github.com/matthewyjiang/rho/commit/abb432c89cd835401344f879ee0f70cecc4dc115))
* **daemon:** take feedback with a plan approval ([#1811](https://github.com/matthewyjiang/rho/issues/1811)) ([8ce524b](https://github.com/matthewyjiang/rho/commit/8ce524bf87cf79cc31cdcf0d561bef28ce4e85f6))
* **daemon:** take workspace checkpoints and rewind in a daemon session ([#1806](https://github.com/matthewyjiang/rho/issues/1806)) ([115c679](https://github.com/matthewyjiang/rho/commit/115c67932c70c90da8f3b3e60b6e783eafe442b3))
* **daemon:** tell a client at rho/hello when the daemon is another build ([#1887](https://github.com/matthewyjiang/rho/issues/1887)) ([79b8be5](https://github.com/matthewyjiang/rho/commit/79b8be5b2babfd65d94d1e4fd0db5d2911c743b0))
* **daemon:** tell clients how each turn ended ([#1723](https://github.com/matthewyjiang/rho/issues/1723)) ([75362cc](https://github.com/matthewyjiang/rho/commit/75362cc94be9a02a036df8f79a2d56069a86d2be))
* **daemon:** time out questions with their fallback answers ([#1722](https://github.com/matthewyjiang/rho/issues/1722)) ([613022e](https://github.com/matthewyjiang/rho/commit/613022e50f479b0035fa27f0ab76f30b93569ec9))
* **daemon:** unload idle sessions ([#1731](https://github.com/matthewyjiang/rho/issues/1731)) ([b7eb939](https://github.com/matthewyjiang/rho/commit/b7eb939d449103c8a11861d5c66043209a7bc94c))
* **daemon:** upgrade the daemon in place without interrupting work ([#1772](https://github.com/matthewyjiang/rho/issues/1772)) ([341efb4](https://github.com/matthewyjiang/rho/commit/341efb4c13228546dbd593f0b73898fea8e3831f))
* **doctor:** show why the daemon is unreachable or behaves differently ([#1805](https://github.com/matthewyjiang/rho/issues/1805)) ([30ced27](https://github.com/matthewyjiang/rho/commit/30ced27e5d6bea93db49379a7c84c227de0d9ab0))
* drop computer use ([#1738](https://github.com/matthewyjiang/rho/issues/1738)) ([4ba3648](https://github.com/matthewyjiang/rho/commit/4ba36487c5d5c2ef3b37a89f212f8ce1e7effe35))
* **hooks:** show hooks the command the model requested when rtk rewrites it ([#1892](https://github.com/matthewyjiang/rho/issues/1892)) ([e2e01bd](https://github.com/matthewyjiang/rho/commit/e2e01bd35afe50f558efc5affae8fa0d8fe20712))
* **hooks:** tell hooks when a turn waits for input ([#1721](https://github.com/matthewyjiang/rho/issues/1721)) ([2258360](https://github.com/matthewyjiang/rho/commit/225836085c0b0cb3640b25fbd9fb64b00a83f422))
* **mcp:** add a read-only scope to rho mcp serve over stdio ([#1911](https://github.com/matthewyjiang/rho/issues/1911)) ([1b8cd4b](https://github.com/matthewyjiang/rho/commit/1b8cd4b0fa4d624191c7edbb1315cb7b89cc5e63))
* **mcp:** add authenticated HTTP access and service examples ([#1764](https://github.com/matthewyjiang/rho/issues/1764)) ([54817ee](https://github.com/matthewyjiang/rho/commit/54817ee3e5216a5ae36929f99ea4704d1956df08))
* **permissions:** show the auto classifier the command the model requested when rtk rewrites it ([#1894](https://github.com/matthewyjiang/rho/issues/1894)) ([01d5953](https://github.com/matthewyjiang/rho/commit/01d595314633578d1d24c674f1dcf016ba1ec68d))
* **protocol:** carry cost, titles, compactions and rich prompt content in daemon sessions ([#1739](https://github.com/matthewyjiang/rho/issues/1739)) ([bf6261a](https://github.com/matthewyjiang/rho/commit/bf6261afa7941b122c245c33fdfc5d6b338054f5))
* **protocol:** identify steers on the wire and let clients withdraw them ([#1756](https://github.com/matthewyjiang/rho/issues/1756)) ([23c8e7f](https://github.com/matthewyjiang/rho/commit/23c8e7f1ba2d525796a9a9f775b40414f587176c))
* **protocol:** let frontends find and start the daemon, and default unserved Service methods ([#1928](https://github.com/matthewyjiang/rho/issues/1928)) ([0dbff61](https://github.com/matthewyjiang/rho/commit/0dbff614fb19cc1a9d59573dbd3624050a5b7b03))
* **protocol:** list each job's title, model, cost, and open prompts ([#1897](https://github.com/matthewyjiang/rho/issues/1897)) ([934d5cd](https://github.com/matthewyjiang/rho/commit/934d5cd25bb9e003822a101d78dbb602b7e9e34d))
* **protocol:** send the TUI's tool cards on daemon tool calls ([#1754](https://github.com/matthewyjiang/rho/issues/1754)) ([9691ca0](https://github.com/matthewyjiang/rho/commit/9691ca0de58a11e6352e5e2a940ac9e56a48fc7e))
* **providers:** add Mistral AI, with one picker row per model across aliased ids ([#1742](https://github.com/matthewyjiang/rho/issues/1742)) ([ec15d36](https://github.com/matthewyjiang/rho/commit/ec15d36ec68ff07774de3edfb9bcc4134ea7db6c))
* **rho-protocol:** serve a connection's requests concurrently ([#1710](https://github.com/matthewyjiang/rho/issues/1710)) ([81f5e0a](https://github.com/matthewyjiang/rho/commit/81f5e0ae3e9d3875a3d862650f2aa7f0580312f5))
* **run:** start a run in the daemon with rho run --detach ([#1728](https://github.com/matthewyjiang/rho/issues/1728)) ([8f3e7e9](https://github.com/matthewyjiang/rho/commit/8f3e7e91af02a4ddde0010e285a5d76946319447))
* **run:** stream the daemon protocol's session events as JSONL ([#1724](https://github.com/matthewyjiang/rho/issues/1724)) ([f977570](https://github.com/matthewyjiang/rho/commit/f977570bf501ff8e4bbeb199c1bc08daeecbaa5d))
* **sdk:** add a session-control capability for acting on other sessions ([91b250f](https://github.com/matthewyjiang/rho/commit/91b250f5cfdabbd2e478d4067a299acb861de566))
* **session:** refuse a session another Rho process has open ([#1711](https://github.com/matthewyjiang/rho/issues/1711)) ([a58c159](https://github.com/matthewyjiang/rho/commit/a58c1592d76235f395206b896858314e611b4251))
* **sessions:** start and drive daemon sessions from the native sessions tool ([#1783](https://github.com/matthewyjiang/rho/issues/1783)) ([c4e7a22](https://github.com/matthewyjiang/rho/commit/c4e7a22002857db5ded6916123a3fbad05602987))
* **tui:** add /jobs to watch and control every daemon job across projects ([#1898](https://github.com/matthewyjiang/rho/issues/1898)) ([eec48a8](https://github.com/matthewyjiang/rho/commit/eec48a81a1837bb6f9b9c0b72214b0b7e5d7e185))
* **tui:** add directories, read context and hooks reports, and refresh models on the daemon ([#1798](https://github.com/matthewyjiang/rho/issues/1798)) ([679e0cf](https://github.com/matthewyjiang/rho/commit/679e0cfccede134dd20004b04c335e0ced50d369))
* **tui:** answer daemon input requests in the TUI's approval and questionnaire prompts ([#1759](https://github.com/matthewyjiang/rho/issues/1759)) ([dc12f8d](https://github.com/matthewyjiang/rho/commit/dc12f8dc96d7b39f3d0f45fc7a9829106a30745b))
* **tui:** apply --auth, --no-save and --agent on resume to a daemon session ([#1807](https://github.com/matthewyjiang/rho/issues/1807)) ([a08a0db](https://github.com/matthewyjiang/rho/commit/a08a0dbfa9fd7e3410868834b35b788acc34b3bc))
* **tui:** attach MCP resources and complete prompt arguments in daemon sessions ([#1870](https://github.com/matthewyjiang/rho/issues/1870)) ([f84b70a](https://github.com/matthewyjiang/rho/commit/f84b70ae747ce11f0f49804553fb0b0f1e28a7ad))
* **tui:** change settings and the advisor through the daemon ([#1774](https://github.com/matthewyjiang/rho/issues/1774)) ([b300283](https://github.com/matthewyjiang/rho/commit/b3002834ecbc166a01bd78e2eded3c9016201420))
* **tui:** configure daemon sessions, show their spend and title, and gate unported commands ([#1760](https://github.com/matthewyjiang/rho/issues/1760)) ([63174f2](https://github.com/matthewyjiang/rho/commit/63174f2f4e5fde6d9d84c740780b39a48cb9d891))
* **tui:** cycle reasoning from the statusline and join provider and model into one target ([#1840](https://github.com/matthewyjiang/rho/issues/1840)) ([067c1a2](https://github.com/matthewyjiang/rho/commit/067c1a24d8e8e094500924be6aff82f2b0fa2bf2))
* **tui:** delete sessions the daemon holds through the daemon ([#1816](https://github.com/matthewyjiang/rho/issues/1816)) ([e347fbd](https://github.com/matthewyjiang/rho/commit/e347fbd4961d334a64510538932154043bd824e9))
* **tui:** delete the in-process TUI ([#1904](https://github.com/matthewyjiang/rho/issues/1904)) ([933854d](https://github.com/matthewyjiang/rho/commit/933854d5d01916818312d8d9478ee33bedd296f9))
* **tui:** end a daemon turn while its subagents run and deliver their results when idle ([#1836](https://github.com/matthewyjiang/rho/issues/1836)) ([3134b0d](https://github.com/matthewyjiang/rho/commit/3134b0db9ac5769c0e375fef964d9a067b003f57))
* **tui:** end a daemon turn while its workflow runs and deliver the result when idle ([#1825](https://github.com/matthewyjiang/rho/issues/1825)) ([a8b7141](https://github.com/matthewyjiang/rho/commit/a8b7141dd498b5bd49bc0e065edf05c29bb1f48a))
* **tui:** follow daemon sessions in the TUI behind RHO_TUI_DAEMON ([#1757](https://github.com/matthewyjiang/rho/issues/1757)) ([b9564c6](https://github.com/matthewyjiang/rho/commit/b9564c69df91f4f6f519c60161e86b25410f0e84))
* **tui:** give a daemon session the in-process palette and command replies ([#1815](https://github.com/matthewyjiang/rho/issues/1815)) ([9504c3c](https://github.com/matthewyjiang/rho/commit/9504c3c41e2ac938d1a96d6974b86e431dbc7d1c))
* **tui:** make the daemon-backed TUI the default on Linux and macOS ([#1890](https://github.com/matthewyjiang/rho/issues/1890)) ([f27fe2b](https://github.com/matthewyjiang/rho/commit/f27fe2b28b4819835a710107313f6127b9082a8c))
* **tui:** match in-process model switching on a daemon session ([#1824](https://github.com/matthewyjiang/rho/issues/1824)) ([f90d2ef](https://github.com/matthewyjiang/rho/commit/f90d2ef1656de429d28adbcb15f045f3eb332001))
* **tui:** name models by their catalog display name in TUI chrome ([#1832](https://github.com/matthewyjiang/rho/issues/1832)) ([6fbc42c](https://github.com/matthewyjiang/rho/commit/6fbc42cfc33a2b532e8341efa122e13576b52a00))
* **tui:** reattach a lagged daemon session, and offer to resume a new one on exit ([#1761](https://github.com/matthewyjiang/rho/issues/1761)) ([7494490](https://github.com/matthewyjiang/rho/commit/7494490fc4243b05c0af5aa413ae33658d2c3d93))
* **tui:** reconnect the daemon-hosted TUI across a daemon restart ([#1773](https://github.com/matthewyjiang/rho/issues/1773)) ([fe80dd1](https://github.com/matthewyjiang/rho/commit/fe80dd128b3b3416fbb5461a4ddfa80b96ea64f2))
* **tui:** remember instructions, title sessions, and run shell commands in daemon sessions ([#1791](https://github.com/matthewyjiang/rho/issues/1791)) ([d783c45](https://github.com/matthewyjiang/rho/commit/d783c457f4cf21f90c87d0ab67db410fc3c5a5e1))
* **tui:** report a daemon session's MCP servers in /doctor ([#1839](https://github.com/matthewyjiang/rho/issues/1839)) ([bd21611](https://github.com/matthewyjiang/rho/commit/bd21611919af2a0ad3bdd66d8cf0572b851ec5aa))
* **tui:** run /goal and /mcp against the daemon session ([#1762](https://github.com/matthewyjiang/rho/issues/1762)) ([57d735e](https://github.com/matthewyjiang/rho/commit/57d735eea68b25ba5598900e37da84675690d6ee))
* **tui:** run first-run setup and the signed-out state on a daemon session ([#1813](https://github.com/matthewyjiang/rho/issues/1813)) ([3d6247d](https://github.com/matthewyjiang/rho/commit/3d6247d70c583a8af9bca2c70a7a1a8934d7340e))
* **tui:** run skill commands in a daemon session as in process ([#1828](https://github.com/matthewyjiang/rho/issues/1828)) ([c2a01a0](https://github.com/matthewyjiang/rho/commit/c2a01a0b4e5c1c984fea00642664a03cfba4212a))
* **tui:** run the workflow hub and codemode through the daemon ([#1802](https://github.com/matthewyjiang/rho/issues/1802)) ([396b417](https://github.com/matthewyjiang/rho/commit/396b4179614e8ecc443d6c8c02b06481d824efb0))
* **tui:** send prompts, steers and cancels to the followed daemon session ([#1758](https://github.com/matthewyjiang/rho/issues/1758)) ([19d2d0c](https://github.com/matthewyjiang/rho/commit/19d2d0c09b582902bc9f6656d4b33cea0afd2acc))
* **tui:** show a daemon session's processes on the rail and in peek ([#1853](https://github.com/matthewyjiang/rho/issues/1853)) ([e34c49f](https://github.com/matthewyjiang/rho/commit/e34c49fb2d08ea09ac354f266dcaa84112bfc2da))
* **tui:** show a daemon session's subagents, answer their questions, and manage agents ([#1793](https://github.com/matthewyjiang/rho/issues/1793)) ([42289f0](https://github.com/matthewyjiang/rho/commit/42289f07a00c491e9f5463ed7f9bb79c2579a7fd))
* **tui:** show compaction on a daemon session as in process ([#1834](https://github.com/matthewyjiang/rho/issues/1834)) ([6ecc03d](https://github.com/matthewyjiang/rho/commit/6ecc03d3cf05b690edf69d657e356bba03602707))
* **tui:** show MCP startup on a daemon session as in process ([#1830](https://github.com/matthewyjiang/rho/issues/1830)) ([7010775](https://github.com/matthewyjiang/rho/commit/701077590ced98941ff4ca791647037588583a89))
* **tui:** show provider retries, hosted searches and diagnostics on a daemon session ([#1829](https://github.com/matthewyjiang/rho/issues/1829)) ([6c21ce7](https://github.com/matthewyjiang/rho/commit/6c21ce72e4f89f43b9e0e44d9b475350fa1c4a57))
* **tui:** show the 2.x config upgrade once in the TUI, not just on stderr ([#1930](https://github.com/matthewyjiang/rho/issues/1930)) ([7c84788](https://github.com/matthewyjiang/rho/commit/7c84788b0054bfc092f1d1f7132043b2bdf30783))
* **tui:** show the daemon's health in /doctor ([#1932](https://github.com/matthewyjiang/rho/issues/1932)) ([a5af242](https://github.com/matthewyjiang/rho/commit/a5af242a66633447d24d1b2a002baed3367e7e13))
* **tui:** sign in and out through the daemon ([#1799](https://github.com/matthewyjiang/rho/issues/1799)) ([113c91a](https://github.com/matthewyjiang/rho/commit/113c91ab6644808a9c1ee17fe3969aa2739223c9))
* **tui:** start, resume, and pick daemon sessions without leaving the TUI ([#1792](https://github.com/matthewyjiang/rho/issues/1792)) ([fcc3225](https://github.com/matthewyjiang/rho/commit/fcc3225807d13f6dabdc0cc54dc54d9dc91696fa))
* **tui:** stream a daemon turn's text through the output stream ([#1814](https://github.com/matthewyjiang/rho/issues/1814)) ([5466f41](https://github.com/matthewyjiang/rho/commit/5466f41ae6505f9857c4de12ea295f859a82a888))


### Bug Fixes

* **acp:** close reattached v2 turns and keep approval titles ([#1922](https://github.com/matthewyjiang/rho/issues/1922)) ([e5a95a7](https://github.com/matthewyjiang/rho/commit/e5a95a7f104f6088c144f519d37db8108cf29c9b))
* **acp:** replay reasoning and tool calls as they streamed live ([#1694](https://github.com/matthewyjiang/rho/issues/1694)) ([009dde0](https://github.com/matthewyjiang/rho/commit/009dde0b193f117cdeca2025ce968bc416575899))
* **acp:** send 1-based tool-call location lines on v1 ([#1888](https://github.com/matthewyjiang/rho/issues/1888)) ([eb17abb](https://github.com/matthewyjiang/rho/commit/eb17abb9130057fe244c73b05483c4fef551a612))
* **acp:** title process calls with the command they start ([#1790](https://github.com/matthewyjiang/rho/issues/1790)) ([c35dd43](https://github.com/matthewyjiang/rho/commit/c35dd4371e604e326a4d17acd0e19f48872f3c10))
* **advisor:** advise on a custom provider added after a daemon session opened ([#1924](https://github.com/matthewyjiang/rho/issues/1924)) ([76871ac](https://github.com/matthewyjiang/rho/commit/76871ac3596ec67dab677d415318b213d9412fe1))
* **claude:** accept /usage panels without a 5-hour session window ([#1831](https://github.com/matthewyjiang/rho/issues/1831)) ([c45747b](https://github.com/matthewyjiang/rho/commit/c45747be8d62370f2f626e30d34a7448176036fe))
* **compaction:** collect follow-up metrics in daemon sessions ([#1914](https://github.com/matthewyjiang/rho/issues/1914)) ([8c5d9a9](https://github.com/matthewyjiang/rho/commit/8c5d9a950c776edd09e02234899da69595f67961))
* **config:** upgrade a 2.x config.toml at startup ([#1822](https://github.com/matthewyjiang/rho/issues/1822)) ([281a31a](https://github.com/matthewyjiang/rho/commit/281a31a5182fe1dd0326c473d175757160db7c59))
* **context:** stamp user messages with only their own send time ([#1906](https://github.com/matthewyjiang/rho/issues/1906)) ([bf3af5b](https://github.com/matthewyjiang/rho/commit/bf3af5b787bcd5753479e655303eaeb4d9c55645)), closes [#1903](https://github.com/matthewyjiang/rho/issues/1903)
* **daemon:** a new session fails clearly on a broken config.toml instead of opening on stale settings ([#1937](https://github.com/matthewyjiang/rho/issues/1937)) ([5b107f4](https://github.com/matthewyjiang/rho/commit/5b107f46c463d9af4c3f0e29988f1dc7ecef953b))
* **daemon:** a provider added or edited mid-session reaches loaded sessions at their next turn ([#1929](https://github.com/matthewyjiang/rho/issues/1929)) ([f2e5431](https://github.com/matthewyjiang/rho/commit/f2e5431f07d1779e822296d6c56b501637b1928e))
* **daemon:** clean up squash- and rebase-merged session worktrees ([#1938](https://github.com/matthewyjiang/rho/issues/1938)) ([1dcbe02](https://github.com/matthewyjiang/rho/commit/1dcbe024a1f7c8b7c364b0bc7806d2de5719959e))
* **daemon:** cut a loaded session's memory from 7x its content to under 2x ([#1935](https://github.com/matthewyjiang/rho/issues/1935)) ([8bb80e5](https://github.com/matthewyjiang/rho/commit/8bb80e58d46a849353fb1999d8f2093d9cb95adc)), closes [#1927](https://github.com/matthewyjiang/rho/issues/1927)
* **daemon:** discard unsaved sessions nobody follows ([#1753](https://github.com/matthewyjiang/rho/issues/1753)) ([8b676e3](https://github.com/matthewyjiang/rho/commit/8b676e3c886c50a3e77360aa8db8b7c19eccc07e))
* **daemon:** end an unreachable provider's turn with one clear error ([#1913](https://github.com/matthewyjiang/rho/issues/1913)) ([5a2f4c7](https://github.com/matthewyjiang/rho/commit/5a2f4c7503b79fece7646a8f3d29b7e10d801bbf))
* **daemon:** give each session its own client's credentials ([#1787](https://github.com/matthewyjiang/rho/issues/1787)) ([517312a](https://github.com/matthewyjiang/rho/commit/517312ac71c9571c8e9ae61afe718191e1ef0dd8)), closes [#1779](https://github.com/matthewyjiang/rho/issues/1779)
* **daemon:** have a goal wait for its subagents before it retries or is judged ([#1846](https://github.com/matthewyjiang/rho/issues/1846)) ([a40975e](https://github.com/matthewyjiang/rho/commit/a40975e8eab193a09d07010dd6c1157033ba2cda))
* **daemon:** keep each client's Ollama device key in its own directory ([#1800](https://github.com/matthewyjiang/rho/issues/1800)) ([ac7f33e](https://github.com/matthewyjiang/rho/commit/ac7f33e14a713f6415636afcb6393a444fbac2a3)), closes [#1789](https://github.com/matthewyjiang/rho/issues/1789)
* **daemon:** log an authentication failure's provider diagnostic ([#1833](https://github.com/matthewyjiang/rho/issues/1833)) ([baa62fd](https://github.com/matthewyjiang/rho/commit/baa62fdb3cc86a46917e784323e7079eb6a6979b))
* **daemon:** name the prompt file of a model switched to before the first prompt ([#1843](https://github.com/matthewyjiang/rho/issues/1843)) ([78d0d76](https://github.com/matthewyjiang/rho/commit/78d0d765d60cba35a5606285a6cc55fa1da63b21))
* **daemon:** open a session in auto without a classifier model, as in process ([#1866](https://github.com/matthewyjiang/rho/issues/1866)) ([3032a66](https://github.com/matthewyjiang/rho/commit/3032a6694b38e698e8a7510da8a5790802e039a3))
* **daemon:** rho attach shows idle after tree restore ([#1859](https://github.com/matthewyjiang/rho/issues/1859)) ([9476581](https://github.com/matthewyjiang/rho/commit/9476581a77dd93e9e5d1f69d41a432957b2d6c72))
* **daemon:** run fixture tool turns on a daemon session as in process ([#1849](https://github.com/matthewyjiang/rho/issues/1849)) ([c8b6745](https://github.com/matthewyjiang/rho/commit/c8b6745dfb8d0b3271a26ad6867760d5e2425464))
* **daemon:** show context and spend as soon as a client attaches ([#1920](https://github.com/matthewyjiang/rho/issues/1920)) ([92056f1](https://github.com/matthewyjiang/rho/commit/92056f1e958a450081fdf3429f41033f31adfc61))
* **daemon:** sign in on a headless machine and pick up logins from other processes ([#1801](https://github.com/matthewyjiang/rho/issues/1801)) ([f6bac82](https://github.com/matthewyjiang/rho/commit/f6bac828a1622d50dcf61434aae864e45eaafe1e))
* **daemon:** start a hub workflow without saving its prompt as a user message ([#1873](https://github.com/matthewyjiang/rho/issues/1873)) ([8029034](https://github.com/matthewyjiang/rho/commit/8029034d9655b18046a68f4cfa4b5c1b4c278761))
* **daemon:** start the daemon in its own systemd scope, not the client's unit ([#1925](https://github.com/matthewyjiang/rho/issues/1925)) ([5e3ea37](https://github.com/matthewyjiang/rho/commit/5e3ea37c1bd08abd78f5fe9067a52d76461c62aa))
* **daemon:** stop the first client deciding project trust for every session ([#1785](https://github.com/matthewyjiang/rho/issues/1785)) ([97864fa](https://github.com/matthewyjiang/rho/commit/97864fabac34cd49b3380470c5255d8cce2a68f5))
* **hooks:** let a rho a hook runs reach its session's daemon ([#1923](https://github.com/matthewyjiang/rho/issues/1923)) ([3ceb57b](https://github.com/matthewyjiang/rho/commit/3ceb57bc03a9d65b48b57c82397b62d13c23866e))
* **mcp:** hold delegated sessions to the caller's depth and token scope ([#1775](https://github.com/matthewyjiang/rho/issues/1775)) ([88e41d8](https://github.com/matthewyjiang/rho/commit/88e41d8b08f6f747a57b25af35713922457c0efe)), closes [#1765](https://github.com/matthewyjiang/rho/issues/1765)
* **mcp:** let a rho session's stdio rho mcp serve reach its own daemon ([#1918](https://github.com/matthewyjiang/rho/issues/1918)) ([fe33adf](https://github.com/matthewyjiang/rho/commit/fe33adf9a5a265a3c04d92c1670781eed2e90945))
* **providers:** title, compact, and advise on custom providers in daemon sessions ([#1919](https://github.com/matthewyjiang/rho/issues/1919)) ([9556dca](https://github.com/matthewyjiang/rho/commit/9556dca4e5ef8d052cde34f133c867c67b4584dc))
* **tui:** announce a daemon model switch whose request finishes before its options show ([#1885](https://github.com/matthewyjiang/rho/issues/1885)) ([ce12104](https://github.com/matthewyjiang/rho/commit/ce12104631edceb5d6615885e4097def818a16e1))
* **tui:** ask before a daemon session omits provider-native context ([#1858](https://github.com/matthewyjiang/rho/issues/1858)) ([cb55f47](https://github.com/matthewyjiang/rho/commit/cb55f4733474aa348313768710acc26f8babb603))
* **tui:** close the Bugbot follow-ups on the daemon TUI ([#1823](https://github.com/matthewyjiang/rho/issues/1823)) ([5b7d777](https://github.com/matthewyjiang/rho/commit/5b7d7771137772bb34cd9c45ca406530a4e10eba))
* **tui:** count a daemon session's finished subagent cost ([#1861](https://github.com/matthewyjiang/rho/issues/1861)) ([79bafed](https://github.com/matthewyjiang/rho/commit/79bafed4c9a065fde260f7f8be694ec34c119e69))
* **tui:** dismiss only a subagent's question on Esc while the parent turn runs ([#1860](https://github.com/matthewyjiang/rho/issues/1860)) ([7daaefc](https://github.com/matthewyjiang/rho/commit/7daaefc30b286831a360280accd3e3053216f2ee))
* **tui:** drop a daemon session's finished workflow row and the hub's prompt row ([#1854](https://github.com/matthewyjiang/rho/issues/1854)) ([78008df](https://github.com/matthewyjiang/rho/commit/78008dfaba9ffb516f1b4cdb731d306f793852bf))
* **tui:** hold a daemon session's Ollama device login until Enter ([#1827](https://github.com/matthewyjiang/rho/issues/1827)) ([8b60c7c](https://github.com/matthewyjiang/rho/commit/8b60c7c24f2e770bc9518d804b404e5fad074600))
* **tui:** hold a daemon session's prompt while its OpenAPI sources load ([#1864](https://github.com/matthewyjiang/rho/issues/1864)) ([9b48ec9](https://github.com/matthewyjiang/rho/commit/9b48ec95c7df26d9df3e1c0bae638b8b503893d5))
* **tui:** hold a daemon session's template prompt expanded while signed out ([#1857](https://github.com/matthewyjiang/rho/issues/1857)) ([c92b149](https://github.com/matthewyjiang/rho/commit/c92b149797c4435c605a764382728ef0622f20a3))
* **tui:** hold a daemon session's workflow launch and post-restart prompt while MCP connects ([#1847](https://github.com/matthewyjiang/rho/issues/1847)) ([f242719](https://github.com/matthewyjiang/rho/commit/f242719ff0f766703ca5f30eea430b724bccb904))
* **tui:** keep a daemon session's finished workflow row until its result is delivered ([#1872](https://github.com/matthewyjiang/rho/issues/1872)) ([73f6488](https://github.com/matthewyjiang/rho/commit/73f648815f961d67e1f113aec9614bc196f9ab1f))
* **tui:** keep a reopened daemon turn's clock and show waiting for provider ([#1886](https://github.com/matthewyjiang/rho/issues/1886)) ([762186b](https://github.com/matthewyjiang/rho/commit/762186b03dd38255deb0e224408f8555ed2aabee))
* **tui:** keep a reopened session's first frame and input clean on windows ([#1931](https://github.com/matthewyjiang/rho/issues/1931)) ([2e310bb](https://github.com/matthewyjiang/rho/commit/2e310bb3b7b41ac18323dbb5e24d57615d391974))
* **tui:** keep an approved plan's mode over a queued daemon mode change ([#1826](https://github.com/matthewyjiang/rho/issues/1826)) ([d5fb96f](https://github.com/matthewyjiang/rho/commit/d5fb96f5de45c0279bcc21b8257daf38f0f5b2fe))
* **tui:** line up each /info section's values in one column ([#1926](https://github.com/matthewyjiang/rho/issues/1926)) ([4cbe83c](https://github.com/matthewyjiang/rho/commit/4cbe83c81d3163684998da1acb97c86fa0c0a6ce))
* **tui:** match in process when a daemon session's compaction fails ([#1877](https://github.com/matthewyjiang/rho/issues/1877)) ([e2660a4](https://github.com/matthewyjiang/rho/commit/e2660a4aaa7c1ddc5c7fc099ce7d0969cda667a7))
* **tui:** offer compact, then continue on a daemon session's resume handoff ([#1871](https://github.com/matthewyjiang/rho/issues/1871)) ([578f815](https://github.com/matthewyjiang/rho/commit/578f8156368039d65b5f5a497a73f7c15157ed0f))
* **tui:** open each new daemon session on config.toml as it is then ([#1939](https://github.com/matthewyjiang/rho/issues/1939)) ([c57b83c](https://github.com/matthewyjiang/rho/commit/c57b83c7e533a33317ec5ccdecedd2c126d5346b))
* **tui:** open the daemon session with the first prompt, not at launch ([#1936](https://github.com/matthewyjiang/rho/issues/1936)) ([cfe3275](https://github.com/matthewyjiang/rho/commit/cfe3275cf9419426b713e43530428a89c1970526))
* **tui:** report a daemon questionnaire cancel as in process ([#1856](https://github.com/matthewyjiang/rho/issues/1856)) ([c8c8099](https://github.com/matthewyjiang/rho/commit/c8c8099abb795c31cfcbcd9e398cce164f12979f))
* **tui:** show a daemon turn reopened mid-reply as responding ([#1848](https://github.com/matthewyjiang/rho/issues/1848)) ([c5875ec](https://github.com/matthewyjiang/rho/commit/c5875ecc710d804a0a49013436b73adc22966320))
* **tui:** start a daemon session signed out when its saved model has no login ([#1835](https://github.com/matthewyjiang/rho/issues/1835)) ([71db3f0](https://github.com/matthewyjiang/rho/commit/71db3f078ae0f3e8b0ae5d18f15b57876ba54d11))
* **tui:** start a daemon session's MCP servers only in the daemon ([#1845](https://github.com/matthewyjiang/rho/issues/1845)) ([4243938](https://github.com/matthewyjiang/rho/commit/42439380a0b42558477a2738b10492d702e4428e))
* **tui:** stop long /info labels running into their values ([#1921](https://github.com/matthewyjiang/rho/issues/1921)) ([124cc08](https://github.com/matthewyjiang/rho/commit/124cc08f0238f8db220b24fe5cab2c7f1aa688b8))
* **workflow:** let the workflow tool read workspace sources on Windows ([#1910](https://github.com/matthewyjiang/rho/issues/1910)) ([56c12e8](https://github.com/matthewyjiang/rho/commit/56c12e859c4f7010fcd2ce1fc5aeb24f4604353e))
* **workflow:** reject command workflows at plan time where commands can't launch ([#1767](https://github.com/matthewyjiang/rho/issues/1767)) ([b3e20fa](https://github.com/matthewyjiang/rho/commit/b3e20fa7fecc0c59b5adbb55f0cb463e801c4fb1)), closes [#1736](https://github.com/matthewyjiang/rho/issues/1736)


### Performance Improvements

* **sdk:** share message content between copies of a history ([#1934](https://github.com/matthewyjiang/rho/issues/1934)) ([b80ba7c](https://github.com/matthewyjiang/rho/commit/b80ba7c3d42494d385ee677cf56c5f4ad120f14e))


### Code Refactoring

* **providers:** remove legacy login apis and fold model metadata sidecars ([#1689](https://github.com/matthewyjiang/rho/issues/1689)) ([01d1f07](https://github.com/matthewyjiang/rho/commit/01d1f079f002a47295267bcd8609977dee2d8d90)), closes [#1683](https://github.com/matthewyjiang/rho/issues/1683)
* **sdk:** carry tool outcomes and images on tool results ([#1693](https://github.com/matthewyjiang/rho/issues/1693)) ([4d52a30](https://github.com/matthewyjiang/rho/commit/4d52a30c553665ebeeeff61a70906afd206fc413))
* **sdk:** collapse provider turn methods and finish builder renames ([#1691](https://github.com/matthewyjiang/rho/issues/1691)) ([233e1f9](https://github.com/matthewyjiang/rho/commit/233e1f92be1f556c3469b9f8ead1447ee9e10579))
* **sdk:** mark host-facing sdk enums non-exhaustive ([#1687](https://github.com/matthewyjiang/rho/issues/1687)) ([3bac6f5](https://github.com/matthewyjiang/rho/commit/3bac6f582ffbce71703e66b176163d5017ff92ab))
* **sdk:** type compaction summaries, model context, and stop reasons in history ([#1695](https://github.com/matthewyjiang/rho/issues/1695)) ([4f44921](https://github.com/matthewyjiang/rho/commit/4f4492157a2835077b131a1ec719faae79f51bc8))
* **subagents:** name result.json session fields after the runtime, not claude ([#1688](https://github.com/matthewyjiang/rho/issues/1688)) ([03ed25f](https://github.com/matthewyjiang/rho/commit/03ed25f7d1cef193286b859e864c71834ff0df1b)), closes [#1678](https://github.com/matthewyjiang/rho/issues/1678)
* **tools:** remove the hashline edit format and the legacy rtk api ([#1692](https://github.com/matthewyjiang/rho/issues/1692)) ([f766d90](https://github.com/matthewyjiang/rho/commit/f766d90d46a7c614b2fc49d097e4ec9ef33680f1)), closes [#1684](https://github.com/matthewyjiang/rho/issues/1684)
* **workflow:** drop v1 workflow stores and compat json fields ([#1690](https://github.com/matthewyjiang/rho/issues/1690)) ([ed16175](https://github.com/matthewyjiang/rho/commit/ed16175813d47c6408ec4a2924ee4d1f43572220)), closes [#1677](https://github.com/matthewyjiang/rho/issues/1677)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 2.28.0 to 3.0.1
    * rho-protocol bumped from 0.1.0 to 1.0.0

## [2.34.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.33.1...rho-coding-agent-v2.34.0) (2026-11-10)


### Features

* **acp:** label T3 subagent threads with the per-call model ([#1786](https://github.com/matthewyjiang/rho/issues/1786)) ([d9eafe4](https://github.com/matthewyjiang/rho/commit/d9eafe480d8baa7e02970e75169c219fc4144546))
* **providers:** add Mistral AI, with one picker row per model across aliased ids ([#1742](https://github.com/matthewyjiang/rho/issues/1742)) ([ec15d36](https://github.com/matthewyjiang/rho/commit/ec15d36ec68ff07774de3edfb9bcc4134ea7db6c))


### Bug Fixes

* **acp:** title process calls with the command they start ([#1790](https://github.com/matthewyjiang/rho/issues/1790)) ([c35dd43](https://github.com/matthewyjiang/rho/commit/c35dd4371e604e326a4d17acd0e19f48872f3c10))

## [2.33.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.33.0...rho-coding-agent-v2.33.1) (2026-11-06)


### Bug Fixes

* **acp:** replay reasoning and tool calls as they streamed live ([#1694](https://github.com/matthewyjiang/rho/issues/1694)) ([009dde0](https://github.com/matthewyjiang/rho/commit/009dde0b193f117cdeca2025ce968bc416575899))

## [2.33.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.32.3...rho-coding-agent-v2.33.0) (2026-11-05)


### Features

* **acp:** enable v2 for T3 Code sessions ([#1642](https://github.com/matthewyjiang/rho/issues/1642)) ([8c97a22](https://github.com/matthewyjiang/rho/commit/8c97a22758ae27a5d9f1fd952ceda92e87edfab3))
* **acp:** sign in with oauth and api keys from the host, no terminal needed ([#1653](https://github.com/matthewyjiang/rho/issues/1653)) ([87913a6](https://github.com/matthewyjiang/rho/commit/87913a685e4c6f6b417a3cc6234357d01bc41c2b))
* **acp:** steer parent messages into a running acp turn ([#1651](https://github.com/matthewyjiang/rho/issues/1651)) ([b317498](https://github.com/matthewyjiang/rho/commit/b31749888ea814d7712f871fad8160d19193d59c))
* **antigravity:** run delegated agents on agy 1.5's built-in acp server ([#1645](https://github.com/matthewyjiang/rho/issues/1645)) ([c73a5ff](https://github.com/matthewyjiang/rho/commit/c73a5ff2d801649e8b721cbd2850b42287c4e117))
* **claude:** run claude code through claude-agent-acp, dropping 8k lines of stream-json plumbing ([#1652](https://github.com/matthewyjiang/rho/issues/1652)) ([74a62c0](https://github.com/matthewyjiang/rho/commit/74a62c032069700d74410b2fdeedae6cbc9eabd1))


### Bug Fixes

* **providers:** only refresh and list ollama after you log in to it ([#1654](https://github.com/matthewyjiang/rho/issues/1654)) ([4af08af](https://github.com/matthewyjiang/rho/commit/4af08afced8255e37a27d853751d08c777b469c2))
* **startup:** stop unreachable custom providers from delaying acp and rho run by 5s ([#1650](https://github.com/matthewyjiang/rho/issues/1650)) ([9d0e325](https://github.com/matthewyjiang/rho/commit/9d0e325e706ef05fd271b502fdbf3a718ef27e55))
* **tools:** turn rtk rewriting back on, off since the sdk shell move ([#1646](https://github.com/matthewyjiang/rho/issues/1646)) ([7ceb773](https://github.com/matthewyjiang/rho/commit/7ceb773032d3cc3caaf29cf248ca77eb34bdecd7))


### Performance Improvements

* cut TUI streaming CPU 10-12% and headless step cost ~10% ([#1644](https://github.com/matthewyjiang/rho/issues/1644)) ([b0ccaf5](https://github.com/matthewyjiang/rho/commit/b0ccaf5f08563f38201c67256391091d4c299897))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 2.26.2 to 2.27.0

## [2.32.3](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.32.2...rho-coding-agent-v2.32.3) (2026-10-31)


### Bug Fixes

* **deps:** bump rusqlite to 0.41.0, sse-stream to 0.2.6, and similar to 3.2.1 ([#1640](https://github.com/matthewyjiang/rho/issues/1640)) ([2197e98](https://github.com/matthewyjiang/rho/commit/2197e9808059b8f89a2f81a2e3654ea44a584db4))
* **doctor:** only list signed-in and active auth modes ([#1635](https://github.com/matthewyjiang/rho/issues/1635)) ([2292f07](https://github.com/matthewyjiang/rho/commit/2292f07aa360db4332d7aea17164453223931f3c))
* **tui:** keep VS16 emoji intact and rows aligned on wide-emoji terminals ([#1638](https://github.com/matthewyjiang/rho/issues/1638)) ([e306b46](https://github.com/matthewyjiang/rho/commit/e306b46a2c5bded72686ce9a9326d804f48cf2f3))

## [2.32.2](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.32.1...rho-coding-agent-v2.32.2) (2026-10-31)


### Bug Fixes

* **acp:** resume T3 wake watchers after restart ([#1627](https://github.com/matthewyjiang/rho/issues/1627)) ([e74cb7f](https://github.com/matthewyjiang/rho/commit/e74cb7f153dba0f31f8decb363ca37bddde1283f))
* **deps:** patch zip, rustls, dompurify, and vite security advisories ([#1630](https://github.com/matthewyjiang/rho/issues/1630)) ([43d5b73](https://github.com/matthewyjiang/rho/commit/43d5b73d5bafab1f984a2f4123ca0f79730255ba))
* **sdk:** harden runtime edge cases and document public contracts ([#1628](https://github.com/matthewyjiang/rho/issues/1628)) ([bbcceb4](https://github.com/matthewyjiang/rho/commit/bbcceb4cbe835d8d9cdcc79ee5e0ba5d30b3a98b))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 5.15.1 to 5.15.2
    * rho-providers bumped from 2.26.0 to 2.26.1

## [2.32.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.32.0...rho-coding-agent-v2.32.1) (2026-10-30)


### Bug Fixes

* **sdk:** stop reporting recorded reasoning effort as dropped context on model switches ([#1622](https://github.com/matthewyjiang/rho/issues/1622)) ([1190306](https://github.com/matthewyjiang/rho/commit/119030640c78c5d9be490dbccff9cc724745133f))
* **startup:** show the keyring unlock hint only when access stalls ([#1618](https://github.com/matthewyjiang/rho/issues/1618)) ([87f2225](https://github.com/matthewyjiang/rho/commit/87f2225af651f6815ede506bf8206b19ba7f55f6))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 5.16.0 to 5.15.1
    * rho-providers bumped from 2.25.0 to 2.26.0

## [2.32.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.31.0...rho-coding-agent-v2.32.0) (2026-10-28)


### Features

* **update:** update mise installs through mise instead of overwriting them ([#1612](https://github.com/matthewyjiang/rho/issues/1612)) ([5bac63b](https://github.com/matthewyjiang/rho/commit/5bac63b2655c8563206c1af03ff2e88ee3675f5d))


### Bug Fixes

* **acp:** keep T3 Code on ACP v1 so prompts no longer show twice ([#1613](https://github.com/matthewyjiang/rho/issues/1613)) ([78de8ff](https://github.com/matthewyjiang/rho/commit/78de8ff7259aa80122d685df35b053d598a574ff))

## [2.31.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.30.0...rho-coding-agent-v2.31.0) (2026-10-25)


### Features

* **acp:** speak ACP v2 with hosts that ask for it, such as T3 Code ([#1608](https://github.com/matthewyjiang/rho/issues/1608)) ([762fe4c](https://github.com/matthewyjiang/rho/commit/762fe4cb666a8bacb84f919ddd498e8c1c3da8a3))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 2.24.0 to 2.25.0

## [2.30.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.29.0...rho-coding-agent-v2.30.0) (2026-10-22)


### Features

* **acp:** add message IDs, precise tool kinds and line locations, and client info ([#1596](https://github.com/matthewyjiang/rho/issues/1596)) ([8461f7d](https://github.com/matthewyjiang/rho/commit/8461f7d59df5c6169ae39334fe9783a7ee28aa33))
* **acp:** let hosts log out of rho without reconnecting ([#1595](https://github.com/matthewyjiang/rho/issues/1595)) ([e28656f](https://github.com/matthewyjiang/rho/commit/e28656ff888593c4656786a01e217546efabad27))
* **acp:** read and write text files through client fs ([#1600](https://github.com/matthewyjiang/rho/issues/1600)) ([8a71f5f](https://github.com/matthewyjiang/rho/commit/8a71f5f87c0cc3f3c72a31768d3ce94af7f20e34))
* **acp:** report max_tokens and refusal stop reasons from provider finishes ([#1599](https://github.com/matthewyjiang/rho/issues/1599)) ([20c3f91](https://github.com/matthewyjiang/rho/commit/20c3f913f7a739855a3ea344b54c1c2023883c11))
* **acp:** run shell commands in client terminals ([#1602](https://github.com/matthewyjiang/rho/issues/1602)) ([12f1f2c](https://github.com/matthewyjiang/rho/commit/12f1f2c99dfd01f5863efa8c51c5b4d7f41671fc))


### Bug Fixes

* **acp:** idempotent session/delete, listed workspace roots, and session/resume ([#1597](https://github.com/matthewyjiang/rho/issues/1597)) ([0f39672](https://github.com/matthewyjiang/rho/commit/0f396726a8ff490778e0c5fe08e143dcb1d1a5af))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 2.23.0 to 2.24.0

## [2.29.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.28.0...rho-coding-agent-v2.29.0) (2026-10-21)


### Features

* **acp:** show grep and glob as searches, not file reads ([#1583](https://github.com/matthewyjiang/rho/issues/1583)) ([20b23ed](https://github.com/matthewyjiang/rho/commit/20b23ede2c94e11c45344611aa4a795c09fbba66))
* **codemode:** rank tool search with weighted BM25 ([#1587](https://github.com/matthewyjiang/rho/issues/1587)) ([71561ec](https://github.com/matthewyjiang/rho/commit/71561ec09599cdae01312644122813d2799d4ff7))
* **openapi:** expose read-only REST operations as hidden tools ([#1585](https://github.com/matthewyjiang/rho/issues/1585)) ([e6f7645](https://github.com/matthewyjiang/rho/commit/e6f76458aa94652ca63fe90d4b7ae873760381ca))
* **tui:** add "Send for this session" so unchanged native-context warnings stop repeating ([#1586](https://github.com/matthewyjiang/rho/issues/1586)) ([eb083c1](https://github.com/matthewyjiang/rho/commit/eb083c191d1cc3680a0f3c565b25d0108f396aaa))


### Bug Fixes

* **login:** accept pasted API keys in the windows terminal login prompt ([#1590](https://github.com/matthewyjiang/rho/issues/1590)) ([5142424](https://github.com/matthewyjiang/rho/commit/5142424c2045abc78c12dd5378bbb85e9974d4fd)), closes [#1578](https://github.com/matthewyjiang/rho/issues/1578)
* **mcp:** call MCP tools by the names T3 Code uses and keep hyphenated names readable ([#1588](https://github.com/matthewyjiang/rho/issues/1588)) ([ef2da50](https://github.com/matthewyjiang/rho/commit/ef2da5000177dbd7292a1ba41a63e740b0063bf1))
* **mcp:** keep MCP tool names within the 64-character provider limit ([#1591](https://github.com/matthewyjiang/rho/issues/1591)) ([aadba0e](https://github.com/matthewyjiang/rho/commit/aadba0eeb017fefae51359f61ad3cdefd0a38713)), closes [#1570](https://github.com/matthewyjiang/rho/issues/1570)
* **tui:** show mermaid skip-edge labels and stop painting invalid diagrams ([#1589](https://github.com/matthewyjiang/rho/issues/1589)) ([32e77f2](https://github.com/matthewyjiang/rho/commit/32e77f21cd953bae4cfa465ac31091d90759c0a7))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 2.22.0 to 2.23.0

## [2.28.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.27.0...rho-coding-agent-v2.28.0) (2026-10-20)


### Features

* **acp:** sign in to OAuth through the host's own UI instead of a terminal ([#1581](https://github.com/matthewyjiang/rho/issues/1581)) ([407ef9a](https://github.com/matthewyjiang/rho/commit/407ef9a1c8defad1faee9171a6821ee7b99d3441))
* **openapi:** add a spec loader that skips bad operations instead of failing ([#1571](https://github.com/matthewyjiang/rho/issues/1571)) ([dbe0308](https://github.com/matthewyjiang/rho/commit/dbe0308eb4e97d16d491e0674eb9eb1f76a96ac0))
* **tools:** default auto edit tool to str_replace and mark hashline legacy ([#1575](https://github.com/matthewyjiang/rho/issues/1575)) ([d5c2f77](https://github.com/matthewyjiang/rho/commit/d5c2f772284ec8a7365d2ee1a2340ed88274407d))


### Bug Fixes

* **acp:** show the running shell command in Zed tool cards ([#1577](https://github.com/matthewyjiang/rho/issues/1577)) ([bf62172](https://github.com/matthewyjiang/rho/commit/bf621725bb3aaff02127dc41d044505b7bbf90d4))
* **acp:** start sessions on windows ([#1576](https://github.com/matthewyjiang/rho/issues/1576)) ([1559262](https://github.com/matthewyjiang/rho/commit/155926259a573baf14d81c203212509f01dfc01d))
* **acp:** title tool calls with what they do ([#1579](https://github.com/matthewyjiang/rho/issues/1579)) ([27df1e9](https://github.com/matthewyjiang/rho/commit/27df1e93ba073e4868788e4a8ddf21ba7ca45e57))


### Performance Improvements

* **tui-pty:** cut PTY suite wall time by 40%, move CI to nextest, fix exposed races ([#1568](https://github.com/matthewyjiang/rho/issues/1568)) ([a42ff2d](https://github.com/matthewyjiang/rho/commit/a42ff2d98842e67cdca28ac6ed8992947467eef0))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 5.13.0 to 5.12.2
    * rho-providers bumped from 2.21.0 to 2.22.0

## [2.27.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.26.0...rho-coding-agent-v2.27.0) (2026-10-19)


### Features

* **acp:** show fast mode as an on/off switch in editors that support it ([#1552](https://github.com/matthewyjiang/rho/issues/1552)) ([0c27b9c](https://github.com/matthewyjiang/rho/commit/0c27b9ce0ee08e697a91fcbaf2a5bfa4cb0f0583))
* **providers:** add OpenCode Zen with a shared key across Zen and Go logins ([#1555](https://github.com/matthewyjiang/rho/issues/1555)) ([26f310c](https://github.com/matthewyjiang/rho/commit/26f310cc93a8a6dac69a9cb9f8ab2146fd33e82e))
* **providers:** compress long conversation uploads to custom hosts ([#1559](https://github.com/matthewyjiang/rho/issues/1559)) ([e6275fc](https://github.com/matthewyjiang/rho/commit/e6275fc9c41982e2b4f1ef96bd18eb9cb9d41f42))


### Bug Fixes

* **auth:** require /login for ollama cloud device keys and make /logout sign out ([#1549](https://github.com/matthewyjiang/rho/issues/1549)) ([4ce06ec](https://github.com/matthewyjiang/rho/commit/4ce06ec6bad14436d99c7bc2a0a09580d738a1af))


### Performance Improvements

* **app:** take one session snapshot per save and startup ([#1563](https://github.com/matthewyjiang/rho/issues/1563)) ([38ccf00](https://github.com/matthewyjiang/rho/commit/38ccf002a37c138ee7394c1946d33fd536cafb36))
* **codemode:** avoid redundant discovery schema clones ([80322d8](https://github.com/matthewyjiang/rho/commit/80322d83d8aa221f9f076c383e87482d09717200))
* **codemode:** defer tool catalogs and reuse MCP validators ([#1566](https://github.com/matthewyjiang/rho/issues/1566)) ([b981f31](https://github.com/matthewyjiang/rho/commit/b981f3168907b74627bbe99bcc3b0048c8b3e48a))
* **process:** measure bounded snapshots incrementally ([#1564](https://github.com/matthewyjiang/rho/issues/1564)) ([2bb781a](https://github.com/matthewyjiang/rho/commit/2bb781a3534b7b0a420fd5ff95ca171252179910))
* **providers:** open model catalog cache once per path ([#1562](https://github.com/matthewyjiang/rho/issues/1562)) ([c296cd2](https://github.com/matthewyjiang/rho/commit/c296cd226679cbedcf230048e4b7a56080e13273))
* **sdk:** hash history incrementally and share runtime snapshots ([#1560](https://github.com/matthewyjiang/rho/issues/1560)) ([de40554](https://github.com/matthewyjiang/rho/commit/de40554a8b6db3545103d3a64e1782f3277f0eac))
* **tui:** remove redundant layouts and cache live-card toggleability ([#1565](https://github.com/matthewyjiang/rho/issues/1565)) ([78d3d1e](https://github.com/matthewyjiang/rho/commit/78d3d1efcf185949ee220418244ac2d6b4eea54b))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 5.12.0 to 5.12.1

## [2.26.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.25.0...rho-coding-agent-v2.26.0) (2026-10-18)


### Features

* **acp:** let editors answer rho's questions and approve plans to leave plan mode ([#1546](https://github.com/matthewyjiang/rho/issues/1546)) ([7183e5f](https://github.com/matthewyjiang/rho/commit/7183e5f0229a7f5021c8c785eb04114df205a5d7))
* **acp:** show compaction progress in editors that support acp compaction updates ([#1542](https://github.com/matthewyjiang/rho/issues/1542)) ([d94459f](https://github.com/matthewyjiang/rho/commit/d94459f966d61db7a8efa16bb8467da4bcf7295f))
* **acp:** show cumulative session cost in editors ([#1545](https://github.com/matthewyjiang/rho/issues/1545)) ([40dc0ec](https://github.com/matthewyjiang/rho/commit/40dc0ecbd65474e54859e99076b9251dabb86356))
* **acp:** show generated session titles in editor thread lists ([#1544](https://github.com/matthewyjiang/rho/issues/1544)) ([b412ab8](https://github.com/matthewyjiang/rho/commit/b412ab8026850f7edb6418906f65c5d606be2f23))


### Bug Fixes

* **acp:** ask editors to sign in when provider credentials are missing or revoked ([#1547](https://github.com/matthewyjiang/rho/issues/1547)) ([78236fc](https://github.com/matthewyjiang/rho/commit/78236fc6de38ea88dd9f94faea792f456d88b014))
* **attach:** stop retaining growing tool argument previews ([#1541](https://github.com/matthewyjiang/rho/issues/1541)) ([9c8ff8a](https://github.com/matthewyjiang/rho/commit/9c8ff8ae08f316f7f6971c62a360ff4ad10636f0))
* **plugins:** list home-directory plugins once ([#1531](https://github.com/matthewyjiang/rho/issues/1531)) ([f1eec80](https://github.com/matthewyjiang/rho/commit/f1eec80056f74a38d06f4341debc0c85a8f338d1))
* **tui:** keep the ctrl-c quit armed when a turn ends after leaving attach ([#1533](https://github.com/matthewyjiang/rho/issues/1533)) ([299dcc5](https://github.com/matthewyjiang/rho/commit/299dcc57bd7c4887df89046a29ecbec8aec706dd))


### Performance Improvements

* **session:** cut per-save index cost 20x by moving the session catalog to WAL ([#1539](https://github.com/matthewyjiang/rho/issues/1539)) ([da83e23](https://github.com/matthewyjiang/rho/commit/da83e23c045c474773db4a8d67faf6801b5fed8a))
* **session:** cut session file size and save writes by 44% by deduplicating display rows ([#1538](https://github.com/matthewyjiang/rho/issues/1538)) ([b66e0c5](https://github.com/matthewyjiang/rho/commit/b66e0c52ee29ec883f1451627eddf3d893599424))
* **session:** stop copying the whole history on every snapshot save ([#1535](https://github.com/matthewyjiang/rho/issues/1535)) ([1c1c1ce](https://github.com/matthewyjiang/rho/commit/1c1c1cee0769fead5cf7951c9647360d5f5e5f3c))

## [2.25.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.24.0...rho-coding-agent-v2.25.0) (2026-10-17)


### Features

* **acp:** enable provider sign-in through host terminals ([#1517](https://github.com/matthewyjiang/rho/issues/1517)) ([aaeb660](https://github.com/matthewyjiang/rho/commit/aaeb6604a02b43e01daf2359f5b9cd95f01706dc))
* **agents:** allow per-call model selection ([#1527](https://github.com/matthewyjiang/rho/issues/1527)) ([590d636](https://github.com/matthewyjiang/rho/commit/590d6367efe8388bbc94afbc7065040c415ee7cb))
* **agents:** let the reviewer run git and tests to verify changes ([#1525](https://github.com/matthewyjiang/rho/issues/1525)) ([64f3f87](https://github.com/matthewyjiang/rho/commit/64f3f8703259c9989949a6346bafc8f8a8742791))
* **plugins:** install plugins straight from GitHub links and keep them updated ([#1526](https://github.com/matthewyjiang/rho/issues/1526)) ([ca85d27](https://github.com/matthewyjiang/rho/commit/ca85d27ddcb0cfa17352e5a5a7991efebe21da01))
* **plugins:** load rho agents from plugin extension directory ([#1528](https://github.com/matthewyjiang/rho/issues/1528)) ([f83a899](https://github.com/matthewyjiang/rho/commit/f83a8994bac8f560abc48afe720884eb464a5a0c))
* **skills:** load skill instructions without yaml frontmatter ([#1529](https://github.com/matthewyjiang/rho/issues/1529)) ([70b0bb4](https://github.com/matthewyjiang/rho/commit/70b0bb4aee63fc98fa43987f3b97e905053399c1))


### Bug Fixes

* **acp:** keep host model and command menus in sync ([#1521](https://github.com/matthewyjiang/rho/issues/1521)) ([698c1c7](https://github.com/matthewyjiang/rho/commit/698c1c774b785beae47ab3e4c0ac51f4b42b5483))
* **acp:** let T3 derive subagent launch titles ([#1523](https://github.com/matthewyjiang/rho/issues/1523)) ([59a85c6](https://github.com/matthewyjiang/rho/commit/59a85c67a6823962823cdf567ae87262d35dd063))
* **acp:** restore tool calls and results in loaded sessions ([#1520](https://github.com/matthewyjiang/rho/issues/1520)) ([2e5877b](https://github.com/matthewyjiang/rho/commit/2e5877b12ebe4721f2fa0b96ebcfa8de3e14c014))
* **acp:** show file diffs for edit and write calls ([e528ee3](https://github.com/matthewyjiang/rho/commit/e528ee3e297581341b387c4e01c55ddbd04d523b))
* **tools:** load searched tools for direct calls ([#1519](https://github.com/matthewyjiang/rho/issues/1519)) ([596f7f4](https://github.com/matthewyjiang/rho/commit/596f7f4e487b4959d9ad0a5951caf5985eecfa41))


### Performance Improvements

* **providers:** shrink long conversation uploads with gzip ([#1524](https://github.com/matthewyjiang/rho/issues/1524)) ([2cb78f1](https://github.com/matthewyjiang/rho/commit/2cb78f13261651a0080051bdaa8f63a5b4db01d8))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 5.12.0 to 5.11.1
    * rho-providers bumped from 2.18.0 to 2.19.0

## [2.24.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.23.0...rho-coding-agent-v2.24.0) (2026-10-16)


### Features

* **acp:** free closed Zed and T3 Code threads with session/close ([#1510](https://github.com/matthewyjiang/rho/issues/1510)) ([748fa0a](https://github.com/matthewyjiang/rho/commit/748fa0a163e1d0a6d0bba10e643f3a0d78c0f404))
* **acp:** let Zed multi-root workspaces see every root with additionalDirectories ([#1511](https://github.com/matthewyjiang/rho/issues/1511)) ([0cb38b1](https://github.com/matthewyjiang/rho/commit/0cb38b11f9934ab0272c085b8bac3beb03d7c7e6))
* **acp:** list and delete saved sessions so Zed shows rho history ([f70ef8b](https://github.com/matthewyjiang/rho/commit/f70ef8bb62defdce2d930e4c0fb1edfffbccd14a))
* **acp:** wake idle T3 Code threads when background work finishes ([#1515](https://github.com/matthewyjiang/rho/issues/1515)) ([4bb6a6c](https://github.com/matthewyjiang/rho/commit/4bb6a6cd47a872c22888681944dd292a8c2e6203))


### Bug Fixes

* **acp:** defer missing T3 tools errors to delegation calls ([#1506](https://github.com/matthewyjiang/rho/issues/1506)) ([fe3a509](https://github.com/matthewyjiang/rho/commit/fe3a509b9ad5e85bc1e0d982ed05e6c058d0d7e1))
* **acp:** report rho name and version to ACP hosts in initialize ([#1507](https://github.com/matthewyjiang/rho/issues/1507)) ([1e03f48](https://github.com/matthewyjiang/rho/commit/1e03f48f75ed984fe6673b4011a23e6eb8fdc3f0))
* **acp:** stop bogus and stuck tool call cards in ACP hosts ([#1514](https://github.com/matthewyjiang/rho/issues/1514)) ([939de50](https://github.com/matthewyjiang/rho/commit/939de502392bafc7c87f7148e570866fe988a71a))
* **acp:** stop dropping model and mode changes sent mid-turn ([#1512](https://github.com/matthewyjiang/rho/issues/1512)) ([044047d](https://github.com/matthewyjiang/rho/commit/044047d49b36b63ea8ffa5dca2c1cd3729208c58))

## [2.23.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.22.0...rho-coding-agent-v2.23.0) (2026-10-16)


### Features

* **acp:** load every mentioned skill in one host batch ([#1496](https://github.com/matthewyjiang/rho/issues/1496)) ([2cd6c5f](https://github.com/matthewyjiang/rho/commit/2cd6c5f107c4e607bc4fa547ce805ea6966475e3))
* **acp:** show finished background processes and agents as cards in T3 Code ([#1501](https://github.com/matthewyjiang/rho/issues/1501)) ([5980cc5](https://github.com/matthewyjiang/rho/commit/5980cc5633a00398782499fe31cc5b9924c463ba))
* **acp:** show Rho subagents in T3 Code's subagent panel with --t3code ([#1499](https://github.com/matthewyjiang/rho/issues/1499)) ([324545f](https://github.com/matthewyjiang/rho/commit/324545f93f86604f930e89171a1b49d18d45abbc))
* **tui:** load $skill mentions in one host batch ([#1498](https://github.com/matthewyjiang/rho/issues/1498)) ([bf5c1ac](https://github.com/matthewyjiang/rho/commit/bf5c1ac65e409fe267da0d8e3a3a3df538104d42))
* **workflow:** start any workspace workflow with /workflow:&lt;name&gt; in the TUI and ACP ([#1495](https://github.com/matthewyjiang/rho/issues/1495)) ([4884180](https://github.com/matthewyjiang/rho/commit/4884180e178c7d8d2a84f7075dfd2ddf70ef872c))


### Bug Fixes

* **acp:** keep the in-flight turn when the host restarts the agent ([#1493](https://github.com/matthewyjiang/rho/issues/1493)) ([74366e8](https://github.com/matthewyjiang/rho/commit/74366e88151d5a7dcbb37da0af662bda7e6394ce))
* **acp:** show background result cards as readable text in T3 Code ([#1504](https://github.com/matthewyjiang/rho/issues/1504)) ([cab1e65](https://github.com/matthewyjiang/rho/commit/cab1e65cdae2bf2bec6be930f2a6ce746e369619))
* **acp:** show short model names and capitalized reasoning levels in host pickers ([#1492](https://github.com/matthewyjiang/rho/issues/1492)) ([543669c](https://github.com/matthewyjiang/rho/commit/543669c94e2922714d33b0f2da8fe797fa19a465))
* **acp:** stop empty ACP sessions from flooding /resume, and title and fully save the rest ([#1502](https://github.com/matthewyjiang/rho/issues/1502)) ([b4c4084](https://github.com/matthewyjiang/rho/commit/b4c40848162f5b55906e956e4a3b642244686a87))
* **acp:** stop killing delegated agents when the user sends a message ([#1500](https://github.com/matthewyjiang/rho/issues/1500)) ([b9dafbd](https://github.com/matthewyjiang/rho/commit/b9dafbd3a9c6d12df221ddeceafdfbb40eaadde6))
* **cli:** use stored credentials when --auth is omitted ([#1486](https://github.com/matthewyjiang/rho/issues/1486)) ([644daf5](https://github.com/matthewyjiang/rho/commit/644daf59017e843f2c28d73d4dd904a60875138b))
* **process:** silence dead-code warning for ProcessManager::start in release builds ([#1491](https://github.com/matthewyjiang/rho/issues/1491)) ([7dfd0ca](https://github.com/matthewyjiang/rho/commit/7dfd0ca2871b2f46835f446697a54c5c7261955f))
* **tools:** cut tool_search output ~88% with compact hits ([#1497](https://github.com/matthewyjiang/rho/issues/1497)) ([6baa33d](https://github.com/matthewyjiang/rho/commit/6baa33d809913b659dcc3d1bd7565f3e990304ce))
* **tui:** refresh config parent pages on return so saved edits show ([#1503](https://github.com/matthewyjiang/rho/issues/1503)) ([8a7282f](https://github.com/matthewyjiang/rho/commit/8a7282f170343c242b92b2966d8461de8ac17b50))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 2.17.0 to 2.18.0

## [2.22.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.21.0...rho-coding-agent-v2.22.0) (2026-10-15)


### Features

* **acp:** add per-session fast mode toggle as a config option ([#1485](https://github.com/matthewyjiang/rho/issues/1485)) ([321b96a](https://github.com/matthewyjiang/rho/commit/321b96a9c73dfd868f6b7850ce03b465e31f2af9))
* **acp:** advertise and run skills, /compact, /init, and prompt commands ([#1481](https://github.com/matthewyjiang/rho/issues/1481)) ([556138e](https://github.com/matthewyjiang/rho/commit/556138e9a3979c8181728364c3091b38e3074d84))
* **acp:** show context usage and todo checklist in t3 code, stop duplicating history on resume ([#1482](https://github.com/matthewyjiang/rho/issues/1482)) ([ec2c8df](https://github.com/matthewyjiang/rho/commit/ec2c8df30706c38d422b3e2fd607706ea3456b15))


### Bug Fixes

* **acp:** connect host mcp servers and support session/set_mode for t3 code ([#1480](https://github.com/matthewyjiang/rho/issues/1480)) ([b657114](https://github.com/matthewyjiang/rho/commit/b657114a23b1acf33997dcdb08dca56587ab0ab8))
* **acp:** show the permission mode picker in config-option hosts like zed ([#1487](https://github.com/matthewyjiang/rho/issues/1487)) ([187daf2](https://github.com/matthewyjiang/rho/commit/187daf2b707459aef00c9b818516bd4f303b029c))
* **acp:** wake the model when background processes and workflows finish ([#1484](https://github.com/matthewyjiang/rho/issues/1484)) ([9a6fa2f](https://github.com/matthewyjiang/rho/commit/9a6fa2fdfde12877a027ef029b2ce802faff8a4a))

## [2.21.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.20.1...rho-coding-agent-v2.21.0) (2026-10-15)


### Features

* **tui:** let the model keep the prompt cache warm during long processes ([#1474](https://github.com/matthewyjiang/rho/issues/1474)) ([e45b48b](https://github.com/matthewyjiang/rho/commit/e45b48b8271d2c92a7514ea9078408a81524dfc4))


### Bug Fixes

* **todo:** restore prompt cache hits in sessions that use the checklist ([#1475](https://github.com/matthewyjiang/rho/issues/1475)) ([c7c85d9](https://github.com/matthewyjiang/rho/commit/c7c85d951fcb7b050226d06be58c20734fef8f68))

## [2.20.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.20.0...rho-coding-agent-v2.20.1) (2026-10-13)


### Bug Fixes

* **limits:** stop showing a Fable week on Claude Pro ([#1465](https://github.com/matthewyjiang/rho/issues/1465)) ([0a20a54](https://github.com/matthewyjiang/rho/commit/0a20a541191be87e17a4171304c2364ae71a90fc))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 2.16.0 to 2.16.1

## [2.20.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.19.0...rho-coding-agent-v2.20.0) (2026-10-10)


### Features

* add --add-dir and /add-dir for additional workspace directories ([#1460](https://github.com/matthewyjiang/rho/issues/1460)) ([8903e6c](https://github.com/matthewyjiang/rho/commit/8903e6ca67e3b6a8b9fae7a16292240d98f23c9b))
* **cli:** resume the latest workspace session with -c/--continue ([#1461](https://github.com/matthewyjiang/rho/issues/1461)) ([6b10774](https://github.com/matthewyjiang/rho/commit/6b1077462b322d591920595c479581c5cc267ff3))
* **codemode:** let gpt models' first script succeed ([#1439](https://github.com/matthewyjiang/rho/issues/1439)) ([8148251](https://github.com/matthewyjiang/rho/commit/814825106ca0d690759598a0406849a18b0d751e))
* **todo:** keep task progress accessible across compaction ([#1441](https://github.com/matthewyjiang/rho/issues/1441)) ([77b31cc](https://github.com/matthewyjiang/rho/commit/77b31cc86882ecee3823661e31ed8197d6517302))
* **tui:** fill prompt templates with arguments and reload them live ([#1459](https://github.com/matthewyjiang/rho/issues/1459)) ([fc89afd](https://github.com/matthewyjiang/rho/commit/fc89afd7cd68f83a4ebfa3777b9db6dbed9046b4))
* **tui:** find text in the transcript with ctrl+f ([#1453](https://github.com/matthewyjiang/rho/issues/1453)) ([2cc503c](https://github.com/matthewyjiang/rho/commit/2cc503c312278f2fcd28a59c45c7a43ea4ff9321))
* **tui:** make todo cards easier to scan ([#1438](https://github.com/matthewyjiang/rho/issues/1438)) ([3b801ed](https://github.com/matthewyjiang/rho/commit/3b801ed11550388c8cda3a8c03ad5df879fffbd3))
* **tui:** show rho's working, blocked, and done state in terminal tabs via OSC 7501 ([#1454](https://github.com/matthewyjiang/rho/issues/1454)) ([2e3b27a](https://github.com/matthewyjiang/rho/commit/2e3b27a8d30c8475cedb4426789a88d52da363d2))
* **tui:** show what fills the context window with /context ([#1455](https://github.com/matthewyjiang/rho/issues/1455)) ([b61af1b](https://github.com/matthewyjiang/rho/commit/b61af1b76e33a1bb4fbe6453c62e4bc7d3ff019d))
* **tui:** tell /compact what to keep with optional instructions ([#1458](https://github.com/matthewyjiang/rho/issues/1458)) ([a2b9dbf](https://github.com/matthewyjiang/rho/commit/a2b9dbf4ea8acafe516f0693b2c5f710182f52a7))
* **tui:** undo composer edits and edit prompts in an opt-in vim mode ([#1462](https://github.com/matthewyjiang/rho/issues/1462)) ([dd91b6c](https://github.com/matthewyjiang/rho/commit/dd91b6c3e89e10c7652ddc9a4c6438af0d694503))
* **workflows:** show live runs and streamline workflow launches ([#1445](https://github.com/matthewyjiang/rho/issues/1445)) ([1ab4619](https://github.com/matthewyjiang/rho/commit/1ab4619eaf4ff1676b78bb7d6ffc125488cd9ac3))


### Bug Fixes

* **codemode:** use native dictionaries with explicit script guidance ([#1444](https://github.com/matthewyjiang/rho/issues/1444)) ([8602f65](https://github.com/matthewyjiang/rho/commit/8602f650e59e5b00a0cf60e3840488aa9b38b54c))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 2.15.0 to 2.16.0

## [2.19.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.18.0...rho-coding-agent-v2.19.0) (2026-10-07)


### Features

* **agents:** teach the agent creator antigravity and cursor, drop save_agent from every request ([#1422](https://github.com/matthewyjiang/rho/issues/1422)) ([7cda74b](https://github.com/matthewyjiang/rho/commit/7cda74bbf57c74393e5cff77c4dc9d93e0303cc3))
* **antigravity:** delegate subagents to google antigravity over acp ([#1419](https://github.com/matthewyjiang/rho/issues/1419)) ([8e9c866](https://github.com/matthewyjiang/rho/commit/8e9c86610f756931bb210b96eabf6d859a3339a0))
* **antigravity:** install the acp server from /login antigravity ([#1423](https://github.com/matthewyjiang/rho/issues/1423)) ([e378524](https://github.com/matthewyjiang/rho/commit/e378524e67596f9360f3dae533d493a9c41a3643))
* **antigravity:** show antigravity install and sign-in in doctor and info ([#1421](https://github.com/matthewyjiang/rho/issues/1421)) ([002f710](https://github.com/matthewyjiang/rho/commit/002f710115ab6e2bfa78d8fdb10571eaf04ad3e9))
* **cursor:** fence and steer cursor subagents over acp ([#1414](https://github.com/matthewyjiang/rho/issues/1414)) ([fc006ac](https://github.com/matthewyjiang/rho/commit/fc006ac14718fe2f941c4daafcfe7c0b3b82a0ba))
* **hooks:** give after_tool_use hooks the real exit code and output of shell calls ([#1395](https://github.com/matthewyjiang/rho/issues/1395)) ([fad8ab5](https://github.com/matthewyjiang/rho/commit/fad8ab5aeb99891ff09bb294fb3d2f808c4c6866))
* **permissions:** hand off from plan mode with exit_plan_mode ([#1412](https://github.com/matthewyjiang/rho/issues/1412)) ([582ecae](https://github.com/matthewyjiang/rho/commit/582ecae623646d364bbfe30ce2ccf6ecf7754755))
* **providers:** add OpenAI's Decisions API as a decision-model host for the permission screen ([#1433](https://github.com/matthewyjiang/rho/issues/1433)) ([14688fe](https://github.com/matthewyjiang/rho/commit/14688fe1cb20a93c4869a4053500549e51b622b5))
* **rewind:** turn workspace rewind on by default ([#1410](https://github.com/matthewyjiang/rho/issues/1410)) ([45fc9da](https://github.com/matthewyjiang/rho/commit/45fc9dae1cf28ff74d77dfd901af54c2403a2210))
* **tools:** add a todo checklist tool ([#1411](https://github.com/matthewyjiang/rho/issues/1411)) ([293ceaa](https://github.com/matthewyjiang/rho/commit/293ceaae516ead32bc690beeb1d9f580a6d70647))
* **tui:** add /init to create or update project AGENTS.md ([#1409](https://github.com/matthewyjiang/rho/issues/1409)) ([929ffa6](https://github.com/matthewyjiang/rho/commit/929ffa615efba9dc4f371ee05ac3b41ec509ffdd))
* **tui:** add /remember to append standing instructions to AGENTS.md ([#1406](https://github.com/matthewyjiang/rho/issues/1406)) ([a9df3b3](https://github.com/matthewyjiang/rho/commit/a9df3b3291bcdba500addf68b6cd7b56508cd4d5))
* **tui:** ctrl+r searches prompt history instead of nuking the session ([#1405](https://github.com/matthewyjiang/rho/issues/1405)) ([4d6d354](https://github.com/matthewyjiang/rho/commit/4d6d354ff7c380867dea63870ad5fea802516e3d))
* **tui:** cycle permission modes with Alt+M ([#1413](https://github.com/matthewyjiang/rho/issues/1413)) ([fd3a8c8](https://github.com/matthewyjiang/rho/commit/fd3a8c8c34af7cf193b8b65488e593b268e77d1c))
* **tui:** make workflow json outputs readable instead of a wrapped blob ([#1432](https://github.com/matthewyjiang/rho/issues/1432)) ([5e435d6](https://github.com/matthewyjiang/rho/commit/5e435d634aec1ebc0653af1948c5e9d581fa5046))
* **tui:** nest delegated runtimes under their vendor in /login ([#1428](https://github.com/matthewyjiang/rho/issues/1428)) ([8cd019f](https://github.com/matthewyjiang/rho/commit/8cd019fa1bb261b905437b1f2a1f71af8136d305))
* **tui:** notify when a turn finishes or needs you while the terminal is unfocused ([#1404](https://github.com/matthewyjiang/rho/issues/1404)) ([24fb55a](https://github.com/matthewyjiang/rho/commit/24fb55ab19c6178c6431f3a9fe54925f62bc336e))
* **tui:** show prompt history search as a single-pane list ([#1420](https://github.com/matthewyjiang/rho/issues/1420)) ([e7abf34](https://github.com/matthewyjiang/rho/commit/e7abf34448c8b5331c60588d408938eb7399b741))
* **tui:** show tool_search results as a compact card instead of raw schemas ([#1399](https://github.com/matthewyjiang/rho/issues/1399)) ([04fd828](https://github.com/matthewyjiang/rho/commit/04fd82820adb27aedf6159d471d8ac5a092324b4))
* **tui:** side chat prompt now edits exactly like the main composer ([#1396](https://github.com/matthewyjiang/rho/issues/1396)) ([ab254e0](https://github.com/matthewyjiang/rho/commit/ab254e02f383f9844753b5d594166fe7301946da))


### Bug Fixes

* **prompt:** release the model prompt catalog lock explicitly ([#1416](https://github.com/matthewyjiang/rho/issues/1416)) ([df00067](https://github.com/matthewyjiang/rho/commit/df00067a347d659251210dafa867034d026977de))
* **providers:** codex parents no longer die when they end a turn empty ([#1426](https://github.com/matthewyjiang/rho/issues/1426)) ([e97ac1e](https://github.com/matthewyjiang/rho/commit/e97ac1e72175d14432c9a0eef41f981056ced7ca))
* **session:** keep the system prompt after /new ([#1408](https://github.com/matthewyjiang/rho/issues/1408)) ([e904053](https://github.com/matthewyjiang/rho/commit/e90405365ca84b59f6ad48c89ab18d0d5f757d49))
* **session:** release session leases explicitly ([#1417](https://github.com/matthewyjiang/rho/issues/1417)) ([dce3ba3](https://github.com/matthewyjiang/rho/commit/dce3ba3294e340bd634f754bf0ee952dbf73041b))
* **tui:** stop drag-copy from pasting stray spaces at line starts ([#1418](https://github.com/matthewyjiang/rho/issues/1418)) ([382f4c1](https://github.com/matthewyjiang/rho/commit/382f4c10c9c491eb661bd6cb6bce863d6aa7d35e))
* **tui:** stop the cursor flickering and jumping during redraws ([#1398](https://github.com/matthewyjiang/rho/issues/1398)) ([cc18d0d](https://github.com/matthewyjiang/rho/commit/cc18d0dc5744bf628ddbb0de63507b5cf885980c))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 2.14.0 to 2.15.0

## [2.18.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.17.1...rho-coding-agent-v2.18.0) (2026-10-04)


### Features

* **agents:** pick fast mode per subagent instead of inheriting /fast ([#1355](https://github.com/matthewyjiang/rho/issues/1355)) ([89fe6ae](https://github.com/matthewyjiang/rho/commit/89fe6ae36ab3dcd6efcb2db1a1244409eba620b0))
* **auth:** add Meta Muse subscription login ([#1354](https://github.com/matthewyjiang/rho/issues/1354)) ([611b568](https://github.com/matthewyjiang/rho/commit/611b568454fa9a9606652aa3e85c2c8a0647c494))
* **computer:** detect cua driver updates and install them from /computer ([#1366](https://github.com/matthewyjiang/rho/issues/1366)) ([6d74792](https://github.com/matthewyjiang/rho/commit/6d74792fd86dd027dc665b3fde4eb604ab47b26b))
* **permission:** review sibling tool calls in one classifier request, 2-3x faster ([#1392](https://github.com/matthewyjiang/rho/issues/1392)) ([3d88b21](https://github.com/matthewyjiang/rho/commit/3d88b215a28e66e81754b25043b8adbb720b6135))
* **permissions:** add offline permission classifier eval ([#1381](https://github.com/matthewyjiang/rho/issues/1381)) ([e1fa76d](https://github.com/matthewyjiang/rho/commit/e1fa76ddcd661cc33e3f7c1ee4820f2871b812b7))
* **permissions:** configure the screen allow threshold, defaulting to 95% ([#1390](https://github.com/matthewyjiang/rho/issues/1390)) ([4e03820](https://github.com/matthewyjiang/rho/commit/4e03820e682120c606b6d03db0706294c11ad3cb))
* **permissions:** fit classifier transcripts into small context windows ([#1379](https://github.com/matthewyjiang/rho/issues/1379)) ([a4d7b3c](https://github.com/matthewyjiang/rho/commit/a4d7b3caae4cf08bd40aea55ef40a21a9c6af948))
* **permissions:** pick the permission screen model, including discovered decision models and text models ([#1389](https://github.com/matthewyjiang/rho/issues/1389)) ([0f687b4](https://github.com/matthewyjiang/rho/commit/0f687b46e526ae1853533dfce5c98aeb984d5d70))
* **permissions:** run the permission classifier on a typed decision protocol ([#1383](https://github.com/matthewyjiang/rho/issues/1383)) ([6330793](https://github.com/matthewyjiang/rho/commit/63307937c2ae48673552349ebc2f64a38a7ed9ed))
* **permissions:** screen permission requests with a decision model ([#1384](https://github.com/matthewyjiang/rho/issues/1384)) ([381b29d](https://github.com/matthewyjiang/rho/commit/381b29d2ca60fed777f53fc1b8e8f5821767b172))
* **providers:** add TypeSafe as a decision-model host for the permission screen ([#1388](https://github.com/matthewyjiang/rho/issues/1388)) ([40fe589](https://github.com/matthewyjiang/rho/commit/40fe58917f4195d0a60a299cdfdc0990c0375e1c))
* **sdk:** add a public decision protocol with noul, choice, and score questions ([#1387](https://github.com/matthewyjiang/rho/issues/1387)) ([7199e39](https://github.com/matthewyjiang/rho/commit/7199e3937b62407c2b128da737e65c302b7100ae))
* **sessions:** let the agent recover turns lost to compaction ([#1386](https://github.com/matthewyjiang/rho/issues/1386)) ([d4ced42](https://github.com/matthewyjiang/rho/commit/d4ced427b726158a601f408b7587da9eb9cd1803))
* show the active codemode mode in /codemode status and rho diagnostics ([#1378](https://github.com/matthewyjiang/rho/issues/1378)) ([064fb1b](https://github.com/matthewyjiang/rho/commit/064fb1b21e2fa817e9fffb338be6ebb83e7ce33b))
* **tools:** Starlark code_mode scaffold (ToolHost + MCP path) ([#1365](https://github.com/matthewyjiang/rho/issues/1365)) ([c2d6771](https://github.com/matthewyjiang/rho/commit/c2d6771920172b03f957de762d316927b1282f8c))
* **tui:** add /advisor model with a supported-levels reasoning picker ([#1358](https://github.com/matthewyjiang/rho/issues/1358)) ([6c1c8b9](https://github.com/matthewyjiang/rho/commit/6c1c8b912efd1ef9cf85bd8a926638bd8a2376d7))
* **tui:** delete your agents from /agents with confirmation ([#1357](https://github.com/matthewyjiang/rho/issues/1357)) ([832a431](https://github.com/matthewyjiang/rho/commit/832a43135ed355c79081d1c63a52dc66dda2240a))
* **tui:** keep output sections apart in zen with one-line tool summaries ([#1382](https://github.com/matthewyjiang/rho/issues/1382)) ([93b3719](https://github.com/matthewyjiang/rho/commit/93b371942ffc953d8428bd4be3b7264aff1099c4))
* **tui:** let skill cards expand to show what the model loaded ([#1356](https://github.com/matthewyjiang/rho/issues/1356)) ([532bc12](https://github.com/matthewyjiang/rho/commit/532bc12b070296d5ffdbc16e62e4ac339fb5cfe0))
* **tui:** let users hide the session header hints ([#1377](https://github.com/matthewyjiang/rho/issues/1377)) ([51842ce](https://github.com/matthewyjiang/rho/commit/51842ceccdb52f29922c2bc965f4ced15e4ad329))
* **tui:** show live progress in codemode cards ([#1369](https://github.com/matthewyjiang/rho/issues/1369)) ([683892c](https://github.com/matthewyjiang/rho/commit/683892cf4f1e7f3402039be75886a16ef95a7195))
* **tui:** show what computer use is doing on its tool cards ([#1364](https://github.com/matthewyjiang/rho/issues/1364)) ([a5d75cc](https://github.com/matthewyjiang/rho/commit/a5d75cc6dafe89540dc16d7087a33dd64f79e268))
* **workflow:** continue crashed agent nodes from step checkpoints ([#1376](https://github.com/matthewyjiang/rho/issues/1376)) ([c38f12b](https://github.com/matthewyjiang/rho/commit/c38f12b8d320306be3eeac53453d41aa98ab04d5))


### Bug Fixes

* **agents:** notify the parent of advertised catalog changes after /agents edits ([#1367](https://github.com/matthewyjiang/rho/issues/1367)) ([070ff7a](https://github.com/matthewyjiang/rho/commit/070ff7a4075b8ef11cba888447c9ed156faae695))
* **artifacts:** preserve terminal attachments under writer backpressure ([#1362](https://github.com/matthewyjiang/rho/issues/1362)) ([b855b9f](https://github.com/matthewyjiang/rho/commit/b855b9fb72ff33d2a8c777a123813f207b754f0c))
* **sessions:** reclaim search cache space after session deletes ([#1375](https://github.com/matthewyjiang/rho/issues/1375)) ([60a728b](https://github.com/matthewyjiang/rho/commit/60a728b3d628b94348de93e81c955773462c4c32))
* **tools:** find mcp tools from multi-word tool_search queries ([#1372](https://github.com/matthewyjiang/rho/issues/1372)) ([ce791e9](https://github.com/matthewyjiang/rho/commit/ce791e94860a1ef4772d539a99967bb536cfc631))
* **tools:** stop shell commands from suspending the tui ([#1385](https://github.com/matthewyjiang/rho/issues/1385)) ([22937d9](https://github.com/matthewyjiang/rho/commit/22937d93e96a553bbb0da8b857fbf074d80fc5e1))
* **tui:** drop finished rail rows when their result lands ([#1380](https://github.com/matthewyjiang/rho/issues/1380)) ([ec5e00b](https://github.com/matthewyjiang/rho/commit/ec5e00bb79501bee9a7cbf149960e373f430d637))
* **tui:** keep codemode script generation visible ([#1373](https://github.com/matthewyjiang/rho/issues/1373)) ([793b0b8](https://github.com/matthewyjiang/rho/commit/793b0b82e37e646ecb146d4d4a036befa0d19bfa))
* **tui:** keep emoji composer text visible ([#1348](https://github.com/matthewyjiang/rho/issues/1348)) ([744fdf2](https://github.com/matthewyjiang/rho/commit/744fdf2a703ffffa87a97b7ef29b5f536026e2b6))
* **tui:** keep long field edits visible ([#1349](https://github.com/matthewyjiang/rho/issues/1349)) ([7b96cab](https://github.com/matthewyjiang/rho/commit/7b96cab7e58fdf9af610053dcea6c13474a6bdae))
* **tui:** preserve highlighting for long codemode lines ([#1370](https://github.com/matthewyjiang/rho/issues/1370)) ([c821748](https://github.com/matthewyjiang/rho/commit/c8217481e5c2f3fc9316e65cffe12f9ac78005fd))
* **tui:** render escaped markdown delimiters literally ([#1353](https://github.com/matthewyjiang/rho/issues/1353)) ([c421810](https://github.com/matthewyjiang/rho/commit/c4218107ef35f43d0fa12ea25e1495483e35f3d0))


### Performance Improvements

* **codemode:** await every call_tools approval at once ([#1393](https://github.com/matthewyjiang/rho/issues/1393)) ([856713e](https://github.com/matthewyjiang/rho/commit/856713e31ef6d781e2a5cd78f6488e5f7c6a150a))
* **permissions:** stop auto-mode approvals from queueing behind each other ([#1391](https://github.com/matthewyjiang/rho/issues/1391)) ([6afc173](https://github.com/matthewyjiang/rho/commit/6afc173cf09a3ec535c8076b275c5fc88df98576))


### Reverts

* **tui:** remove codemode execution progress ([#1371](https://github.com/matthewyjiang/rho/issues/1371)) ([425ece3](https://github.com/matthewyjiang/rho/commit/425ece3663873698539ac98744398b6dc1fa4879))

## [2.17.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.17.0...rho-coding-agent-v2.17.1) (2026-09-30)


### Bug Fixes

* **tui:** keep delegated prompts readable and expandable ([#1339](https://github.com/matthewyjiang/rho/issues/1339)) ([cd1ea74](https://github.com/matthewyjiang/rho/commit/cd1ea74b34c4d815a9312fbf3cdc3755e994d2cc))
* **tui:** keep streamed text on unfinished rows ([#1340](https://github.com/matthewyjiang/rho/issues/1340)) ([8a2eeea](https://github.com/matthewyjiang/rho/commit/8a2eeea0012a5675d8f9045902a0ed9de4796e48))
* **tui:** preview streamed write content ([#1342](https://github.com/matthewyjiang/rho/issues/1342)) ([a9eca8c](https://github.com/matthewyjiang/rho/commit/a9eca8cc9278a807607bdf14ec1a70be2c97164f))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 2.13.0 to 2.13.1

## [2.17.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.16.0...rho-coding-agent-v2.17.0) (2026-09-29)


### Features

* **herdr:** reopen the same rho session after a herdr server restart ([#1334](https://github.com/matthewyjiang/rho/issues/1334)) ([e17c0bc](https://github.com/matthewyjiang/rho/commit/e17c0bc5fe150b30465f9cc9f8162b46b8a2c10b))


### Bug Fixes

* **compaction:** save partial re-read metrics when the session exits ([#1331](https://github.com/matthewyjiang/rho/issues/1331)) ([4d19596](https://github.com/matthewyjiang/rho/commit/4d19596463b980f8025065c5cc27b49d1841af34))
* **herdr:** restore kitty image previews under herdr 0.9.2 ([#1333](https://github.com/matthewyjiang/rho/issues/1333)) ([87258aa](https://github.com/matthewyjiang/rho/commit/87258aa2fa6869b6269db302f95b508b1b9ac589))
* **tests:** stop test runs from leaking dirs and files into /tmp ([#1336](https://github.com/matthewyjiang/rho/issues/1336)) ([415ce61](https://github.com/matthewyjiang/rho/commit/415ce61ac57af9b8fde8cd4a0609e414dca581ab))
* **tui:** keep wrapped list items indented under their text ([#1337](https://github.com/matthewyjiang/rho/issues/1337)) ([64c0a65](https://github.com/matthewyjiang/rho/commit/64c0a65f811b7af93adc7639f895bd55c00d01a8))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 2.12.0 to 2.13.0

## [2.16.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.15.0...rho-coding-agent-v2.16.0) (2026-09-29)


### Features

* **compaction:** cut summary cost by reusing the session prompt cache, and allow a cheaper summarizer ([#1313](https://github.com/matthewyjiang/rho/issues/1313)) ([07a5780](https://github.com/matthewyjiang/rho/commit/07a5780c6f1f2fc491284a766ce383c14078690b))
* **compaction:** elide old tool outputs first so compaction can skip the model call ([#1288](https://github.com/matthewyjiang/rho/issues/1288)) ([f730108](https://github.com/matthewyjiang/rho/commit/f730108bbc86f12152c8736da57c41d88b7edc02))
* **compaction:** enable auto_compact by default ([#1285](https://github.com/matthewyjiang/rho/issues/1285)) ([515c370](https://github.com/matthewyjiang/rho/commit/515c3709b68cba14c12aa31c76e707d80ad2b93e)), closes [#1272](https://github.com/matthewyjiang/rho/issues/1272)
* **compaction:** keep compacting while async tool jobs run ([#1317](https://github.com/matthewyjiang/rho/issues/1317)) ([2803104](https://github.com/matthewyjiang/rho/commit/28031042329bf6fa135959de4632469c09cc7121))
* **compaction:** keep summaries from degrading across repeated compactions ([#1303](https://github.com/matthewyjiang/rho/issues/1303)) ([e56768a](https://github.com/matthewyjiang/rho/commit/e56768ae6fb62a40a76dc5c1e09b95e8f42fe5ff))
* **compaction:** measure what compaction loses with an offline replay eval ([#1326](https://github.com/matthewyjiang/rho/issues/1326)) ([6b37357](https://github.com/matthewyjiang/rho/commit/6b37357da030ac0de47a6359685791cc4bafa726))
* **compaction:** record what every compaction costs and what it loses ([#1319](https://github.com/matthewyjiang/rho/issues/1319)) ([cb2c37d](https://github.com/matthewyjiang/rho/commit/cb2c37dcb4f7f9104c126940d20e6bd44e12e3a0))
* **compaction:** recover from context-window overflows instead of failing the run ([#1282](https://github.com/matthewyjiang/rho/issues/1282)) ([7e614a7](https://github.com/matthewyjiang/rho/commit/7e614a7c04b29acafb057d273d14955fe8e6357d))
* **compaction:** render tool calls and results as readable text ([#1316](https://github.com/matthewyjiang/rho/issues/1316)) ([0edfb43](https://github.com/matthewyjiang/rho/commit/0edfb431ab4911a4da824244865447f407293c4a))
* **tui:** add /spend usage summary overlay ([#1307](https://github.com/matthewyjiang/rho/issues/1307)) ([12ee3c1](https://github.com/matthewyjiang/rho/commit/12ee3c188a210fe951e2fd8111b086f26eb4c3b9))
* **tui:** browse /diff file by file in a popup instead of scrolling the transcript ([#1284](https://github.com/matthewyjiang/rho/issues/1284)) ([e3b0875](https://github.com/matthewyjiang/rho/commit/e3b08753d7fb265a043e4a113c00c34203ab1d6f))
* **tui:** mouse control and hover feedback across the TUI ([#1271](https://github.com/matthewyjiang/rho/issues/1271)) ([9720170](https://github.com/matthewyjiang/rho/commit/9720170f5132a4a0a3ccbb01b86f661133c313c0))


### Bug Fixes

* **compaction:** keep skill loads and exploration out of text summaries ([#1327](https://github.com/matthewyjiang/rho/issues/1327)) ([459cae8](https://github.com/matthewyjiang/rho/commit/459cae8a202cf54e76b830e1d60f908f0330ddc6))
* **tui:** stop keys typed right after a resize from being lost ([#1320](https://github.com/matthewyjiang/rho/issues/1320)) ([de65595](https://github.com/matthewyjiang/rho/commit/de655959ac382476fe4e7b8392db7696c23069d1))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 2.11.0 to 2.12.0

## [2.15.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.14.0...rho-coding-agent-v2.15.0) (2026-09-24)


### Features

* **tui:** drop Ctrl+O hints from expandable cards ([#1261](https://github.com/matthewyjiang/rho/issues/1261)) ([367dfd4](https://github.com/matthewyjiang/rho/commit/367dfd47eaf231c6b692310738288f93965b3104))
* **tui:** make /sessions a full-width list that groups worktrees by repo ([#1256](https://github.com/matthewyjiang/rho/issues/1256)) ([e72a86c](https://github.com/matthewyjiang/rho/commit/e72a86c457aa90d602735e65f626376156c9a1df))
* **tui:** make the agents menu readable at a glance ([#1255](https://github.com/matthewyjiang/rho/issues/1255)) ([53b1778](https://github.com/matthewyjiang/rho/commit/53b177898c428c95ef300975f8382362f520898b))
* **tui:** show finished background processes as readable cards ([#1257](https://github.com/matthewyjiang/rho/issues/1257)) ([9df8c29](https://github.com/matthewyjiang/rho/commit/9df8c29adc4954b73bddba0af475ddf4a5b1acb0))
* **tui:** show what each subagent is doing and how it ended in /attach ([#1263](https://github.com/matthewyjiang/rho/issues/1263)) ([b7a6a0a](https://github.com/matthewyjiang/rho/commit/b7a6a0a71606d40ec820b653c3a916f848bc20a9))
* **workflows:** add scoped execution and typed workflow results ([#1245](https://github.com/matthewyjiang/rho/issues/1245)) ([541aa40](https://github.com/matthewyjiang/rho/commit/541aa40535197cde9511eb291b11659eead18255))


### Bug Fixes

* **anthropic:** stop Opus 5.5 reasoning-off requests from 400ing and clean up dated prompts ([#1259](https://github.com/matthewyjiang/rho/issues/1259)) ([feefb38](https://github.com/matthewyjiang/rho/commit/feefb38d31e18097b4be2bd48734592975f98f8b))
* **build:** clear release and windows compile warnings ([#1250](https://github.com/matthewyjiang/rho/issues/1250)) ([1a6a7bd](https://github.com/matthewyjiang/rho/commit/1a6a7bd85dd53eb045441a3ea5b305182e3e2fe4))
* **claude:** keep the 5-hour window in /limits after the /usage panel grew ([#1252](https://github.com/matthewyjiang/rho/issues/1252)) ([beb2022](https://github.com/matthewyjiang/rho/commit/beb202235b42acd90865c248bb1d57aa02a6fd9f))
* **cli-runtime:** stop duplicating subagent text tails ([#1262](https://github.com/matthewyjiang/rho/issues/1262)) ([7149c96](https://github.com/matthewyjiang/rho/commit/7149c96945deca0ea8763c8fede5abcd535a18f7))
* **tui:** stop /sessions deletes from freezing the TUI ([#1258](https://github.com/matthewyjiang/rho/issues/1258)) ([a15f650](https://github.com/matthewyjiang/rho/commit/a15f650aaf36f8dcca0b87434a7a3e65989ef4cb))
* **tui:** stop splitting streamed words at the pane edge ([#1253](https://github.com/matthewyjiang/rho/issues/1253)) ([359e710](https://github.com/matthewyjiang/rho/commit/359e710323327d478abfbec455f601fe73bcd438))


### Performance Improvements

* **claude-runtime:** cut streamed tool input parsing from 4s to 5ms on large writes ([#1266](https://github.com/matthewyjiang/rho/issues/1266)) ([9e0bef0](https://github.com/matthewyjiang/rho/commit/9e0bef0c4804124804b03c62c9b1d65a5cd989ab))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 2.10.0 to 2.11.0

## [2.14.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.13.0...rho-coding-agent-v2.14.0) (2026-09-22)


### Features

* **tui:** open /hooks in a single-pane overlay ([#1243](https://github.com/matthewyjiang/rho/issues/1243)) ([0b00ef3](https://github.com/matthewyjiang/rho/commit/0b00ef3ab9883865932cf034aa09f88568fa8487))
* **tui:** open /info in a single-pane overlay ([#1244](https://github.com/matthewyjiang/rho/issues/1244)) ([0c91964](https://github.com/matthewyjiang/rho/commit/0c919640124e6795e7aea9c0d5180687b6316dd3))


### Bug Fixes

* **computer:** retain grants only for answered tool failures ([#1242](https://github.com/matthewyjiang/rho/issues/1242)) ([46fa595](https://github.com/matthewyjiang/rho/commit/46fa595c5e4a9044c91ca53c79f0c046bb0a581e))
* **tui:** keep questionnaire arrows on the current question ([#1240](https://github.com/matthewyjiang/rho/issues/1240)) ([3e85e74](https://github.com/matthewyjiang/rho/commit/3e85e74fa44a6a35a3f1aa93761e2bc05601de3d))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 2.9.0 to 2.10.0

## [2.13.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.12.0...rho-coding-agent-v2.13.0) (2026-09-21)


### Features

* **tui:** choose which assistant output to copy ([#1235](https://github.com/matthewyjiang/rho/issues/1235)) ([fdf3404](https://github.com/matthewyjiang/rho/commit/fdf340413dee74bd3c5d3a5e2d0a4f9acb80dc46))
* **xai:** add grok-4.7 and toggle fast serving with /fast ([#1237](https://github.com/matthewyjiang/rho/issues/1237)) ([b45f01c](https://github.com/matthewyjiang/rho/commit/b45f01c86b6bbdcdfd5e29b2acadcfaf3467d50a))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 2.8.0 to 2.9.0

## [2.12.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.11.0...rho-coding-agent-v2.12.0) (2026-09-21)


### Features

* **tui:** add configurable output streaming modes ([#1221](https://github.com/matthewyjiang/rho/issues/1221)) ([d50f357](https://github.com/matthewyjiang/rho/commit/d50f357f62bc9a8857add4648cbfffff3f83b234))
* **tui:** choose device-code login even when a browser is available ([#1229](https://github.com/matthewyjiang/rho/issues/1229)) ([d9cef1d](https://github.com/matthewyjiang/rho/commit/d9cef1d9a2faffecfe40756548fcbeb0b76c7f3c))
* **tui:** clarify inline choice focus and wrap explanations ([#1231](https://github.com/matthewyjiang/rho/issues/1231)) ([62395fe](https://github.com/matthewyjiang/rho/commit/62395fea6da351a86450f714db07c649f6397ff3))
* **tui:** keep session tool cards compact ([#1225](https://github.com/matthewyjiang/rho/issues/1225)) ([678c789](https://github.com/matthewyjiang/rho/commit/678c789f43f2a0a06da9142c45d5535fa493e1cd))
* **tui:** make oauth login flow choices searchable ([#1232](https://github.com/matthewyjiang/rho/issues/1232)) ([b718da8](https://github.com/matthewyjiang/rho/commit/b718da8f8403167657e45528f80da15a5337d78e))


### Bug Fixes

* **compaction:** honor provider usage at automatic thresholds ([#1224](https://github.com/matthewyjiang/rho/issues/1224)) ([2b0fdf5](https://github.com/matthewyjiang/rho/commit/2b0fdf5e6f2fc97c8a00c41994fc7656bdab594e))
* **computer:** stop repeating the desktop-access notice on every resume ([#1228](https://github.com/matthewyjiang/rho/issues/1228)) ([74e0120](https://github.com/matthewyjiang/rho/commit/74e0120e33b2f5bd04be422f9d87d855d7dca4b3))
* **tui:** hide unsupported slash command suggestions ([#1230](https://github.com/matthewyjiang/rho/issues/1230)) ([6aec55a](https://github.com/matthewyjiang/rho/commit/6aec55aa6ce9d7fdeb57632ee30454705e791d9a))
* **tui:** move computer access status into the footer ([#1227](https://github.com/matthewyjiang/rho/issues/1227)) ([ffbd95a](https://github.com/matthewyjiang/rho/commit/ffbd95ac798a5c54afdd4e199ae96c2149633689))
* **tui:** preserve login navigation through credential setup ([#1233](https://github.com/matthewyjiang/rho/issues/1233)) ([b289de6](https://github.com/matthewyjiang/rho/commit/b289de6762a9f324072d7887d61d2ded9f4e97e2))
* **windows:** repair workflows, process cleanup, and terminal input ([#1226](https://github.com/matthewyjiang/rho/issues/1226)) ([8ec7d1a](https://github.com/matthewyjiang/rho/commit/8ec7d1accd80f3d4c5da3f5ae056a0c3e83cb654))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 5.5.0 to 5.4.1
    * rho-providers bumped from 2.7.0 to 2.8.0

## [2.11.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.10.0...rho-coding-agent-v2.11.0) (2026-09-12)


### Features

* **agents:** make delegation background-only ([#1217](https://github.com/matthewyjiang/rho/issues/1217)) ([4e74c0c](https://github.com/matthewyjiang/rho/commit/4e74c0ccdd1ebe29ad3f3b138b67e33d873ad285))
* **cli:** choose a model before editing its prompt ([#1216](https://github.com/matthewyjiang/rho/issues/1216)) ([d725f93](https://github.com/matthewyjiang/rho/commit/d725f93092aef6eeff1bbeb1bc15b8f203586f3b))
* **sessions:** search prior work without replaying transcripts ([#1212](https://github.com/matthewyjiang/rho/issues/1212)) ([0b8888a](https://github.com/matthewyjiang/rho/commit/0b8888a527033210df145aedbea654d3a7640acd))
* **tui:** change permission modes with a slash command ([#1213](https://github.com/matthewyjiang/rho/issues/1213)) ([cad1529](https://github.com/matthewyjiang/rho/commit/cad1529e746c8ddd622e77cfaa7dc3c83b919164))


### Bug Fixes

* **tui:** normalize unsupported reasoning when cycling pinned models ([#1210](https://github.com/matthewyjiang/rho/issues/1210)) ([d0dc6ff](https://github.com/matthewyjiang/rho/commit/d0dc6ff32fb6902ac29858df0aabb4c869488e4a))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 2.6.0 to 2.7.0

## [2.10.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.9.1...rho-coding-agent-v2.10.0) (2026-09-10)


### Features

* **cli:** add confirmed uninstall with optional data purge ([#1201](https://github.com/matthewyjiang/rho/issues/1201)) ([61e0108](https://github.com/matthewyjiang/rho/commit/61e0108e9ffc9a628d01ff39f3435b4dd49c26fc))
* **computer:** add opt-in desktop control through Cua Driver ([#1200](https://github.com/matthewyjiang/rho/issues/1200)) ([8fb622a](https://github.com/matthewyjiang/rho/commit/8fb622a7b3f5db7b756ee27892bad8723fbb4827))
* **prompts:** support model-scoped system instructions ([#1205](https://github.com/matthewyjiang/rho/issues/1205)) ([242668c](https://github.com/matthewyjiang/rho/commit/242668c00038498db3ed5effca91ebca91041315))
* **sessions:** add unsaved interactive sessions ([#1202](https://github.com/matthewyjiang/rho/issues/1202)) ([34ee5db](https://github.com/matthewyjiang/rho/commit/34ee5dbe041f7f57dff969f9d7cdd3434291cf6f))
* **web:** add firecrawl and explicit search routing ([#1206](https://github.com/matthewyjiang/rho/issues/1206)) ([8428898](https://github.com/matthewyjiang/rho/commit/84288982b1cc0e94b1fbb57e392f6331820a566c))
* **web:** select search settings with explicit pickers ([#1208](https://github.com/matthewyjiang/rho/issues/1208)) ([98b06b3](https://github.com/matthewyjiang/rho/commit/98b06b32fa03cee39f5a2e78c29385e1097cb085))


### Bug Fixes

* **codex:** remove retired gpt-5.4 models ([#1207](https://github.com/matthewyjiang/rho/issues/1207)) ([349e4df](https://github.com/matthewyjiang/rho/commit/349e4df645960d3b356e252b6abf5232d780b6a8))
* **startup:** explain waits for desktop keyring access ([#1203](https://github.com/matthewyjiang/rho/issues/1203)) ([2613377](https://github.com/matthewyjiang/rho/commit/261337783bfdbf43f7ccc28c6bc2b6507c18cc80))
* **tui:** resize generated images before rendering previews ([#1196](https://github.com/matthewyjiang/rho/issues/1196)) ([abe2ebd](https://github.com/matthewyjiang/rho/commit/abe2ebd3d6541ada1576e53ebcaee7e7039dc12d))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 2.5.1 to 2.6.0

## [2.9.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.9.0...rho-coding-agent-v2.9.1) (2026-09-07)


### Bug Fixes

* **attach:** show parent messages in subagent cards ([#1192](https://github.com/matthewyjiang/rho/issues/1192)) ([fea16f2](https://github.com/matthewyjiang/rho/commit/fea16f275874d76cd7ea829cdfc59b302d525752))
* **tui:** color parent agent-message titles with accent ([#1194](https://github.com/matthewyjiang/rho/issues/1194)) ([461f1cb](https://github.com/matthewyjiang/rho/commit/461f1cb2118b3ae7e09cf620b445f1c7977e98c4))
* **tui:** preserve markdown formatting in agent message cards ([#1190](https://github.com/matthewyjiang/rho/issues/1190)) ([99b7e5c](https://github.com/matthewyjiang/rho/commit/99b7e5c963801c01bef174866ee5de1ae66d8dd4))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 2.5.0 to 2.5.1

## [2.9.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.8.0...rho-coding-agent-v2.9.0) (2026-09-06)


### Features

* **questionnaire:** allow explicit timed fallback answers ([#1184](https://github.com/matthewyjiang/rho/issues/1184)) ([3f66de5](https://github.com/matthewyjiang/rho/commit/3f66de57ad35b82847a7e43d98eea6c667bebf30))
* **tui:** Tab completes workspace paths in the inline shell ([#1180](https://github.com/matthewyjiang/rho/issues/1180)) ([48e5c95](https://github.com/matthewyjiang/rho/commit/48e5c95ee36db42acd57c0221d7f4d81b7635c2f))


### Bug Fixes

* **permissions:** recognize questionnaire consent in auto mode ([#1188](https://github.com/matthewyjiang/rho/issues/1188)) ([df13ab1](https://github.com/matthewyjiang/rho/commit/df13ab10d82938873f1ee9afff323d550991d835))
* **titles:** stop sub-agent labels from answering task instructions ([#1187](https://github.com/matthewyjiang/rho/issues/1187)) ([07af55a](https://github.com/matthewyjiang/rho/commit/07af55a88758be5feb98a635b6177cc19db385a8))
* **tui:** keep agent notifications distinct from human messages ([#1182](https://github.com/matthewyjiang/rho/issues/1182)) ([ab689b5](https://github.com/matthewyjiang/rho/commit/ab689b54ea1471a2e2d34d295fdac8ab3dd2bb70))
* **tui:** keep side chat running when dismissed ([#1183](https://github.com/matthewyjiang/rho/issues/1183)) ([27625e8](https://github.com/matthewyjiang/rho/commit/27625e804f39f3a8afb3dc2d2b7edf7f69216839))
* **tui:** prevent notifications from splitting assistant messages ([#1186](https://github.com/matthewyjiang/rho/issues/1186)) ([0354440](https://github.com/matthewyjiang/rho/commit/0354440458f1ce3060a7be80bac19d6a00b39222))
* **tui:** remove attach command hints from agent cards ([#1185](https://github.com/matthewyjiang/rho/issues/1185)) ([50d7e38](https://github.com/matthewyjiang/rho/commit/50d7e38f2481fced7408f0bb588694dde9d88df5))
* **tui:** tell users when Claude Code usage is rate limited in /limits ([#1177](https://github.com/matthewyjiang/rho/issues/1177)) ([6218b66](https://github.com/matthewyjiang/rho/commit/6218b666b2ee9bf531faeefb3068c82e4b5e3143))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 2.4.0 to 2.5.0

## [2.8.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.7.0...rho-coding-agent-v2.8.0) (2026-09-05)


### Features

* **tui:** show task-first agent message previews ([#1162](https://github.com/matthewyjiang/rho/issues/1162)) ([ead555d](https://github.com/matthewyjiang/rho/commit/ead555dd976b62f7fd1d7ec1350da97c44c3dbcb))


### Bug Fixes

* **agents:** resolve host auth for the target provider ([#1170](https://github.com/matthewyjiang/rho/issues/1170)) ([66bd205](https://github.com/matthewyjiang/rho/commit/66bd2051fec65bb8ce4ee9b6add1814dbfc4e2fa))
* **claude-code:** wait for refreshed usage before caching limits ([#1174](https://github.com/matthewyjiang/rho/issues/1174)) ([8d1ada4](https://github.com/matthewyjiang/rho/commit/8d1ada49a07f67427a9133bc5baab1b83e00609d))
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
    * rho-providers bumped from 2.3.0 to 2.4.0

## [2.7.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.6.0...rho-coding-agent-v2.7.0) (2026-09-04)


### Features

* **config:** configure auto edit tools for custom providers ([#1156](https://github.com/matthewyjiang/rho/issues/1156)) ([9a6f320](https://github.com/matthewyjiang/rho/commit/9a6f320192ce58824e521fa54b98d6c0cdf6e9ee))
* **openai:** forward mid-turn steering over the Codex websocket on gpt-6-astra ([#1150](https://github.com/matthewyjiang/rho/issues/1150)) ([3628bda](https://github.com/matthewyjiang/rho/commit/3628bda95035a5b13da18f1bd42404622d1a39cd))
* **openai:** wire async tool calling for gpt-6-astra ([#1152](https://github.com/matthewyjiang/rho/issues/1152)) ([9fcc988](https://github.com/matthewyjiang/rho/commit/9fcc9886d9905745b14dd86d36bde690648e145b))
* **tui:** confirm sends with unreplayable context instead of prompting at model switch ([#1155](https://github.com/matthewyjiang/rho/issues/1155)) ([e575220](https://github.com/matthewyjiang/rho/commit/e575220b69b2ec3e4b6144ced32240bafec21356))
* **tui:** highlight shell commands in tool cards ([#1157](https://github.com/matthewyjiang/rho/issues/1157)) ([69fc3da](https://github.com/matthewyjiang/rho/commit/69fc3da8771d56b512579d00099ad65379056818))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 2.2.0 to 2.3.0

## [2.6.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.5.0...rho-coding-agent-v2.6.0) (2026-09-03)


### Features

* **subagents:** delegate to Cursor Agent with runtime: cursor ([#1144](https://github.com/matthewyjiang/rho/issues/1144)) ([0a1c586](https://github.com/matthewyjiang/rho/commit/0a1c58631f3bf97902dbfae48e8415c3fad4d6f7))
* **subagents:** raise concurrent agent default to 10 and resize live ([#1137](https://github.com/matthewyjiang/rho/issues/1137)) ([a7073bd](https://github.com/matthewyjiang/rho/commit/a7073bd2c9ea598cedc174da19bc83000d47cc40))
* **tui:** add /refresh-models shortcut for provider lists and models.dev catalog ([#1130](https://github.com/matthewyjiang/rho/issues/1130)) ([43779bf](https://github.com/matthewyjiang/rho/commit/43779bfbe3a0c2225c1cbd6495fbab39e98ad7a1))
* **tui:** pick agent tools from a multi-select instead of typing a list ([#1145](https://github.com/matthewyjiang/rho/issues/1145)) ([86499f6](https://github.com/matthewyjiang/rho/commit/86499f638286775361545dd4e5dde2c24e8cab87))


### Bug Fixes

* **compaction:** /compact always shrinks context on large-window models ([#1132](https://github.com/matthewyjiang/rho/issues/1132)) ([d7522b6](https://github.com/matthewyjiang/rho/commit/d7522b68b9c224e11092ad16d95717156b6b7452))
* **tools:** bash tool keeps mise/nix/direnv PATH entries from the launching shell ([#1148](https://github.com/matthewyjiang/rho/issues/1148)) ([589b890](https://github.com/matthewyjiang/rho/commit/589b8905b1c4f6cc45376cdce1bf805c10bef4fc))
* **tui:** stop clipping agent titles on the activity rail ([#1136](https://github.com/matthewyjiang/rho/issues/1136)) ([5381cc3](https://github.com/matthewyjiang/rho/commit/5381cc3deb18d3694dca9a84011958299a7fab5c))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 5.2.0 to 5.1.2
    * rho-providers bumped from 2.1.2 to 2.2.0

## [2.5.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.4.0...rho-coding-agent-v2.5.0) (2026-09-02)


### Features

* **tui:** paste clipboard text on right-click ([#1122](https://github.com/matthewyjiang/rho/issues/1122)) ([6008f36](https://github.com/matthewyjiang/rho/commit/6008f36759c0a49aee707e11d161ab7bee0acce0))
* **tui:** show the command on process cards instead of the raw id ([#1124](https://github.com/matthewyjiang/rho/issues/1124)) ([a1c1dec](https://github.com/matthewyjiang/rho/commit/a1c1dec828117d1faa8c13391280d8a06caa57e7))


### Bug Fixes

* **tui:** Kitty image previews no longer reserve blank rows under Herdr ([f11557e](https://github.com/matthewyjiang/rho/commit/f11557e19d5c3033b7b1badb56b23ce219a74375))
* **tui:** require herdr cell metrics before kitty image placements ([69dcfdc](https://github.com/matthewyjiang/rho/commit/69dcfdcc4a13b5c1d2456ed83dd8b5f8207354a0))

## [2.4.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.3.3...rho-coding-agent-v2.4.0) (2026-09-01)


### Features

* **tui:** replace doctor picker with dashboard overlay ([#1119](https://github.com/matthewyjiang/rho/issues/1119)) ([d22c5ee](https://github.com/matthewyjiang/rho/commit/d22c5eed4de4f4f3b6ab49b0f339d9f6bd0e7084))
* **tui:** show live Claude Code usage in /limits ([#1114](https://github.com/matthewyjiang/rho/issues/1114)) ([7f96487](https://github.com/matthewyjiang/rho/commit/7f96487d0325b33a46c080bec4a6073a2a9684b1))


### Bug Fixes

* **limits:** stop spurious Claude usage refresh failures on cold starts ([#1117](https://github.com/matthewyjiang/rho/issues/1117)) ([98b2a24](https://github.com/matthewyjiang/rho/commit/98b2a248dc37cf9507cab64aeae269bb1313a25d))
* **release:** stop release-please failing on the pty harness cycle ([#1116](https://github.com/matthewyjiang/rho/issues/1116)) ([a78805c](https://github.com/matthewyjiang/rho/commit/a78805cc8188085993401294e176025998c34e4c))
* **tui:** hide the caret on dismiss-only overlays ([#1112](https://github.com/matthewyjiang/rho/issues/1112)) ([9089dd0](https://github.com/matthewyjiang/rho/commit/9089dd0edfc4aa0752eb8bec65b1640cec78c6b4))
* **tui:** keep slash commands working after a trailing newline ([#1115](https://github.com/matthewyjiang/rho/issues/1115)) ([a56c19b](https://github.com/matthewyjiang/rho/commit/a56c19be4dfa9c7a352cdc7cc0741552b7a2346d))

## [2.3.3](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.3.2...rho-coding-agent-v2.3.3) (2026-08-31)


### Bug Fixes

* **tui:** keep enter on the bare command after tab completion ([#1109](https://github.com/matthewyjiang/rho/issues/1109)) ([f6b47c4](https://github.com/matthewyjiang/rho/commit/f6b47c4398ee8f7a9cc299a40f27d148e7085f16))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 2.1.1 to 2.1.2

## [2.3.2](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.3.1...rho-coding-agent-v2.3.2) (2026-08-30)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 5.1.0 to 5.1.1
    * rho-providers bumped from 2.1.0 to 2.1.1

## [2.3.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.3.0...rho-coding-agent-v2.3.1) (2026-08-30)


### Bug Fixes

* **release:** recover provider 2.1.0 ([#1099](https://github.com/matthewyjiang/rho/issues/1099)) ([15f9403](https://github.com/matthewyjiang/rho/commit/15f9403a38c9edf62f7bd46900b05299e99a48ea))
* **tui:** keep images visible across viewport clipping ([#1100](https://github.com/matthewyjiang/rho/issues/1100)) ([4c50ca6](https://github.com/matthewyjiang/rho/commit/4c50ca677a6af8fd177380d90278c7af0ca1fb88))

## [2.3.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.2.0...rho-coding-agent-v2.3.0) (2026-08-30)


### Features

* **auth:** always show a copyable login URL across every provider ([#1095](https://github.com/matthewyjiang/rho/issues/1095)) ([9e2670b](https://github.com/matthewyjiang/rho/commit/9e2670bd0892c579cad5f1d916046c16632ec9e1))
* **tui:** add /side overlay for frozen-context asides ([#1094](https://github.com/matthewyjiang/rho/issues/1094)) ([3ebbdf9](https://github.com/matthewyjiang/rho/commit/3ebbdf951f01c6a32e827d4b819bdd9441c76684))
* **tui:** make MCP tool cards readable instead of raw wire names and JSON blobs ([#1092](https://github.com/matthewyjiang/rho/issues/1092)) ([c57ba6c](https://github.com/matthewyjiang/rho/commit/c57ba6cf79a75d627af37c977c5b2d4f9535a2d7))
* **tui:** oversized mermaid diagrams now clip instead of dumping source ([#1082](https://github.com/matthewyjiang/rho/issues/1082)) ([0f52503](https://github.com/matthewyjiang/rho/commit/0f5250344452dfe4d6aaac537f6874e36ba77cad))
* **tui:** paint gitGraph, gantt, and mindmap in the transcript ([#1088](https://github.com/matthewyjiang/rho/issues/1088)) ([e22adb6](https://github.com/matthewyjiang/rho/commit/e22adb64c84d5480de317290ed8477a180e93b91))
* **tui:** print a compact session receipt after interactive exit ([#1077](https://github.com/matthewyjiang/rho/issues/1077)) ([4f75c2a](https://github.com/matthewyjiang/rho/commit/4f75c2acf885529a960b39df00422a43be8775f5))
* **tui:** stream mermaid diagrams as they arrive instead of popping in at fence close ([#1085](https://github.com/matthewyjiang/rho/issues/1085)) ([29c70cc](https://github.com/matthewyjiang/rho/commit/29c70cc5a0b28f66b13006dac8d3d6e4b01a31fa))


### Bug Fixes

* **mcp:** escape underscore-edged exported tool names ([#1096](https://github.com/matthewyjiang/rho/issues/1096)) ([86c7ea1](https://github.com/matthewyjiang/rho/commit/86c7ea15e28d4ff237823e5f1c26ae22479bcf94))
* **tui:** keep mermaid loops from gluing onto skip edges ([#1087](https://github.com/matthewyjiang/rho/issues/1087)) ([5baa60d](https://github.com/matthewyjiang/rho/commit/5baa60d6e70a422e3af045f2dd25467a5bb07c3f))
* **tui:** make add/remove diff wash visible on sampled themes ([#1086](https://github.com/matthewyjiang/rho/issues/1086)) ([4f660a0](https://github.com/matthewyjiang/rho/commit/4f660a035de61d864b992a643358758d7dee4b56))
* **tui:** place pending input below active work ([#1097](https://github.com/matthewyjiang/rho/issues/1097)) ([c3cf135](https://github.com/matthewyjiang/rho/commit/c3cf135d521fbdf5fc7ba1ecf6ae8973b5648587))
* **tui:** refresh the github pr chip after create ([#1080](https://github.com/matthewyjiang/rho/issues/1080)) ([af367bd](https://github.com/matthewyjiang/rho/commit/af367bd80a5326b26d0670842fb47d48be61cdf4))
* **tui:** render mermaid state start and end without empty boxes ([#1089](https://github.com/matthewyjiang/rho/issues/1089)) ([8545b9f](https://github.com/matthewyjiang/rho/commit/8545b9ff34a940d44a703e81df01dd45461f7be5))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 5.0.0 to 5.1.0
    * rho-providers bumped from 2.1.0 to 3.0.0

## [2.2.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.1.0...rho-coding-agent-v2.2.0) (2026-08-28)


### Features

* **mcp:** allow opt-in cleartext http for remote servers ([#1072](https://github.com/matthewyjiang/rho/issues/1072)) ([15abb91](https://github.com/matthewyjiang/rho/commit/15abb91d34c257be5f9d0ac841bde112f1b6a81a))

## [2.1.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v2.0.0...rho-coding-agent-v2.1.0) (2026-08-27)


### Features

* **tui:** show the current github pr on the statusline ([#1067](https://github.com/matthewyjiang/rho/issues/1067)) ([cccee94](https://github.com/matthewyjiang/rho/commit/cccee943c17250727447f691aac6f736e4890eb7))

## [2.0.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.49.0...rho-coding-agent-v2.0.0) (2026-08-27)


### ⚠ BREAKING CHANGES

* rho-sdk removes RunEvent::ProviderActivity and the PROVIDER_ACTIVITY_* constants, collapses ProviderStreamResetReason retryable variants into RetryableFailure { kind, retry_after }, removes ModelCallMetrics::output_tokens_per_second, adds revision to RunEvent::Failed, folds ContextEstimated into StepStarted, and replaces the stringly generation-output-token carriers with a typed ModelCallMetrics::generation_output_tokens metric and ModelEvent::GenerationOutputTokens variant. rho-providers adds ProviderId::OpenAiCompatible for config-defined hosts, folds CustomProviderOptions into CustomProviderSpec (removing the _with_lookup/ _with_options funnels), makes providers() include custom hosts (removing visible_providers), removes deprecated registry API-base re-exports and ProviderRuntime::same_family, and drops the CredentialStore parameter from OpenAiProvider::new_with_identity. rho-tools removes the edit_file tool-name alias, the write_file frontmatter alias, and the EditToolKind type alias.
* **providers:** own HTTP transport errors and collapse reqwest onto 0.13 ([#1060](https://github.com/matthewyjiang/rho/issues/1060))

### Features

* **providers:** add MiniMax as a first-party Anthropic-compatible host ([#1059](https://github.com/matthewyjiang/rho/issues/1059)) ([aa71132](https://github.com/matthewyjiang/rho/commit/aa7113215ed9601dd9bf74241a031febd9ee2c85))
* **tui:** create agents from a guided slash command ([#1057](https://github.com/matthewyjiang/rho/issues/1057)) ([b14e4d9](https://github.com/matthewyjiang/rho/commit/b14e4d9ca92c50b3c4ab7079d7cc1ed5aac3359f))
* **tui:** queue follow-ups with Ctrl+Enter when Alt+Enter is fullscreen ([#1064](https://github.com/matthewyjiang/rho/issues/1064)) ([67cd423](https://github.com/matthewyjiang/rho/commit/67cd423e8d7f8f99e23eafea425d99df53aaa910))


### Bug Fixes

* **ci:** repair macOS stdin guard and supervised approval PTY smoke ([#1055](https://github.com/matthewyjiang/rho/issues/1055)) ([8b6654f](https://github.com/matthewyjiang/rho/commit/8b6654ff86b34cd4f2a41d11520085f0a1ea5c01))
* **tui:** keep activity rail text readable on terminal themes ([#1065](https://github.com/matthewyjiang/rho/issues/1065)) ([98bb0eb](https://github.com/matthewyjiang/rho/commit/98bb0ebc1a6f1e72bac66925a0e424dd415de10f))
* **tui:** keep the history scrollbar from darkening on tool cards ([#1063](https://github.com/matthewyjiang/rho/issues/1063)) ([5f69a8c](https://github.com/matthewyjiang/rho/commit/5f69a8cee685f8500e5c2bc17b41021d98ca7afa))


### Performance Improvements

* **tls:** drop OpenSSL and run rustls+ring everywhere ([#1061](https://github.com/matthewyjiang/rho/issues/1061)) ([3ab2016](https://github.com/matthewyjiang/rho/commit/3ab20166d06d805a9554786904dc16ec2544a2c7))


### Code Refactoring

* pay down all NEXT_MAJOR debt for the next major, net -986 lines ([#1062](https://github.com/matthewyjiang/rho/issues/1062)) ([0e17bdb](https://github.com/matthewyjiang/rho/commit/0e17bdb5e9fa21440fffbbe00171830ac0d1d3c2))
* **providers:** own HTTP transport errors and collapse reqwest onto 0.13 ([#1060](https://github.com/matthewyjiang/rho/issues/1060)) ([701dd29](https://github.com/matthewyjiang/rho/commit/701dd297d1b3e17df55f9dbf6f13e9c2a1d0ccb5))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 1.11.0 to 2.0.0

## [1.49.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.48.0...rho-coding-agent-v1.49.0) (2026-08-26)


### Features

* **tui:** make the activity rail a trustworthy ambient view of agents and jobs ([#1049](https://github.com/matthewyjiang/rho/issues/1049)) ([d1c2289](https://github.com/matthewyjiang/rho/commit/d1c2289d8fc1d94212d5dbcd46bac97a71513010))


### Bug Fixes

* **tui:** clear bare slash when Esc dismisses command palette ([#1054](https://github.com/matthewyjiang/rho/issues/1054)) ([465897d](https://github.com/matthewyjiang/rho/commit/465897de2b9175215cf6f71531f601ffe0c95926))
* **tui:** keep critical context fill visible in narrow statuslines ([#1052](https://github.com/matthewyjiang/rho/issues/1052)) ([e497dbd](https://github.com/matthewyjiang/rho/commit/e497dbd1dc9103fd1e35cfde4cf8d7f34b37c120))
* **tui:** unify key hints, picker titles, and transcript errors ([#1053](https://github.com/matthewyjiang/rho/issues/1053)) ([8dbb2a5](https://github.com/matthewyjiang/rho/commit/8dbb2a568263234c6eb4140df34252a04f27e93c))
* **tui:** use plain language in session delete confirms ([#1051](https://github.com/matthewyjiang/rho/issues/1051)) ([55ccd83](https://github.com/matthewyjiang/rho/commit/55ccd83d3c2b700180c57668a548dcb0e9cc297e))

## [1.48.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.47.1...rho-coding-agent-v1.48.0) (2026-08-25)


### Features

* **attach:** show reasoning level next to model and provider ([#1044](https://github.com/matthewyjiang/rho/issues/1044)) ([2b1f912](https://github.com/matthewyjiang/rho/commit/2b1f912e1233b5769e250a4bf53538661afa9126))
* **providers:** let custom hosts speak OpenAI Responses ([#1041](https://github.com/matthewyjiang/rho/issues/1041)) ([381383d](https://github.com/matthewyjiang/rho/commit/381383d9f5f5d13746e23518d152075b63e6128d))
* **tui:** explain hidden tool cards in zen mode ([#1037](https://github.com/matthewyjiang/rho/issues/1037)) ([f523866](https://github.com/matthewyjiang/rho/commit/f523866e8cf9dd459cedde2cfb8858700944f1d0))
* **tui:** pick Chat Completions or Responses when adding a custom host ([#1042](https://github.com/matthewyjiang/rho/issues/1042)) ([586c995](https://github.com/matthewyjiang/rho/commit/586c9954134f1b241ee6e5d8a31056d22977be8e))
* **tui:** show how long a turn took ([#1038](https://github.com/matthewyjiang/rho/issues/1038)) ([7b45897](https://github.com/matthewyjiang/rho/commit/7b458979af6250f159e26005acef0988ccb5bd5a))


### Bug Fixes

* **permission:** stop silent reads of files outside the workspace ([#1033](https://github.com/matthewyjiang/rho/issues/1033)) ([21e5e20](https://github.com/matthewyjiang/rho/commit/21e5e20d5727b6c72132c819495114d3d9788150))
* **plugins:** gate project plugins behind workspace trust ([#1030](https://github.com/matthewyjiang/rho/issues/1030)) ([60297fc](https://github.com/matthewyjiang/rho/commit/60297fc5396f53729f78c0b5e034d96748fc9abe))
* **providers:** keep prompt-cache hits across tool turns ([#1040](https://github.com/matthewyjiang/rho/issues/1040)) ([e139d99](https://github.com/matthewyjiang/rho/commit/e139d99e6abb4e0ee9315305958e357da3afe715))
* **tui:** applied steers now show up in the transcript ([#1032](https://github.com/matthewyjiang/rho/issues/1032)) ([48ee37f](https://github.com/matthewyjiang/rho/commit/48ee37f4aa21aae896a02c24e4eadaaad1242523))
* **tui:** keep empty /model guidance in the transcript ([#1034](https://github.com/matthewyjiang/rho/issues/1034)) ([42e7e87](https://github.com/matthewyjiang/rho/commit/42e7e8792786a2f16373181b7a9acd2c8a9e6dfd))
* **tui:** keep Thinking... on the Thought for row ([#1047](https://github.com/matthewyjiang/rho/issues/1047)) ([9f01d0b](https://github.com/matthewyjiang/rho/commit/9f01d0b560644d8707cc6164e229c9d03defd4c5))
* **tui:** keep Worked for off the last line of the reply ([#1046](https://github.com/matthewyjiang/rho/issues/1046)) ([eb3099d](https://github.com/matthewyjiang/rho/commit/eb3099d941305268ea3d28194392af6c38a62dd6))
* **tui:** make active-turn controls visible ([#1028](https://github.com/matthewyjiang/rho/issues/1028)) ([1246e44](https://github.com/matthewyjiang/rho/commit/1246e4458ab842384c21de9de935f2da5ff5697a))


### Performance Improvements

* cut hot-path costs in grep, session persistence, and live TUI rendering ([#1027](https://github.com/matthewyjiang/rho/issues/1027)) ([9cf4ad7](https://github.com/matthewyjiang/rho/commit/9cf4ad73149ebcaffbe760481618cac9bb02a061))
* **tui:** keep long streamed replies from stalling on open fences ([#1043](https://github.com/matthewyjiang/rho/issues/1043)) ([4d5adfa](https://github.com/matthewyjiang/rho/commit/4d5adfab9421f98f987eee7a9f1e0d03de6e53d1))

## [1.47.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.47.0...rho-coding-agent-v1.47.1) (2026-08-22)


### Bug Fixes

* **process:** terminate process tree when shell leader exits ([#1023](https://github.com/matthewyjiang/rho/issues/1023)) ([d53747e](https://github.com/matthewyjiang/rho/commit/d53747e16ba2553543de4c21493d16c8d8a9f228))

## [1.47.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.46.0...rho-coding-agent-v1.47.0) (2026-08-21)


### Features

* **acp:** let hosts discover and switch models per-session ([#1012](https://github.com/matthewyjiang/rho/issues/1012)) ([9ddaf37](https://github.com/matthewyjiang/rho/commit/9ddaf373c90565248896044e57fa9d7da8c8efee))
* **acp:** let hosts set reasoning through thought_level ([#1015](https://github.com/matthewyjiang/rho/issues/1015)) ([5cda8e8](https://github.com/matthewyjiang/rho/commit/5cda8e8308682fa13c9d6001ec12989f0d030bb4))
* **attach:** show live tok/s in the subagent attach header ([#1011](https://github.com/matthewyjiang/rho/issues/1011)) ([75f2db5](https://github.com/matthewyjiang/rho/commit/75f2db5dd9c61e07436f2d4775111fb9e9b6b98c))
* **tui:** bundle popular color schemes as built-in themes ([#1014](https://github.com/matthewyjiang/rho/issues/1014)) ([b0a1ad6](https://github.com/matthewyjiang/rho/commit/b0a1ad622f19684d1b47e528171e38225031c04e))
* **tui:** flag finished turns on the jump chip and toast collapsed pastes ([#1021](https://github.com/matthewyjiang/rho/issues/1021)) ([a16a4d4](https://github.com/matthewyjiang/rho/commit/a16a4d4de94ac1c09a39ed9970dce0cf74053569))


### Bug Fixes

* **subagents:** tolerate concurrent session subagents dir creation ([#1020](https://github.com/matthewyjiang/rho/issues/1020)) ([0a68625](https://github.com/matthewyjiang/rho/commit/0a68625102e153321119d98ca7655e18e36e6890))
* **tui:** show context tokens when no window limit is reported ([#1019](https://github.com/matthewyjiang/rho/issues/1019)) ([a4d8909](https://github.com/matthewyjiang/rho/commit/a4d890987535c09c1ac8469977e87c1100b6a9df))


### Performance Improvements

* cut per-frame palette discovery, layout rework, and git spawn churn ([#1017](https://github.com/matthewyjiang/rho/issues/1017)) ([39952ce](https://github.com/matthewyjiang/rho/commit/39952ce4177da242f172b6a6bbcc30721424924b))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 4.1.1 to 4.2.0
    * rho-providers bumped from 1.9.0 to 1.9.1

## [1.46.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.45.0...rho-coding-agent-v1.46.0) (2026-08-20)


### Features

* **cli:** open the tui with the first prompt already running ([#1003](https://github.com/matthewyjiang/rho/issues/1003)) ([20b9d43](https://github.com/matthewyjiang/rho/commit/20b9d43b4dcb71f231f1022e7c2e4c4d48a8a9b4))
* **providers:** look up models.dev from custom host model ids ([#1004](https://github.com/matthewyjiang/rho/issues/1004)) ([da477da](https://github.com/matthewyjiang/rho/commit/da477da84b401f3bc2b299e481851dfd5278aded))
* **tools:** mint hashline tags only for the hashline edit tool ([#1000](https://github.com/matthewyjiang/rho/issues/1000)) ([2fa3c2c](https://github.com/matthewyjiang/rho/commit/2fa3c2c35280f79cb53826cf3cc863421fcd18d0))
* **tui:** add /copy for the last assistant message ([#998](https://github.com/matthewyjiang/rho/issues/998)) ([991c147](https://github.com/matthewyjiang/rho/commit/991c1471a94e67260ef3bad3aa986166903920df))
* **tui:** watch subagents in the same terminal ([#1002](https://github.com/matthewyjiang/rho/issues/1002)) ([966f3e8](https://github.com/matthewyjiang/rho/commit/966f3e8315f8d2c39f91ef31577aa4b81f3a1e80))


### Bug Fixes

* **tui:** filter /agents reasoning choices by models.dev capabilities ([#1005](https://github.com/matthewyjiang/rho/issues/1005)) ([098a9d1](https://github.com/matthewyjiang/rho/commit/098a9d1d7d4c0aacd64ee734262fa51a78b0e1ed))
* **tui:** stop openai-compatible cost jumping on submit ([#1008](https://github.com/matthewyjiang/rho/issues/1008)) ([51f881f](https://github.com/matthewyjiang/rho/commit/51f881f68d663b1d15a0b280f0fef76cbcf9a8ba))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 4.1.0 to 4.1.1
    * rho-providers bumped from 1.8.0 to 1.9.0

## [1.45.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.44.0...rho-coding-agent-v1.45.0) (2026-08-18)


### Features

* **providers:** read Ollama context and thinking from native tags ([#993](https://github.com/matthewyjiang/rho/issues/993)) ([dfd0f01](https://github.com/matthewyjiang/rho/commit/dfd0f0145ac26a34365f16446bc924ef1de125b5))
* **providers:** set up ollama through /login instead of first-run defaults ([#994](https://github.com/matthewyjiang/rho/issues/994)) ([1fbe5f8](https://github.com/matthewyjiang/rho/commit/1fbe5f853d9f9b8f02251b5e9dbad2258e82a20c))
* **tui:** cycle pinned models without opening the catalogue ([#988](https://github.com/matthewyjiang/rho/issues/988)) ([c0d0292](https://github.com/matthewyjiang/rho/commit/c0d029261852a91ae24ec5ced355de8ef7c876f9))
* **tui:** show prompt-cache misses in /info and optional notices ([#989](https://github.com/matthewyjiang/rho/issues/989)) ([4b35cb6](https://github.com/matthewyjiang/rho/commit/4b35cb661a75e355bd0405a39a7b1dcace7a1c43))


### Bug Fixes

* **providers:** keep a stored custom key after /login and restart ([#995](https://github.com/matthewyjiang/rho/issues/995)) ([5e404f6](https://github.com/matthewyjiang/rho/commit/5e404f6d584dcfe1ec22ffbe2fa2b472754d6cca))
* **tui:** keep picker keybinds from clipping mid-hint ([#996](https://github.com/matthewyjiang/rho/issues/996)) ([f7bca1e](https://github.com/matthewyjiang/rho/commit/f7bca1eedbb2c6f1b86bc14426a5d30948b9d614))
* **tui:** keep up-arrow history out of the command palette ([#990](https://github.com/matthewyjiang/rho/issues/990)) ([3a5b048](https://github.com/matthewyjiang/rho/commit/3a5b0481d6f00e54862b48af6cfb37cd31549631))

## [1.44.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.43.1...rho-coding-agent-v1.44.0) (2026-08-18)


### Features

* **providers:** let /login add custom hosts that work with CLIProxyAPI ([#984](https://github.com/matthewyjiang/rho/issues/984)) ([5ec9a44](https://github.com/matthewyjiang/rho/commit/5ec9a445db5ff9c47cc814d2cbd282172c827a5a))
* **tui:** keep up-arrow prompts across sessions ([#982](https://github.com/matthewyjiang/rho/issues/982)) ([5ec18c2](https://github.com/matthewyjiang/rho/commit/5ec18c240d49a4473203b10969b7e3445873a4e4))
* **tui:** regroup the /config category browser ([#983](https://github.com/matthewyjiang/rho/issues/983)) ([bf0008b](https://github.com/matthewyjiang/rho/commit/bf0008bbef289d607f7fdaf2572de7005fd8efc8))


### Performance Improvements

* **tools:** cut tokens from web, process, and shell results ([#980](https://github.com/matthewyjiang/rho/issues/980)) ([c103ec0](https://github.com/matthewyjiang/rho/commit/c103ec0d6d46896f735074413369cc471c95a750))
* **tui:** make rho attach scrolling smooth on long transcripts ([#985](https://github.com/matthewyjiang/rho/issues/985)) ([8e1e243](https://github.com/matthewyjiang/rho/commit/8e1e2430c026d9adc6b968dfed0ab89fcdc5513e))

## [1.43.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.43.0...rho-coding-agent-v1.43.1) (2026-08-17)


### Performance Improvements

* **tui:** keep first resume paint off the syntax dump ([#972](https://github.com/matthewyjiang/rho/issues/972)) ([81aa8fa](https://github.com/matthewyjiang/rho/commit/81aa8fa0248255efa6567a83095b05123a773b10))
* **web:** stop keeping every fetched page in ram ([#977](https://github.com/matthewyjiang/rho/issues/977)) ([4b392e8](https://github.com/matthewyjiang/rho/commit/4b392e8c1dbeda2bbd7cbe206320962100514a60))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 1.6.0 to 1.6.1

## [1.43.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.42.0...rho-coding-agent-v1.43.0) (2026-08-17)


### Features

* **tui:** show the advisor on the composer divider ([#968](https://github.com/matthewyjiang/rho/issues/968)) ([3af67ce](https://github.com/matthewyjiang/rho/commit/3af67ce3da780dedc0fe35c28e82bcaf0fc7e858))
* **xai:** let grok generate and edit images in the conversation ([#967](https://github.com/matthewyjiang/rho/issues/967)) ([47c03c1](https://github.com/matthewyjiang/rho/commit/47c03c1d2b13864d32a69b27c21da4db54572e0e))


### Bug Fixes

* **advisor:** discourage first-turn advisor calls ([#969](https://github.com/matthewyjiang/rho/issues/969)) ([cec3198](https://github.com/matthewyjiang/rho/commit/cec3198841c18ae9d75459f3efd3c3a6f38ab011))
* **advisor:** stop the reviewer from inventing empty-call failures ([#961](https://github.com/matthewyjiang/rho/issues/961)) ([061fbbe](https://github.com/matthewyjiang/rho/commit/061fbbe7040eebbc1caa07021b1e1c609fc6ea09))
* **models:** stop clamping GPT-5.5 and GPT-5.6 context to 272k ([#966](https://github.com/matthewyjiang/rho/issues/966)) ([c5984e5](https://github.com/matthewyjiang/rho/commit/c5984e5d04d6f4ab1d24c250cb6b2e74c4362187))


### Performance Improvements

* **session:** keep one transcript in ram instead of one per turn ([#964](https://github.com/matthewyjiang/rho/issues/964)) ([c2a0c7d](https://github.com/matthewyjiang/rho/commit/c2a0c7d1a82036743789df3d571f9e062840bfa4))
* **tui:** stop keeping a second transcript after resume ([#965](https://github.com/matthewyjiang/rho/issues/965)) ([52fd5c6](https://github.com/matthewyjiang/rho/commit/52fd5c68457c9114d258148c2ea8c10e86b70e4e))

## [1.42.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.41.0...rho-coding-agent-v1.42.0) (2026-08-16)


### Features

* **tui:** add /clear and /usage command aliases ([#942](https://github.com/matthewyjiang/rho/issues/942)) ([312ada1](https://github.com/matthewyjiang/rho/commit/312ada1608d93984904e1b3481d86b8aa0128397))
* **tui:** pick running subagents by title instead of run id ([#950](https://github.com/matthewyjiang/rho/issues/950)) ([dffd205](https://github.com/matthewyjiang/rho/commit/dffd2053eb4d22bc0b86d364c31fc44c8317667d))


### Bug Fixes

* **attach:** list only this directory's subagents in the picker ([#951](https://github.com/matthewyjiang/rho/issues/951)) ([9fc35d9](https://github.com/matthewyjiang/rho/commit/9fc35d99b6c0d004788d802cacfd3fd8920210d9))
* **attach:** open an empty picker and include finished runs ([#955](https://github.com/matthewyjiang/rho/issues/955)) ([7055695](https://github.com/matthewyjiang/rho/commit/7055695654674f4b051e3adcc589ed6adb049acf))
* **tui:** keep full resume scrollback ([#956](https://github.com/matthewyjiang/rho/issues/956)) ([553f3fc](https://github.com/matthewyjiang/rho/commit/553f3fc0d5305189f6cadf5c003fd2d5b6eb4b89))
* **tui:** let you cancel claude-code login before the handoff ([#953](https://github.com/matthewyjiang/rho/issues/953)) ([849ba3b](https://github.com/matthewyjiang/rho/commit/849ba3b74ad3eb34afd20e0bb9ab1e17addb4d72))
* **tui:** let you type while compact runs on the main loop ([#957](https://github.com/matthewyjiang/rho/issues/957)) ([07ef7c1](https://github.com/matthewyjiang/rho/commit/07ef7c14719427e4a77a23056761ca6f7532954f))


### Performance Improvements

* shrink release binary 38% and stop repeating startup work ([#947](https://github.com/matthewyjiang/rho/issues/947)) ([3fc397d](https://github.com/matthewyjiang/rho/commit/3fc397dd8d2926c20354471741a4d74a873a82c1))
* **tui:** paint the first frame before MCP connect and other startup tails ([#948](https://github.com/matthewyjiang/rho/issues/948)) ([cdc1bbf](https://github.com/matthewyjiang/rho/commit/cdc1bbfeabd93bf2bf5b615911048a2eebb6a947))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 1.4.0 to 1.5.0

## [1.41.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.40.1...rho-coding-agent-v1.41.0) (2026-08-15)


### Features

* **tui:** lift tool-card text on hover in main TUI and attach ([#928](https://github.com/matthewyjiang/rho/issues/928)) ([344f79a](https://github.com/matthewyjiang/rho/commit/344f79a49cf5c4fa754c87a18d6b53b34bcffe5d))
* **tui:** show /limits in a single-pane overlay ([#940](https://github.com/matthewyjiang/rho/issues/940)) ([273b830](https://github.com/matthewyjiang/rho/commit/273b830d42b8225eb7dbc416515aacbeb1567590))
* **tui:** show live background processes in the activity rail ([#935](https://github.com/matthewyjiang/rho/issues/935)) ([f396b72](https://github.com/matthewyjiang/rho/commit/f396b72542abf17c2ef108c91bfa04351125031a))
* **tui:** show OpenCode Go usage bars in /limits ([#930](https://github.com/matthewyjiang/rho/issues/930)) ([2ea9628](https://github.com/matthewyjiang/rho/commit/2ea9628e05f6118677bc7f508d125a389150c98e))
* **tui:** wake the agent when a background process exits ([#934](https://github.com/matthewyjiang/rho/issues/934)) ([b3b4ada](https://github.com/matthewyjiang/rho/commit/b3b4adac05f09390f475b7a9bde2d07976d09d5d))


### Bug Fixes

* **cli:** show changelog for dependency-only releases ([#919](https://github.com/matthewyjiang/rho/issues/919)) ([3488499](https://github.com/matthewyjiang/rho/commit/34884997edf2f582cbd1952ef530214786f19b51))
* **session:** v1 upgrades no longer write an unloadable transcript ([#939](https://github.com/matthewyjiang/rho/issues/939)) ([1dc1002](https://github.com/matthewyjiang/rho/commit/1dc1002c5c60ddc2a2889a12d92ead905cd4b6d3))


### Performance Improvements

* **session:** eliminate double transcript deserialization and message clones during turn save ([#936](https://github.com/matthewyjiang/rho/issues/936)) ([4c60e8d](https://github.com/matthewyjiang/rho/commit/4c60e8d346d8318bee6bbde984e69bcee2049bf3))
* **tui:** stop recompiling search regex on every painted line ([#938](https://github.com/matthewyjiang/rho/issues/938)) ([74689ae](https://github.com/matthewyjiang/rho/commit/74689ae30ec784b5a49fcbfb3df8e0bcddc0fd4e))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 4.0.0 to 4.0.1
    * rho-providers bumped from 1.3.1 to 1.4.0

## [1.40.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.40.0...rho-coding-agent-v1.40.1) (2026-08-14)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 1.3.0 to 1.3.1

## [1.40.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.39.1...rho-coding-agent-v1.40.0) (2026-08-14)


### Features

* **attach:** expand tool cards on click and ctrl+o ([#911](https://github.com/matthewyjiang/rho/issues/911)) ([061bf10](https://github.com/matthewyjiang/rho/commit/061bf10e1aa28b435eac2a9a46458074ec2c15f3))
* **claude-cli:** show Claude tool names on attach cards ([#909](https://github.com/matthewyjiang/rho/issues/909)) ([1bcdaba](https://github.com/matthewyjiang/rho/commit/1bcdabaf2bdf1a5d991adf6330b95f1bddaf503f))
* **cli:** let editor hosts drive Rho over stdio ([#910](https://github.com/matthewyjiang/rho/issues/910)) ([3f10136](https://github.com/matthewyjiang/rho/commit/3f10136d39ed6a428a4b4e7dca40c2fec882fe67))
* **providers:** sign in to OpenCode Go and use its models ([#913](https://github.com/matthewyjiang/rho/issues/913)) ([db501a6](https://github.com/matthewyjiang/rho/commit/db501a6ab5b64c44114d6ecf1a1bf3a75ac597b6))


### Bug Fixes

* **anthropic:** derive reasoning levels from models api capabilities ([#907](https://github.com/matthewyjiang/rho/issues/907)) ([f057529](https://github.com/matthewyjiang/rho/commit/f057529128be880c640e5dd9b5d5e42071eed792))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 1.2.2 to 1.3.0

## [1.39.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.39.0...rho-coding-agent-v1.39.1) (2026-08-14)


### Bug Fixes

* **anthropic:** stop opus 5 from sending thinking.type.enabled ([#904](https://github.com/matthewyjiang/rho/issues/904)) ([d76a398](https://github.com/matthewyjiang/rho/commit/d76a3984d37d299850de6fabf9d7135c047c137c))
* **claude-cli:** keep Auto dontAsk on the bound tool set ([#903](https://github.com/matthewyjiang/rho/issues/903)) ([fb2de07](https://github.com/matthewyjiang/rho/commit/fb2de0793939ce4034303718efadb03fba858ab9))
* **skills:** load skills with nested metadata ([#901](https://github.com/matthewyjiang/rho/issues/901)) ([b75c6e6](https://github.com/matthewyjiang/rho/commit/b75c6e69ad1310a18dd54f3900f8f8f323ff9c47))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 1.2.0 to 1.2.1

## [1.39.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.38.2...rho-coding-agent-v1.39.0) (2026-08-13)


### Features

* **permission:** let Auto skip review of tracked workspace edits ([#892](https://github.com/matthewyjiang/rho/issues/892)) ([2babff2](https://github.com/matthewyjiang/rho/commit/2babff25ddd4788433adbdb40babf38a59c4ec29))
* **permission:** screen Auto requests with a two-stage classifier ([#893](https://github.com/matthewyjiang/rho/issues/893)) ([4149f11](https://github.com/matthewyjiang/rho/commit/4149f1157aa2c8ee10561a21a919a0e530b8f3cc))
* **providers:** let config name openai-compatible hosts ([#888](https://github.com/matthewyjiang/rho/issues/888)) ([a87649a](https://github.com/matthewyjiang/rho/commit/a87649a9e76332f53f125c52e7eccd8a14bc14f1))

## [1.38.2](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.38.1...rho-coding-agent-v1.38.2) (2026-08-12)


### Bug Fixes

* **xai:** add grok-4.6 to the static model allowlist ([#882](https://github.com/matthewyjiang/rho/issues/882)) ([52ebd71](https://github.com/matthewyjiang/rho/commit/52ebd716456edcd9bd41d44d35afc7fc283cb31c))


### Performance Improvements

* **tui:** scale render hot paths for long transcripts ([#876](https://github.com/matthewyjiang/rho/issues/876)) ([62d2500](https://github.com/matthewyjiang/rho/commit/62d25006e104887654962c821578c4e1158b1425))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 1.1.0 to 1.1.1

## [1.38.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.38.0...rho-coding-agent-v1.38.1) (2026-08-12)


### Bug Fixes

* **tui:** prompt for Auto classifier model at startup ([#877](https://github.com/matthewyjiang/rho/issues/877)) ([c8cba48](https://github.com/matthewyjiang/rho/commit/c8cba4879f6e7b698412ee098ee86ea506deed85))

## [1.38.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.37.0...rho-coding-agent-v1.38.0) (2026-08-12)


### Features

* **attach:** honor hide-reasoning and other display config ([#873](https://github.com/matthewyjiang/rho/issues/873)) ([813f22f](https://github.com/matthewyjiang/rho/commit/813f22ff4651da1c716ad13dcb6e4553ca3f117d))
* **permission:** rename Auto to Bypass and add classifier Auto ([#870](https://github.com/matthewyjiang/rho/issues/870)) ([3192daa](https://github.com/matthewyjiang/rho/commit/3192daa713f7202f44727ec4acb83d0c646d1286))
* **tui:** count up shell runtime next to timeout ([#871](https://github.com/matthewyjiang/rho/issues/871)) ([7c55124](https://github.com/matthewyjiang/rho/commit/7c55124aa43fb40db414c7be01ab68e36dfb0441))


### Performance Improvements

* **tui:** stop long transcripts rebuilding on image-budget jitter ([#874](https://github.com/matthewyjiang/rho/issues/874)) ([c888e94](https://github.com/matthewyjiang/rho/commit/c888e946599dba4f9afcf01d1d4f4927772f8249))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 3.1.0 to 4.0.0
    * rho-providers bumped from 1.0.0 to 1.1.0

## [1.37.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.36.0...rho-coding-agent-v1.37.0) (2026-08-12)


### Features

* **tui:** keep Entry::Error readable without color ([#866](https://github.com/matthewyjiang/rho/issues/866)) ([1cf70d2](https://github.com/matthewyjiang/rho/commit/1cf70d2f13b85651131864f22cc2b06f1755ea02))
* **tui:** soft-wash diff add/remove rows with readable content ([#867](https://github.com/matthewyjiang/rho/issues/867)) ([bfccb02](https://github.com/matthewyjiang/rho/commit/bfccb02516e71d187f4799d3692c9750a19e9c09))

## [1.36.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.35.0...rho-coding-agent-v1.36.0) (2026-08-11)


### Features

* **prompt:** tell the agent which model runs it, its subagents, and the advisor ([#860](https://github.com/matthewyjiang/rho/issues/860)) ([d18c377](https://github.com/matthewyjiang/rho/commit/d18c3774a20657cc1214e2936251cc993b69dd14))


### Bug Fixes

* **prompt:** wait for catalog names before model labels ([#863](https://github.com/matthewyjiang/rho/issues/863)) ([71fa544](https://github.com/matthewyjiang/rho/commit/71fa544e86e5dd046b898be76632996d92915c19))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 0.21.0 to 1.0.0

## [1.35.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.34.1...rho-coding-agent-v1.35.0) (2026-08-11)


### Features

* **prompt:** prefer top-down mermaid flowcharts ([#849](https://github.com/matthewyjiang/rho/issues/849)) ([ed7d59a](https://github.com/matthewyjiang/rho/commit/ed7d59ae39d24ddc7a08a69f441309c126ca0981))
* **prompt:** put session cwd in the system prompt ([#857](https://github.com/matthewyjiang/rho/issues/857)) ([e614d9b](https://github.com/matthewyjiang/rho/commit/e614d9b942869caa6cd36139bc08ad038c63b982))
* **subagents:** add parent-child plain-text messaging for Rho runtime ([#852](https://github.com/matthewyjiang/rho/issues/852)) ([dd25d8e](https://github.com/matthewyjiang/rho/commit/dd25d8e3e48fd531e777e31fcad9c948a2a9ebfe))
* **subagents:** enable parent messaging for claude-cli children ([#854](https://github.com/matthewyjiang/rho/issues/854)) ([22caf60](https://github.com/matthewyjiang/rho/commit/22caf6070f32b5152913255bbdd050091eba90cc))
* **tui:** scale feed image height with the history viewport ([#856](https://github.com/matthewyjiang/rho/issues/856)) ([3bee525](https://github.com/matthewyjiang/rho/commit/3bee5251f7f2e61e19cbdf7cfd8c85d32b891ac8))


### Bug Fixes

* **advisor:** stop Claude plan mode from poisoning guidance ([#853](https://github.com/matthewyjiang/rho/issues/853)) ([5209474](https://github.com/matthewyjiang/rho/commit/52094742d99a2f53fa2bafb377f4df44abba0f39))
* **subagents:** allow questionnaire on parent-bridged delegated runs ([#851](https://github.com/matthewyjiang/rho/issues/851)) ([127510b](https://github.com/matthewyjiang/rho/commit/127510bd0a7098233f5d46ee7b7a13f82e754f87))
* **tui:** stop link underlines from spilling into gutters ([#858](https://github.com/matthewyjiang/rho/issues/858)) ([fdde28c](https://github.com/matthewyjiang/rho/commit/fdde28cd28eb5913e4a1b5dea2ca742fa29e552c))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 2.1.0 to 3.0.0
    * rho-providers bumped from 0.19.1 to 0.20.0

## [1.34.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.34.0...rho-coding-agent-v1.34.1) (2026-08-10)


### Bug Fixes

* **claude:** surface stream-json API errors on nonzero exit ([#847](https://github.com/matthewyjiang/rho/issues/847)) ([29ac39c](https://github.com/matthewyjiang/rho/commit/29ac39cd3b59e4bd9c7b850488cc108b9a0b41ba))
* **tui:** lead approval prompts with the command ([#846](https://github.com/matthewyjiang/rho/issues/846)) ([413063c](https://github.com/matthewyjiang/rho/commit/413063c9d169e10ca369d83172fbbb952619f07c))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 0.19.0 to 0.19.1

## [1.34.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.33.1...rho-coding-agent-v1.34.0) (2026-08-10)


### Features

* **advisor:** run the advisor on Claude Code from the model picker ([#833](https://github.com/matthewyjiang/rho/issues/833)) ([b663739](https://github.com/matthewyjiang/rho/commit/b6637391a4ade6edcc14bc5b98d7f7790d5a0a68))
* **config:** mid-session edit tool, advisor, and auto preference ([#840](https://github.com/matthewyjiang/rho/issues/840)) ([423d026](https://github.com/matthewyjiang/rho/commit/423d02690edee36a6dc692ac25d8fd9013d33139))
* **mcp:** add prompts, resources, elicitation, and sampling ([#837](https://github.com/matthewyjiang/rho/issues/837)) ([29cf0ea](https://github.com/matthewyjiang/rho/commit/29cf0ea8e6179df94826c18b857cf6f20120be3e))
* **mcp:** answer server-initiated protocol traffic ([#834](https://github.com/matthewyjiang/rho/issues/834)) ([95104ea](https://github.com/matthewyjiang/rho/commit/95104ea6f4bb910604688b69b0724cccc90dde9a))
* **mcp:** authorize remote servers with OAuth 2.1 ([#838](https://github.com/matthewyjiang/rho/issues/838)) ([1971a19](https://github.com/matthewyjiang/rho/commit/1971a19a0e425f7a2b4887757b2a25c6e250ffca))
* **mcp:** render tool results by content kind ([#836](https://github.com/matthewyjiang/rho/issues/836)) ([9ac86ea](https://github.com/matthewyjiang/rho/commit/9ac86ead85ce742a1d3567f94000174ca636a0ab))
* **tui:** make the composer mouse-selectable ([#832](https://github.com/matthewyjiang/rho/issues/832)) ([3cc9490](https://github.com/matthewyjiang/rho/commit/3cc9490f724a077ea69f19fd8599eaefeb7aac11))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.18.0 to 2.0.0
    * rho-providers bumped from 0.18.2 to 0.19.0

## [1.33.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.33.0...rho-coding-agent-v1.33.1) (2026-08-08)


### Bug Fixes

* **tui:** compile smoke_injection for release chrome version ([#828](https://github.com/matthewyjiang/rho/issues/828)) ([3ef3357](https://github.com/matthewyjiang/rho/commit/3ef335773845e583789c1540ad5498e35a38c883))

## [1.33.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.32.2...rho-coding-agent-v1.33.0) (2026-08-08)


### Features

* **tools:** add selectable edit formats ([#820](https://github.com/matthewyjiang/rho/issues/820)) ([5db37d0](https://github.com/matthewyjiang/rho/commit/5db37d0bf714afbf28e91e3f0e66c2e8b807b659))
* **tui:** add /sessions hub for cross-directory session management ([#818](https://github.com/matthewyjiang/rho/issues/818)) ([5a933db](https://github.com/matthewyjiang/rho/commit/5a933db1cb5c1c6029234a8be8ef54eaa1f824b6))
* **tui:** borderless code, mermaid, and math blocks with syntect highlighting ([#825](https://github.com/matthewyjiang/rho/issues/825)) ([f0614a8](https://github.com/matthewyjiang/rho/commit/f0614a88d035f0465adbddccc830207d5366450f))
* **tui:** selectable color themes with live preview ([#817](https://github.com/matthewyjiang/rho/issues/817)) ([c43ba0e](https://github.com/matthewyjiang/rho/commit/c43ba0efbd89ee7eb88ff4716f56697c346737ff))
* **tui:** show runtime and elapsed in attach header ([#816](https://github.com/matthewyjiang/rho/issues/816)) ([0ab34fc](https://github.com/matthewyjiang/rho/commit/0ab34fc02f304d4c6f88cfc9cfb647e6a22b8397))
* **tui:** spatial workflow graph navigation, mouse pan, and skip-edge routing ([#823](https://github.com/matthewyjiang/rho/issues/823)) ([e691235](https://github.com/matthewyjiang/rho/commit/e69123517ea35fa2fb78922e8ed6da5be671cc2f))
* **tui:** unify pickers, scroll both panes, fuzzy-match visible fields, size overlays to content ([#805](https://github.com/matthewyjiang/rho/issues/805)) ([8a60fbf](https://github.com/matthewyjiang/rho/commit/8a60fbfd6761a986263c4077a81a688d37b6172a))


### Bug Fixes

* **attach:** keep recording at high token rates ([#824](https://github.com/matthewyjiang/rho/issues/824)) ([d4fec84](https://github.com/matthewyjiang/rho/commit/d4fec8494dfd125023ef1af195fede058df9a6e4))
* exclude reasoning tokens from throughput ([#819](https://github.com/matthewyjiang/rho/issues/819)) ([d261b5b](https://github.com/matthewyjiang/rho/commit/d261b5b35bfb119f49a81d83b33ca06b62b383e7))
* **tui-pty:** simplify proof-plate palette and version pin ([#810](https://github.com/matthewyjiang/rho/issues/810)) ([8553e91](https://github.com/matthewyjiang/rho/commit/8553e915e7cd4ea0ac74a8724e8d08fc634e32f3))
* **tui:** drop duplicate paths on multi-file edit cards ([#826](https://github.com/matthewyjiang/rho/issues/826)) ([16c98e3](https://github.com/matthewyjiang/rho/commit/16c98e3c1898cbb885e71366a940efeaa52aa688))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.17.2 to 1.17.3
    * rho-providers bumped from 0.18.1 to 0.18.2

## [1.32.2](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.32.1...rho-coding-agent-v1.32.2) (2026-08-07)


### Bug Fixes

* **tui:** report generation token throughput ([#803](https://github.com/matthewyjiang/rho/issues/803)) ([4772f68](https://github.com/matthewyjiang/rho/commit/4772f68ccad3fc1edf65aa666d9a49f74bfab960))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.17.1 to 1.17.2
    * rho-providers bumped from 0.18.0 to 0.18.1

## [1.32.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.32.0...rho-coding-agent-v1.32.1) (2026-08-07)


### Bug Fixes

* **advisor:** stream guidance into the tool card ([#796](https://github.com/matthewyjiang/rho/issues/796)) ([465c3ed](https://github.com/matthewyjiang/rho/commit/465c3eded483699a2a0fc397af5eec75b8720a72))

## [1.32.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.31.0...rho-coding-agent-v1.32.0) (2026-08-07)


### Features

* add native MCP client and Agent Plugins ([#776](https://github.com/matthewyjiang/rho/issues/776)) ([c148fa4](https://github.com/matthewyjiang/rho/commit/c148fa4319d37190e1c084977b573d6e4fef9ce6))
* **agents:** allow pinning auth profiles on rho agents ([#781](https://github.com/matthewyjiang/rho/issues/781)) ([3e1f691](https://github.com/matthewyjiang/rho/commit/3e1f691e693dd93bf888cb5c3eb3093a7169525a))
* **tui:** render workflow dependencies as a graph ([#779](https://github.com/matthewyjiang/rho/issues/779)) ([fc8bdd9](https://github.com/matthewyjiang/rho/commit/fc8bdd9bcfc3541fca183fc14951a03ebb1a5fe5))


### Bug Fixes

* **plugins:** silence clippy failures on main ([#790](https://github.com/matthewyjiang/rho/issues/790)) ([b44151d](https://github.com/matthewyjiang/rho/commit/b44151d0d40dfbfda4bf23b49feb88d6bb0bdff3))
* **sdk:** recover failed 1.32.0 release packaging ([#792](https://github.com/matthewyjiang/rho/issues/792)) ([a782145](https://github.com/matthewyjiang/rho/commit/a782145820f2924a47140f9e8cd8e3cbd13be8a3))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.17.0 to 1.17.1
    * rho-providers bumped from 0.17.1 to 0.18.0

## [1.31.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.30.1...rho-coding-agent-v1.31.0) (2026-08-07)


### Features

* **advisor:** add selectable advisor reasoning level ([#767](https://github.com/matthewyjiang/rho/issues/767)) ([b9eb143](https://github.com/matthewyjiang/rho/commit/b9eb1437b629aa4c7ce89ed2e8f12bea3e7d99f8))
* **tui:** fold advisor cost into session total ([#761](https://github.com/matthewyjiang/rho/issues/761)) ([2360599](https://github.com/matthewyjiang/rho/commit/23605992b408199c60cd79d9441e6aceab5bfef2))
* **tui:** render display and inline math with txm ([#770](https://github.com/matthewyjiang/rho/issues/770)) ([c681deb](https://github.com/matthewyjiang/rho/commit/c681deb6097d36dcccc5bf5f5ef05b513751f824))

## [1.30.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.30.0...rho-coding-agent-v1.30.1) (2026-08-06)


### Bug Fixes

* **providers:** source Meta Muse Spark reasoning from models.dev ([#758](https://github.com/matthewyjiang/rho/issues/758)) ([a11eea0](https://github.com/matthewyjiang/rho/commit/a11eea0756cedfd2f1bb879603355c28a9c4a037))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 0.17.0 to 0.17.1

## [1.30.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.29.1...rho-coding-agent-v1.30.0) (2026-08-06)


### Features

* add advisor mode with a selectable advisor model ([#752](https://github.com/matthewyjiang/rho/issues/752)) ([13c1ebb](https://github.com/matthewyjiang/rho/commit/13c1ebb89edfde2924ee760c7621b099fd510708))
* **providers:** add Meta Model API and collapse provider registration ([#755](https://github.com/matthewyjiang/rho/issues/755)) ([b41ef92](https://github.com/matthewyjiang/rho/commit/b41ef92dcbeeba12351df4711f4817761fda0a79))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.16.0 to 1.17.0
    * rho-providers bumped from 0.16.1 to 0.17.0

## [1.29.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.29.0...rho-coding-agent-v1.29.1) (2026-08-05)


### Bug Fixes

* **providers:** keep anthropic tool schemas typed after composition strip ([#753](https://github.com/matthewyjiang/rho/issues/753)) ([207e74c](https://github.com/matthewyjiang/rho/commit/207e74cc577d4c7c905f9bcf6b6b49e7153c9db5))
* **workflow:** raise planner RLIMIT_AS above startup VmPeak ([#749](https://github.com/matthewyjiang/rho/issues/749)) ([def515e](https://github.com/matthewyjiang/rho/commit/def515e0eea9abfaf92ee0e440b43040be5bb972))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 0.16.0 to 0.16.1

## [1.29.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.28.1...rho-coding-agent-v1.29.0) (2026-08-04)


### Features

* **providers:** add Qwen Token Plan OpenAI-compatible provider ([#738](https://github.com/matthewyjiang/rho/issues/738)) ([6aa6df2](https://github.com/matthewyjiang/rho/commit/6aa6df2e812674b721bedd3b65c7c2cdb359a1e4))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.15.2 to 1.16.0
    * rho-providers bumped from 0.15.5 to 0.16.0

## [1.28.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.28.0...rho-coding-agent-v1.28.1) (2026-08-04)


### Bug Fixes

* **tui:** collapse soft-wrap break spaces at emit ([#744](https://github.com/matthewyjiang/rho/issues/744)) ([0490a4d](https://github.com/matthewyjiang/rho/commit/0490a4d5de3d73ce69abaf48391212c12ef9c1f0))
* **tui:** keep activity rail and hide Thinking... in zen mode ([#742](https://github.com/matthewyjiang/rho/issues/742)) ([d377de7](https://github.com/matthewyjiang/rho/commit/d377de7275bfc5b7abeea5079974a24f0156b019))
* **tui:** resolve dim chrome from bright black, not white ([#741](https://github.com/matthewyjiang/rho/issues/741)) ([4b41737](https://github.com/matthewyjiang/rho/commit/4b4173784da5d9d9654f2a258661d97ff4524011))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.15.1 to 1.15.2
    * rho-providers bumped from 0.15.4 to 0.15.5

## [1.28.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.27.1...rho-coding-agent-v1.28.0) (2026-08-03)


### Features

* **cli:** expand export formats and session browsing ([#725](https://github.com/matthewyjiang/rho/issues/725)) ([037aaf5](https://github.com/matthewyjiang/rho/commit/037aaf56ed9b2cf60e1020bd18851f8d003b7046))
* **tui:** add zen mode display policy ([#736](https://github.com/matthewyjiang/rho/issues/736)) ([0f1d4c5](https://github.com/matthewyjiang/rho/commit/0f1d4c5c809240d60af179ca5afdd96096c36580))


### Bug Fixes

* **config:** warn on bad keys and stop silent CLI auto-save ([#731](https://github.com/matthewyjiang/rho/issues/731)) ([83cfa9d](https://github.com/matthewyjiang/rho/commit/83cfa9d346b8a6da5af434ce963f6108cbe8ed62))
* **providers:** surface rate-limit reset time and /limits pointer ([#733](https://github.com/matthewyjiang/rho/issues/733)) ([b9371fc](https://github.com/matthewyjiang/rho/commit/b9371fc69fb9b195f9f400d872195c91f031a6b2))
* **run:** keep error detail and stabilize automation contracts ([#735](https://github.com/matthewyjiang/rho/issues/735)) ([d7bb0dd](https://github.com/matthewyjiang/rho/commit/d7bb0ddcbc69703b5a8e1f9499792290f83985e3))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.15.0 to 1.15.1
    * rho-providers bumped from 0.15.3 to 0.15.4

## [1.27.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.27.0...rho-coding-agent-v1.27.1) (2026-08-03)


### Bug Fixes

* **errors:** print user-facing errors without Debug dumps ([#728](https://github.com/matthewyjiang/rho/issues/728)) ([e8a98d7](https://github.com/matthewyjiang/rho/commit/e8a98d72e4b8e87ac9320b4efdb8cf07b3fa887f))
* **tui:** add statusline hierarchy and severity escalation ([#720](https://github.com/matthewyjiang/rho/issues/720)) ([befb91b](https://github.com/matthewyjiang/rho/commit/befb91bdb5b750166cc6d6ebe18790c648c512a8))
* **tui:** floor terminal size and keep composer visible ([#727](https://github.com/matthewyjiang/rho/issues/727)) ([392aba1](https://github.com/matthewyjiang/rho/commit/392aba18d08e499cfbcf3babc8c2d7f4510d5a74))
* **tui:** match during-turn ctrl-c quit hint to idle ([#726](https://github.com/matthewyjiang/rho/issues/726)) ([7d8e818](https://github.com/matthewyjiang/rho/commit/7d8e818af4ce1f462c586bfcee2321d1409307ed))
* **tui:** raise paste collapse threshold to 5 lines ([#729](https://github.com/matthewyjiang/rho/issues/729)) ([7267f54](https://github.com/matthewyjiang/rho/commit/7267f54fd23aabec94a48351c8218bb9795f2ee3))
* **tui:** show relative age in resume picker ([#723](https://github.com/matthewyjiang/rho/issues/723)) ([a1654d8](https://github.com/matthewyjiang/rho/commit/a1654d85e3cbf9d71b839d05834648d98cd612e7))
* **tui:** silence routine status toast noise ([#721](https://github.com/matthewyjiang/rho/issues/721)) ([1559dae](https://github.com/matthewyjiang/rho/commit/1559daeee657fe0f96bf3e23fb349273594314b2))
* **tui:** surface structured picker key hints and empty states ([#724](https://github.com/matthewyjiang/rho/issues/724)) ([3174af7](https://github.com/matthewyjiang/rho/commit/3174af7c69297a3a93c2cbc13620a51d1590f9ea))

## [1.27.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.26.1...rho-coding-agent-v1.27.0) (2026-08-02)


### Features

* **tui:** open a full-screen setup on the first launch ([#715](https://github.com/matthewyjiang/rho/issues/715)) ([19b14b5](https://github.com/matthewyjiang/rho/commit/19b14b53c5693de91de870b4ef6b2a1ca1146e42))


### Bug Fixes

* **tui:** surface status feedback as a top-right toast ([#716](https://github.com/matthewyjiang/rho/issues/716)) ([cb4e8a5](https://github.com/matthewyjiang/rho/commit/cb4e8a599203f0d2ab30e36cdbb824e9a0242b8d))

## [1.26.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.26.0...rho-coding-agent-v1.26.1) (2026-08-02)


### Bug Fixes

* **tui:** open workflow hub when workspace has no workflows ([#693](https://github.com/matthewyjiang/rho/issues/693)) ([ff8d51c](https://github.com/matthewyjiang/rho/commit/ff8d51c680ba91f8e226624aa3c37edce579e543))

## [1.26.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.25.1...rho-coding-agent-v1.26.0) (2026-08-02)


### Features

* **skills:** add built-in rho-config skill ([#685](https://github.com/matthewyjiang/rho/issues/685)) ([91abfaf](https://github.com/matthewyjiang/rho/commit/91abfaf2c3bbca4a21a9aac32ff53f30f918dfee))
* **tools:** extract pdf content with pdf-inspector ([#687](https://github.com/matthewyjiang/rho/issues/687)) ([ce92355](https://github.com/matthewyjiang/rho/commit/ce92355e74a56ab11d7f2cf35ff3d246e34310d2))
* **tui:** add /changelog for recent release notes ([#681](https://github.com/matthewyjiang/rho/issues/681)) ([4269020](https://github.com/matthewyjiang/rho/commit/4269020cc967173ab7efbc2a30a65677658baa65))
* **tui:** show provider label next to model in statusline ([#686](https://github.com/matthewyjiang/rho/issues/686)) ([274c18b](https://github.com/matthewyjiang/rho/commit/274c18b805074d9cce0c0ea95db0ec48c876ece9))
* **workflow:** add deterministic DAG workflows ([#680](https://github.com/matthewyjiang/rho/issues/680)) ([77f36f9](https://github.com/matthewyjiang/rho/commit/77f36f9cc6992f78ab59ac481a1f2dc4e00350a0))


### Bug Fixes

* **workflow:** gate RLIMIT_AS to linux so the planner runs on macOS ([#689](https://github.com/matthewyjiang/rho/issues/689)) ([dabbf99](https://github.com/matthewyjiang/rho/commit/dabbf99fe1825cd1a3966aa333d0ab759f9884c4))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.14.0 to 1.15.0
    * rho-providers bumped from 0.15.2 to 0.15.3

## [1.25.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.25.0...rho-coding-agent-v1.25.1) (2026-07-31)


### Bug Fixes

* **tui:** suppress false fast notice and preserve pasted commands ([#675](https://github.com/matthewyjiang/rho/issues/675)) ([5a354f0](https://github.com/matthewyjiang/rho/commit/5a354f04dea76de50cd784652bec4f42e2b36fb4))
* **tui:** validate dropped file attachments ([#677](https://github.com/matthewyjiang/rho/issues/677)) ([1c62a3d](https://github.com/matthewyjiang/rho/commit/1c62a3d638328bc829350f1cf32649fd58f7abcb))

## [1.25.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.24.1...rho-coding-agent-v1.25.0) (2026-07-31)


### Features

* **documents:** add bounded document extraction and attachments ([#669](https://github.com/matthewyjiang/rho/issues/669)) ([d1ec3cd](https://github.com/matthewyjiang/rho/commit/d1ec3cd5d8f5683c7b8de0047070a6029bb1ec33))
* **hooks:** add typed lifecycle hooks ([#668](https://github.com/matthewyjiang/rho/issues/668)) ([4a69c3d](https://github.com/matthewyjiang/rho/commit/4a69c3dfbc2136a8c23dff515909e23886b8651f))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.13.1 to 1.14.0
    * rho-providers bumped from 0.15.1 to 0.15.2

## [1.24.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.24.0...rho-coding-agent-v1.24.1) (2026-07-30)


### Bug Fixes

* **tui:** show codex fast mode and report tier fallback ([#663](https://github.com/matthewyjiang/rho/issues/663)) ([177043f](https://github.com/matthewyjiang/rho/commit/177043f5022a1798ae45b0d987e6c6ceaf470d1c))
* **tui:** show hosted x_search tool cards ([#662](https://github.com/matthewyjiang/rho/issues/662)) ([4381667](https://github.com/matthewyjiang/rho/commit/438166754b79645d31b4fcefd92b3ea665567c94))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.13.0 to 1.13.1
    * rho-providers bumped from 0.15.0 to 0.15.1

## [1.24.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.23.0...rho-coding-agent-v1.24.0) (2026-07-30)


### Features

* **tools:** restore simple edit_file ([#658](https://github.com/matthewyjiang/rho/issues/658)) ([ffac70f](https://github.com/matthewyjiang/rho/commit/ffac70f6d58d1532a4eedefbdc99463402adbf7b))
* **tui:** stream apply_patch diff cards ([#657](https://github.com/matthewyjiang/rho/issues/657)) ([e2c932e](https://github.com/matthewyjiang/rho/commit/e2c932e377f15ddfaab1e4700aa7d6f4e8ed0417))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 0.14.0 to 0.15.0

## [1.23.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.22.1...rho-coding-agent-v1.23.0) (2026-07-30)


### Features

* **tools:** replace edit_file with codex-style apply_patch ([#653](https://github.com/matthewyjiang/rho/issues/653)) ([eef1555](https://github.com/matthewyjiang/rho/commit/eef155521c5492b9c7f34507e82b6b7f46b896a8))
* **web:** prefer hosted search with backup provider config ([#649](https://github.com/matthewyjiang/rho/issues/649)) ([2e136e9](https://github.com/matthewyjiang/rho/commit/2e136e9025ebc318f7fac5da8e45a3134d785430))
* **xai:** support hosted x_search tool ([#647](https://github.com/matthewyjiang/rho/issues/647)) ([cd0c897](https://github.com/matthewyjiang/rho/commit/cd0c897570376cf39d2d99b40c58c55b22fc6133))


### Bug Fixes

* **sessions:** generate titles after first turn ([#652](https://github.com/matthewyjiang/rho/issues/652)) ([4b55d26](https://github.com/matthewyjiang/rho/commit/4b55d26ca0330aba4c2ec024c37e66ade3aa7bb3))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.12.2 to 1.13.0
    * rho-providers bumped from 0.13.3 to 0.14.0

## [1.22.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.22.0...rho-coding-agent-v1.22.1) (2026-07-29)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 0.13.2 to 0.13.3

## [1.22.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.21.0...rho-coding-agent-v1.22.0) (2026-07-29)


### Features

* **sessions:** add workspace rewind checkpoints ([#638](https://github.com/matthewyjiang/rho/issues/638)) ([5a90b2d](https://github.com/matthewyjiang/rho/commit/5a90b2db5b1170f2701cbac1c0c7d056f9158754))


### Bug Fixes

* **tui:** open approval prompts at the start and default to deny ([#636](https://github.com/matthewyjiang/rho/issues/636)) ([59efc07](https://github.com/matthewyjiang/rho/commit/59efc07b26bf67597ebbe05551cd22f3affedc96))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.12.1 to 1.12.2
    * rho-providers bumped from 0.13.1 to 0.13.2

## [1.21.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.20.0...rho-coding-agent-v1.21.0) (2026-07-28)


### Features

* **tui:** add in-app editor for user-defined agents ([#630](https://github.com/matthewyjiang/rho/issues/630)) ([7243fcc](https://github.com/matthewyjiang/rho/commit/7243fcce4c7261d38547a9e3c9e5a51aea7e9db0))


### Bug Fixes

* **metrics:** include reasoning latency in output rate ([#632](https://github.com/matthewyjiang/rho/issues/632)) ([7f7fa39](https://github.com/matthewyjiang/rho/commit/7f7fa39d88e3032a4433a105e07a785989406944))
* **tui:** bound inline shell output and size pickers to the terminal ([#634](https://github.com/matthewyjiang/rho/issues/634)) ([3535df4](https://github.com/matthewyjiang/rho/commit/3535df45f9168a75b75bee60c0c16165fb923b2b))
* **tui:** live drag selection highlight and screen-wide text copy ([#633](https://github.com/matthewyjiang/rho/issues/633)) ([71e6a35](https://github.com/matthewyjiang/rho/commit/71e6a35279ea63885be460124b262c4ce4339a86))


### Performance Improvements

* **tui,session:** cut truncation allocations and cache tree branch count ([#629](https://github.com/matthewyjiang/rho/issues/629)) ([a1c53f0](https://github.com/matthewyjiang/rho/commit/a1c53f0894b20268a96f17a770291ba2a2c31eaa))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.12.0 to 1.12.1
    * rho-providers bumped from 0.13.0 to 0.13.1

## [1.20.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.19.2...rho-coding-agent-v1.20.0) (2026-07-28)


### Features

* **tui:** show model output token rate ([#623](https://github.com/matthewyjiang/rho/issues/623)) ([a5aa688](https://github.com/matthewyjiang/rho/commit/a5aa688686d9f4f08d064462ccfa4fd542aa979d))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.11.0 to 1.12.0
    * rho-providers bumped from 0.12.2 to 0.13.0

## [1.19.2](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.19.1...rho-coding-agent-v1.19.2) (2026-07-28)


### Bug Fixes

* **auth:** prefer credential-backed auth and fix Ollama Cloud reasoning ([#619](https://github.com/matthewyjiang/rho/issues/619)) ([1a57f6f](https://github.com/matthewyjiang/rho/commit/1a57f6f24292b63a6ba4ba314843c2fb308792cf))
* **auth:** restore ollama device test key dir on unwind and isolate temp dir ([#621](https://github.com/matthewyjiang/rho/issues/621)) ([d2a345d](https://github.com/matthewyjiang/rho/commit/d2a345df56b1ae815007829a04cc21172500530d))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 0.12.1 to 0.12.2

## [1.19.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.19.0...rho-coding-agent-v1.19.1) (2026-07-28)


### Bug Fixes

* **auth:** stop waiting for Ollama device callback ([#616](https://github.com/matthewyjiang/rho/issues/616)) ([54288d2](https://github.com/matthewyjiang/rho/commit/54288d28f7bcc68a36f0424e5de6c28e470fb479))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 0.12.0 to 0.12.1

## [1.19.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.18.2...rho-coding-agent-v1.19.0) (2026-07-28)


### Features

* **auth:** add active auth mode switcher ([#609](https://github.com/matthewyjiang/rho/issues/609)) ([a2b0f68](https://github.com/matthewyjiang/rho/commit/a2b0f68f71033ca6f8594a35368a79b2388916ca))
* **openai:** add fast mode ([#610](https://github.com/matthewyjiang/rho/issues/610)) ([8c5cd6d](https://github.com/matthewyjiang/rho/commit/8c5cd6d19e1758b85fc25c345769e49426f10ad0))
* **providers:** add Ollama Cloud API provider ([#597](https://github.com/matthewyjiang/rho/issues/597)) ([f6a62dd](https://github.com/matthewyjiang/rho/commit/f6a62ddb8c77bae1f6ba386328b79db625ec1e5d))
* **tui:** add composer prompt marker ([#614](https://github.com/matthewyjiang/rho/issues/614)) ([1994ff5](https://github.com/matthewyjiang/rho/commit/1994ff5280bf60fc4594d4a602fa8ab60c88f052))


### Bug Fixes

* **agents:** clarify foreground agent batch behavior ([#606](https://github.com/matthewyjiang/rho/issues/606)) ([9574e48](https://github.com/matthewyjiang/rho/commit/9574e4836a3c6e14eb28bc5863b8d2abc334e140))
* **tui:** keep markdown list markers with long tokens ([#611](https://github.com/matthewyjiang/rho/issues/611)) ([90dafc9](https://github.com/matthewyjiang/rho/commit/90dafc9901cc75eefcf096011c463f6e7d9043d0))
* **tui:** preserve newlines in multi-line tool header wrap ([#608](https://github.com/matthewyjiang/rho/issues/608)) ([1194088](https://github.com/matthewyjiang/rho/commit/11940882591bc4b2f752ae9456e9d1bb4de77e53))
* **tui:** render command suggestions above composer ([#612](https://github.com/matthewyjiang/rho/issues/612)) ([9a81647](https://github.com/matthewyjiang/rho/commit/9a81647aace42ea97b461dcd17112dbd3f1a8459))
* **tui:** show help shortcut descriptions ([#613](https://github.com/matthewyjiang/rho/issues/613)) ([3e8a034](https://github.com/matthewyjiang/rho/commit/3e8a034385e28c9cbc48ac973167eba9a92a9579))


### Performance Improvements

* optimize orchestration and session hot paths ([#603](https://github.com/matthewyjiang/rho/issues/603)) ([62aa8f5](https://github.com/matthewyjiang/rho/commit/62aa8f50358fc82f1e6bef5bf0d2348fc6c0aaac))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.10.3 to 1.11.0
    * rho-providers bumped from 0.11.1 to 0.12.0

## [1.18.2](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.18.1...rho-coding-agent-v1.18.2) (2026-07-27)


### Bug Fixes

* **tui:** keep stable prose while stream emphasis completes ([#598](https://github.com/matthewyjiang/rho/issues/598)) ([2f61fb0](https://github.com/matthewyjiang/rho/commit/2f61fb044939dcb86ede9db205bfe7e94e957d42))

## [1.18.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.18.0...rho-coding-agent-v1.18.1) (2026-07-27)


### Bug Fixes

* **tui:** keep cwd basename visible in status line ([#591](https://github.com/matthewyjiang/rho/issues/591)) ([3390a4d](https://github.com/matthewyjiang/rho/commit/3390a4d6ad8954d2c4bcc712cff664777c7aaa36))
* **tui:** stabilize live stream tool cards and markdown previews ([#595](https://github.com/matthewyjiang/rho/issues/595)) ([752794f](https://github.com/matthewyjiang/rho/commit/752794f407d65533e97924d6e89ceeba443886c0))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.10.2 to 1.10.3
    * rho-providers bumped from 0.11.0 to 0.11.1

## [1.18.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.17.1...rho-coding-agent-v1.18.0) (2026-07-27)


### Features

* **tui:** unify tool transcript cards as Call + Children ([#586](https://github.com/matthewyjiang/rho/issues/586)) ([ce52cdd](https://github.com/matthewyjiang/rho/commit/ce52cddb6dbf0ac1b2878b6f3bd468a87547f8fa))


### Bug Fixes

* **tui:** smooth streamed text and hold bare tool previews ([#590](https://github.com/matthewyjiang/rho/issues/590)) ([591d271](https://github.com/matthewyjiang/rho/commit/591d2715b04a4e836648b2e7a4db1dc41cf5119b))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 0.10.2 to 0.11.0

## [1.17.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.17.0...rho-coding-agent-v1.17.1) (2026-07-27)


### Bug Fixes

* **sdk:** recover failed 1.17.1 release packaging ([#587](https://github.com/matthewyjiang/rho/issues/587)) ([224189e](https://github.com/matthewyjiang/rho/commit/224189e2d4fc2ec5f23cb88d80065d82c91ef40b))
* **tools:** pin fetch connections to SSRF-vetted addresses ([#572](https://github.com/matthewyjiang/rho/issues/572)) ([45cdd40](https://github.com/matthewyjiang/rho/commit/45cdd40b144fb5f5045bf28bce0c712e949750f1)), closes [#525](https://github.com/matthewyjiang/rho/issues/525)
* **tui:** adapt reasoning contrast to terminal palette ([#582](https://github.com/matthewyjiang/rho/issues/582)) ([5361522](https://github.com/matthewyjiang/rho/commit/53615229f2a7c160763757636b48c9e5d7d72526))
* **tui:** lighten overlay chrome and fix picker polish ([#581](https://github.com/matthewyjiang/rho/issues/581)) ([1ee1cdf](https://github.com/matthewyjiang/rho/commit/1ee1cdfcfbe72c6d74436d4a4ee356af2c6cf151))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.10.1 to 1.10.2
    * rho-providers bumped from 0.10.1 to 0.10.2

## [1.17.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.16.0...rho-coding-agent-v1.17.0) (2026-07-26)


### Features

* **sessions:** delete sessions and cascade parent-linked runs ([#563](https://github.com/matthewyjiang/rho/issues/563)) ([ded020d](https://github.com/matthewyjiang/rho/commit/ded020d6763c2d078ed245b4ead2bd5c1790c394))
* **sessions:** nest subagent artifacts with parent sessions ([#567](https://github.com/matthewyjiang/rho/issues/567)) ([3edf433](https://github.com/matthewyjiang/rho/commit/3edf433d691e1d5f6d3525334fade75025349d32))


### Bug Fixes

* **prompt:** guide agents to use supported mermaid diagrams ([#555](https://github.com/matthewyjiang/rho/issues/555)) ([a92c928](https://github.com/matthewyjiang/rho/commit/a92c928b684fc54fdb89152ba395b972e33fb45e))
* **tui:** render narrow mermaid flowcharts and explain fallbacks ([#565](https://github.com/matthewyjiang/rho/issues/565)) ([0bf7ad7](https://github.com/matthewyjiang/rho/commit/0bf7ad719fa32d00bc6d1bc7857307032fd9f1f6))
* **tui:** reuse tool stream previews and allow codex parallel tools ([#566](https://github.com/matthewyjiang/rho/issues/566)) ([fa0074a](https://github.com/matthewyjiang/rho/commit/fa0074ae125972ac533ae09b30915f7e479674bd))
* **tui:** share mermaid fan-out source stems ([#562](https://github.com/matthewyjiang/rho/issues/562)) ([e244b45](https://github.com/matthewyjiang/rho/commit/e244b45ddae6a0f227cb4003b6e809342dbb696c))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.10.0 to 1.10.1
    * rho-providers bumped from 0.10.0 to 0.10.1

## [1.16.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.15.0...rho-coding-agent-v1.16.0) (2026-07-26)


### Features

* **tools:** add in-process grep and glob workspace tools ([#554](https://github.com/matthewyjiang/rho/issues/554)) ([e422a99](https://github.com/matthewyjiang/rho/commit/e422a990332afff330b096d8960d4e0fa07a5838))
* **tui:** open or copy subagent attach from the activity rail ([#552](https://github.com/matthewyjiang/rho/issues/552)) ([95e4ca6](https://github.com/matthewyjiang/rho/commit/95e4ca698ab92f858587356ba16e29476bcfd972))


### Bug Fixes

* **tui:** report missing clipboard image helpers clearly ([#549](https://github.com/matthewyjiang/rho/issues/549)) ([774e965](https://github.com/matthewyjiang/rho/commit/774e965e851ca622197ffb0e5469d69db270967a))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 0.9.0 to 0.10.0

## [1.15.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.14.0...rho-coding-agent-v1.15.0) (2026-07-25)


### Features

* **agents:** add Claude Code subagent runtime ([#541](https://github.com/matthewyjiang/rho/issues/541)) ([c1385ec](https://github.com/matthewyjiang/rho/commit/c1385ecae9b2eb967ae73ecc09c20cc80bc63479))
* **providers:** add xAI server-side context compaction ([#542](https://github.com/matthewyjiang/rho/issues/542)) ([2d43f13](https://github.com/matthewyjiang/rho/commit/2d43f134669414b3d9b7332a4c9d17aaa1346d9f))
* **subagents:** route background questionnaires to parent ([#539](https://github.com/matthewyjiang/rho/issues/539)) ([e0cab31](https://github.com/matthewyjiang/rho/commit/e0cab3182e9fc833fbf304c7dad5714f73b89952))
* **tui:** include subagent costs in status and info ([#548](https://github.com/matthewyjiang/rho/issues/548)) ([9517f00](https://github.com/matthewyjiang/rho/commit/9517f0012dd2001213fd10294287f8a0739e5d2c))


### Bug Fixes

* **errors:** surface failures that were silently swallowed ([#546](https://github.com/matthewyjiang/rho/issues/546)) ([1d4eee3](https://github.com/matthewyjiang/rho/commit/1d4eee3ea2e45d459897198d48babbe3ded3bf19))
* **subagents:** run multi-agent batches in parallel ([#544](https://github.com/matthewyjiang/rho/issues/544)) ([7dd6706](https://github.com/matthewyjiang/rho/commit/7dd6706f6aade0a45d70336a42d259b4a3c12a4f))
* **tools:** allow file paths outside workspace ([#537](https://github.com/matthewyjiang/rho/issues/537)) ([8a3cc24](https://github.com/matthewyjiang/rho/commit/8a3cc24468e89bb509fefbefced738b706b1e43d))
* **tui:** correct attach token breakdown and add scrollbar ([#550](https://github.com/matthewyjiang/rho/issues/550)) ([fbe18e7](https://github.com/matthewyjiang/rho/commit/fbe18e750d180ab911ce85f12301735cea6246e1))
* **tui:** stream live agent tool-call prompt previews ([#543](https://github.com/matthewyjiang/rho/issues/543)) ([bca0596](https://github.com/matthewyjiang/rho/commit/bca059632b80b87708e4a32f66c7a77375f3ad3d))
* **update:** fetch the install script from the release tag, not main ([#536](https://github.com/matthewyjiang/rho/issues/536)) ([332401a](https://github.com/matthewyjiang/rho/commit/332401a5d14e93d1b609c5a667aa45e9d4276bb1)), closes [#497](https://github.com/matthewyjiang/rho/issues/497)
* **web:** keep github tokens out of git argv and harden fetch targets ([#547](https://github.com/matthewyjiang/rho/issues/547)) ([7b32573](https://github.com/matthewyjiang/rho/commit/7b3257399ea75223531859323142a17c6d000500))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.9.0 to 1.10.0
    * rho-providers bumped from 0.8.1 to 0.9.0

## [1.14.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.13.0...rho-coding-agent-v1.14.0) (2026-07-24)


### Features

* **questionnaire:** add focused default selection ([#530](https://github.com/matthewyjiang/rho/issues/530)) ([47d1853](https://github.com/matthewyjiang/rho/commit/47d185377a68881c96db18ee186b3173215e39ee))


### Bug Fixes

* **sessions:** resolve sessions by id from any directory ([#492](https://github.com/matthewyjiang/rho/issues/492)) ([f88ff1b](https://github.com/matthewyjiang/rho/commit/f88ff1b38cecbfebbc1046be14f9e0964c45d364))
* **tui:** omit trailing blank on open stream entries ([#531](https://github.com/matthewyjiang/rho/issues/531)) ([5bb0046](https://github.com/matthewyjiang/rho/commit/5bb0046c93bca07e80a7dffcfb3b1bf46a701bbb))
* **tui:** smooth external editor terminal handoff ([#527](https://github.com/matthewyjiang/rho/issues/527)) ([387e355](https://github.com/matthewyjiang/rho/commit/387e355e1ce049df1920ff96147b9108e9c33f52))
* **tui:** warn when external editor is unset ([#533](https://github.com/matthewyjiang/rho/issues/533)) ([fa556be](https://github.com/matthewyjiang/rho/commit/fa556be42935b8f64f651dba15c20d2d994f90be))
* **web:** inline fetch content and session-folder web sidecars ([#532](https://github.com/matthewyjiang/rho/issues/532)) ([76e2f45](https://github.com/matthewyjiang/rho/commit/76e2f4534fd5618fffbebd0861089654a234f181))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.8.0 to 1.9.0
    * rho-providers bumped from 0.8.0 to 0.8.1

## [1.13.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.12.2...rho-coding-agent-v1.13.0) (2026-07-23)


### Features

* **providers:** use OpenAI server-side compaction for codex and api-key ([#514](https://github.com/matthewyjiang/rho/issues/514)) ([b18eadd](https://github.com/matthewyjiang/rho/commit/b18eadd6752de2945361cd59a60ffc4cc7b807ad))
* **questionnaire:** support choice descriptions ([#510](https://github.com/matthewyjiang/rho/issues/510)) ([066899c](https://github.com/matthewyjiang/rho/commit/066899c2ad12ca23c2b7772de4b0a6a3c6161497))
* **tui:** add help overlay and clarify shell mode ([#515](https://github.com/matthewyjiang/rho/issues/515)) ([f1e4d20](https://github.com/matthewyjiang/rho/commit/f1e4d201ee559c385413d50b8b7eb451fb298815))
* **tui:** add model handoff compaction choice ([#513](https://github.com/matthewyjiang/rho/issues/513)) ([c7bdf84](https://github.com/matthewyjiang/rho/commit/c7bdf8439672dc4f741db3ab505accad1ff2dac1))
* **tui:** edit composer in external editor ([#523](https://github.com/matthewyjiang/rho/issues/523)) ([113e8c4](https://github.com/matthewyjiang/rho/commit/113e8c43929b1981d9d9a00ed97873c1db4628cd))


### Bug Fixes

* **usage:** normalize cache write token accounting ([#511](https://github.com/matthewyjiang/rho/issues/511)) ([4e15982](https://github.com/matthewyjiang/rho/commit/4e15982a1e6f4738d40611d77c721ac26051bfda))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.7.2 to 1.8.0
    * rho-providers bumped from 0.7.1 to 0.8.0

## [1.12.2](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.12.1...rho-coding-agent-v1.12.2) (2026-07-22)


### Bug Fixes

* **tui:** paste image paths and fall back kitty under herdr ([#504](https://github.com/matthewyjiang/rho/issues/504)) ([c140bfe](https://github.com/matthewyjiang/rho/commit/c140bfe6994f4ffc42756075ec801eff6e63ce40))
* **tui:** skip modifyOtherKeys on Windows under ConPTY ([#507](https://github.com/matthewyjiang/rho/issues/507)) ([2bb3b49](https://github.com/matthewyjiang/rho/commit/2bb3b49f2435714dc010ba6fe21cb088acd8f115))

## [1.12.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.12.0...rho-coding-agent-v1.12.1) (2026-07-22)


### Bug Fixes

* **tools:** block private fetch targets with resolve-then-check SSRF guard ([#499](https://github.com/matthewyjiang/rho/issues/499)) ([5dbc11c](https://github.com/matthewyjiang/rho/commit/5dbc11c9f8692d9d46f9c1008b87de054c9fb3df))
* **tools:** scrub provider credential env vars from child processes ([#502](https://github.com/matthewyjiang/rho/issues/502)) ([6d66913](https://github.com/matthewyjiang/rho/commit/6d669135caa7aa160f8c81c109f0c99736b70e63))
* **tui:** report herdr blocked during questionnaire ([#500](https://github.com/matthewyjiang/rho/issues/500)) ([1dcdbe9](https://github.com/matthewyjiang/rho/commit/1dcdbe9e86bb61cf0cd55a705c28941d9dfcb241))
* **tui:** sort slash commands and provider pickers alphabetically ([#498](https://github.com/matthewyjiang/rho/issues/498)) ([0e2c16c](https://github.com/matthewyjiang/rho/commit/0e2c16cd9b5ac6b5c9c28259a09c0428f64a72ab))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.7.1 to 1.7.2
    * rho-providers bumped from 0.7.0 to 0.7.1

## [1.12.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.11.0...rho-coding-agent-v1.12.0) (2026-07-22)


### Features

* **auth:** choose credential store on first login ([#487](https://github.com/matthewyjiang/rho/issues/487)) ([d2e0cb7](https://github.com/matthewyjiang/rho/commit/d2e0cb75a32a7789df2010ad8eee7b96659dc105))
* **providers:** add Poolside API platform ([#483](https://github.com/matthewyjiang/rho/issues/483)) ([4684de7](https://github.com/matthewyjiang/rho/commit/4684de700f4312a90fa6d3173343a1dcfe7ef44d))
* **tui:** show basic controls under session header ([#485](https://github.com/matthewyjiang/rho/issues/485)) ([fb65596](https://github.com/matthewyjiang/rho/commit/fb65596fc06ca4f3d0312dce91d04465df80e34b))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.7.0 to 1.7.1
    * rho-providers bumped from 0.6.0 to 0.7.0

## [1.11.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.10.0...rho-coding-agent-v1.11.0) (2026-07-22)


### Features

* **auth:** add configurable credential storage ([#478](https://github.com/matthewyjiang/rho/issues/478)) ([e778eda](https://github.com/matthewyjiang/rho/commit/e778edab71ec7e3c2f21137760f53bd0b8089469))
* **auth:** add OpenRouter OAuth login ([#472](https://github.com/matthewyjiang/rho/issues/472)) ([42af8e7](https://github.com/matthewyjiang/rho/commit/42af8e7a95bc1d16245f89dd1ebe74e6c4f56b7b))
* **cli:** add structured run output ([#467](https://github.com/matthewyjiang/rho/issues/467)) ([c4088bb](https://github.com/matthewyjiang/rho/commit/c4088bb03ef0e7e1b69de5e671773399755fe07b))
* **models:** resolve aliases in model command ([#463](https://github.com/matthewyjiang/rho/issues/463)) ([a74ee4d](https://github.com/matthewyjiang/rho/commit/a74ee4d6f01e544e077cbe6f8da8c3eeeca305c1))
* **providers:** add Ollama support ([#466](https://github.com/matthewyjiang/rho/issues/466)) ([3a5a6d2](https://github.com/matthewyjiang/rho/commit/3a5a6d2fbf9fddcd87fbbb996e22438436a87823))
* **sessions:** add conversation tree navigation ([#474](https://github.com/matthewyjiang/rho/issues/474)) ([8abb138](https://github.com/matthewyjiang/rho/commit/8abb1387a0c96dcf3142166d27b4db108d1c5181))
* **tui:** add navigable agent popup ([#473](https://github.com/matthewyjiang/rho/issues/473)) ([f2d8726](https://github.com/matthewyjiang/rho/commit/f2d87260962a3a34f71b8fe886ffbb37fe30c7c8))
* **tui:** show context tokens with compact K/M units ([#477](https://github.com/matthewyjiang/rho/issues/477)) ([52ec30d](https://github.com/matthewyjiang/rho/commit/52ec30d6328ac0a11b3412511aa0c2142c375c1f))
* **tui:** show conversation tree in overlay popup ([#480](https://github.com/matthewyjiang/rho/issues/480)) ([635763d](https://github.com/matthewyjiang/rho/commit/635763d69b7a455494101d394819c79704c20873))
* **tui:** show thought duration after reasoning ([#479](https://github.com/matthewyjiang/rho/issues/479)) ([7776f5a](https://github.com/matthewyjiang/rho/commit/7776f5aa0e126d74f8beff8b1540fb3b214c38ee))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.6.0 to 1.7.0
    * rho-providers bumped from 0.5.0 to 0.6.0

## [1.10.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.9.0...rho-coding-agent-v1.10.0) (2026-07-21)


### Features

* **agent:** add configurable built-in roles ([#447](https://github.com/matthewyjiang/rho/issues/447)) ([c139079](https://github.com/matthewyjiang/rho/commit/c1390794b8aa0e2a91ae1830cd284fdc6e2931e5))
* **sdk:** execute independent tool calls concurrently ([#459](https://github.com/matthewyjiang/rho/issues/459)) ([0bb5a83](https://github.com/matthewyjiang/rho/commit/0bb5a830adc191d09ab40726577483c72cecf74f))
* **tui:** redesign config as category browser ([#441](https://github.com/matthewyjiang/rho/issues/441)) ([be6efe7](https://github.com/matthewyjiang/rho/commit/be6efe70f88adf492959ac1e51952f863c196dc2))


### Bug Fixes

* **clipboard:** prioritize nonzero child exit status ([#446](https://github.com/matthewyjiang/rho/issues/446)) ([3e98c52](https://github.com/matthewyjiang/rho/commit/3e98c528d74096ad27bdc7d9b267bcc9872c8511))
* **clipboard:** resolve helpers on PATH instead of executing them to probe ([#440](https://github.com/matthewyjiang/rho/issues/440)) ([50b84c7](https://github.com/matthewyjiang/rho/commit/50b84c76bcb35171f8d8d027a2c60cc950968697))
* **skills:** enforce manual skill invocation ([#453](https://github.com/matthewyjiang/rho/issues/453)) ([4f6f043](https://github.com/matthewyjiang/rho/commit/4f6f043026622fc46a8d93e4ee8b743ccb2a36ea))
* **skills:** execute slash skill invocations ([#452](https://github.com/matthewyjiang/rho/issues/452)) ([49480a8](https://github.com/matthewyjiang/rho/commit/49480a8397ab21fa46af7746cae67f036e3d9e1b))
* **tui:** add slash commands to input history ([#443](https://github.com/matthewyjiang/rho/issues/443)) ([1050a5b](https://github.com/matthewyjiang/rho/commit/1050a5bb65e10265a0d44ef37e7fbf3f4275d553))
* **tui:** clarify permission and goal status ([#444](https://github.com/matthewyjiang/rho/issues/444)) ([2a43c59](https://github.com/matthewyjiang/rho/commit/2a43c5907283b316f5af4ab5ca3ad933c6b13b1e))
* **tui:** simplify responsive status details ([#458](https://github.com/matthewyjiang/rho/issues/458)) ([c4a1af2](https://github.com/matthewyjiang/rho/commit/c4a1af2185e5dc7e14746e39359160063600e982))
* **tui:** wait for delegated goal work ([#457](https://github.com/matthewyjiang/rho/issues/457)) ([fc6087d](https://github.com/matthewyjiang/rho/commit/fc6087d4dfcbba2f3b82c5c9c0387dc31a59ab0b))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.5.0 to 1.6.0
    * rho-providers bumped from 0.4.0 to 0.5.0

## [1.9.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.8.2...rho-coding-agent-v1.9.0) (2026-07-20)


### Features

* **providers:** add native Google Gemini support ([#430](https://github.com/matthewyjiang/rho/issues/430)) ([34ef307](https://github.com/matthewyjiang/rho/commit/34ef3076d08afb9b1261973318e2173a7d14a613))
* **tui:** render markdown image previews ([#434](https://github.com/matthewyjiang/rho/issues/434)) ([bb1f857](https://github.com/matthewyjiang/rho/commit/bb1f857fc4c826b8489d4765dfb3c5c51a3bce05))


### Bug Fixes

* **tools:** correct ToolError path in web fetch tests ([#433](https://github.com/matthewyjiang/rho/issues/433)) ([814d22c](https://github.com/matthewyjiang/rho/commit/814d22c5bf94d60ddd5a9cb9f5973cd6e1e92965))
* **tools:** keep truncated web fetches when the byte cap splits a character ([#339](https://github.com/matthewyjiang/rho/issues/339)) ([f762a88](https://github.com/matthewyjiang/rho/commit/f762a88d2999651e22f53900782ff431947627db))
* **tui:** use native clipboard APIs before OSC 52 ([#416](https://github.com/matthewyjiang/rho/issues/416)) ([3dee5bb](https://github.com/matthewyjiang/rho/commit/3dee5bba112a8a8ce7c6389458e194a432e5e911))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.4.0 to 1.5.0
    * rho-providers bumped from 0.3.2 to 0.4.0

## [1.8.2](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.8.1...rho-coding-agent-v1.8.2) (2026-07-20)


### Bug Fixes

* **release:** align dependent tool versions ([#426](https://github.com/matthewyjiang/rho/issues/426)) ([7b9ea52](https://github.com/matthewyjiang/rho/commit/7b9ea5211419bd600000466a0aab2d3d0405cda8))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 0.3.1 to 0.3.2

## [1.8.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.8.0...rho-coding-agent-v1.8.1) (2026-07-20)


### Bug Fixes

* **agents:** batch completion notifications and acknowledge observed results ([#422](https://github.com/matthewyjiang/rho/issues/422)) ([1169791](https://github.com/matthewyjiang/rho/commit/11697919d3149581a40bf0b7dc02950c0afe4b13))
* **tui:** improve agent tool displays ([#413](https://github.com/matthewyjiang/rho/issues/413)) ([062edd0](https://github.com/matthewyjiang/rho/commit/062edd0851848c4fbd7754b47ec5dd588605989f))
* **tui:** isolate test config from user settings ([#419](https://github.com/matthewyjiang/rho/issues/419)) ([274df7f](https://github.com/matthewyjiang/rho/commit/274df7fa121b677f76ee2f36ddb33934c6e0ef32))
* **tui:** use stable braille spinner ([#423](https://github.com/matthewyjiang/rho/issues/423)) ([de62286](https://github.com/matthewyjiang/rho/commit/de622866c76987cddbb653c625f92797a3aff4aa))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 0.3.0 to 0.3.1

## [1.8.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.7.0...rho-coding-agent-v1.8.0) (2026-07-20)


### Features

* **agents:** move background-run contract into tool descriptions ([#405](https://github.com/matthewyjiang/rho/issues/405)) ([b75d0fa](https://github.com/matthewyjiang/rho/commit/b75d0fac659cd85a5469ce962e2bd026c673e288))
* **config:** user-defined model aliases so pinned models live in one place ([#404](https://github.com/matthewyjiang/rho/issues/404)) ([09dff65](https://github.com/matthewyjiang/rho/commit/09dff65d81788feeb2493ad971a9b5aff8fcb2c4))
* **tui:** show detailed activity stages ([#403](https://github.com/matthewyjiang/rho/issues/403)) ([267a47b](https://github.com/matthewyjiang/rho/commit/267a47bd3894f7a6ed64c82d98920a2c2d585e91))


### Bug Fixes

* **agents:** yield while background work completes ([#396](https://github.com/matthewyjiang/rho/issues/396)) ([d54e9f3](https://github.com/matthewyjiang/rho/commit/d54e9f34d794f33bb493a3f0077582c6d37c4148))
* **kimi:** use provider-native K3 reasoning ([#402](https://github.com/matthewyjiang/rho/issues/402)) ([5453cdc](https://github.com/matthewyjiang/rho/commit/5453cdc5c78df2b11b3e5bbab4ea96c5fba635d9))
* **sdk:** retry retryable provider failures instead of failing the run ([#401](https://github.com/matthewyjiang/rho/issues/401)) ([b2867da](https://github.com/matthewyjiang/rho/commit/b2867da58eab9636c5e9691fe1de25e669a36dc3))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.3.0 to 1.4.0
    * rho-providers bumped from 0.2.1 to 0.3.0

## [1.7.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.6.1...rho-coding-agent-v1.7.0) (2026-07-18)


### Features

* **tui:** render read file image previews ([#393](https://github.com/matthewyjiang/rho/issues/393)) ([52165ec](https://github.com/matthewyjiang/rho/commit/52165eccb9429cbfe80c6ec1390aa5e97be19df8))


### Bug Fixes

* **ci:** sync released tool dependency versions ([#391](https://github.com/matthewyjiang/rho/issues/391)) ([fc78948](https://github.com/matthewyjiang/rho/commit/fc78948953a790dcf6a8f783e67748cae0dd61dc))
* **tui:** render markdown in reasoning traces ([#394](https://github.com/matthewyjiang/rho/issues/394)) ([3a88542](https://github.com/matthewyjiang/rho/commit/3a88542608fc383e6de12ea29b193e071a83f824))
* **tui:** show shell prompt during tool streaming ([#390](https://github.com/matthewyjiang/rho/issues/390)) ([6e6b39d](https://github.com/matthewyjiang/rho/commit/6e6b39ddaf2b7337e12bb5d7a11bce97d971f10c))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.2.0 to 1.3.0
    * rho-providers bumped from 0.2.0 to 0.2.1

## [1.6.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.6.0...rho-coding-agent-v1.6.1) (2026-07-18)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-providers bumped from 0.1.0 to 0.2.0

## [1.6.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.5.0...rho-coding-agent-v1.6.0) (2026-07-17)


### Features

* **tools:** add permission modes ([#372](https://github.com/matthewyjiang/rho/issues/372)) ([dd45f31](https://github.com/matthewyjiang/rho/commit/dd45f3161d53042baaed679fb101cacd929417a1))
* **tui:** move persistent commands into config ([#377](https://github.com/matthewyjiang/rho/issues/377)) ([9e58048](https://github.com/matthewyjiang/rho/commit/9e58048486633a191879bbbfdfe5027027c37d07))
* **tui:** preview custom agent prompts ([#378](https://github.com/matthewyjiang/rho/issues/378)) ([235eed1](https://github.com/matthewyjiang/rho/commit/235eed1636685e4fbe683a9d00906ee5554a408a))
* **tui:** redesign questionnaire with tabbed question layout ([#369](https://github.com/matthewyjiang/rho/issues/369)) ([a90135a](https://github.com/matthewyjiang/rho/commit/a90135a494409cfc1c99ffd2226bee9075788d41))
* **usage:** add durable request ledger ([#381](https://github.com/matthewyjiang/rho/issues/381)) ([0502b99](https://github.com/matthewyjiang/rho/commit/0502b9987be74a8922f675ab941eadb23bc88b12))


### Bug Fixes

* **agents:** reserve background results for notifications ([#384](https://github.com/matthewyjiang/rho/issues/384)) ([377e35e](https://github.com/matthewyjiang/rho/commit/377e35effa871595a188d6c92a078599e757a215))
* **prompt:** require fenced Mermaid diagrams ([#375](https://github.com/matthewyjiang/rho/issues/375)) ([afd5656](https://github.com/matthewyjiang/rho/commit/afd56567c43779b50ad13999b78325d5eb834d31))
* **provider:** classify Anthropic in-stream provider errors by type ([#345](https://github.com/matthewyjiang/rho/issues/345)) ([768562d](https://github.com/matthewyjiang/rho/commit/768562d789b16558be24d407df325bbdd0204c95)), closes [#343](https://github.com/matthewyjiang/rho/issues/343)
* **tui:** align mouse selection with history viewport ([#370](https://github.com/matthewyjiang/rho/issues/370)) ([d91ff50](https://github.com/matthewyjiang/rho/commit/d91ff50ceb50723c64b263f9ce6caef04b6ad0ea))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.1.0 to 1.2.0

## [1.5.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.4.1...rho-coding-agent-v1.5.0) (2026-07-17)


### Features

* **agents:** unify agent definitions and execution ([#355](https://github.com/matthewyjiang/rho/issues/355)) ([157712e](https://github.com/matthewyjiang/rho/commit/157712e86906b72c5c76fe3664380700cb37eb7f))
* **auth:** add grouped login methods and xAI API keys ([#363](https://github.com/matthewyjiang/rho/issues/363)) ([1f1fdc9](https://github.com/matthewyjiang/rho/commit/1f1fdc93b5c3476ade353801ef9fc34d33c50897))
* **providers:** add Moonshot and Kimi authentication ([#359](https://github.com/matthewyjiang/rho/issues/359)) ([051fbda](https://github.com/matthewyjiang/rho/commit/051fbda5153c0c1d3dd8fd0a8d12c97c1b8f66ea))
* **providers:** add OpenRouter API key support ([#365](https://github.com/matthewyjiang/rho/issues/365)) ([51c69dd](https://github.com/matthewyjiang/rho/commit/51c69ddcca60d21da189d23ff91858bcc16f9242))
* **tui:** add agent browser and creator skill ([#366](https://github.com/matthewyjiang/rho/issues/366)) ([84937e3](https://github.com/matthewyjiang/rho/commit/84937e343f3ae8e1a9489b31ce9366231aea527b))
* **tui:** add Kimi OAuth usage limits ([#361](https://github.com/matthewyjiang/rho/issues/361)) ([84a8ca8](https://github.com/matthewyjiang/rho/commit/84a8ca8ca9c5760304eb3b789220e2a76e03a302))


### Bug Fixes

* **tui:** constrain activity rail background ([#362](https://github.com/matthewyjiang/rho/issues/362)) ([139b9e1](https://github.com/matthewyjiang/rho/commit/139b9e131ed3022d78aebf8be603be772cb7cfda))
* **tui:** extend activity background to agents ([#364](https://github.com/matthewyjiang/rho/issues/364)) ([11cfc9e](https://github.com/matthewyjiang/rho/commit/11cfc9ef5dd752a851a64739571e22c5767ffe94))

## [1.4.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.4.0...rho-coding-agent-v1.4.1) (2026-07-17)


### Bug Fixes

* **packaging:** enable test fixtures in Arch build ([#356](https://github.com/matthewyjiang/rho/issues/356)) ([2e19b5e](https://github.com/matthewyjiang/rho/commit/2e19b5e0e6bdbd7881ec2b5f0becc4ae5adb596f))
* **tui:** extend activity background below spinner ([#354](https://github.com/matthewyjiang/rho/issues/354)) ([d692736](https://github.com/matthewyjiang/rho/commit/d69273600b1a91737ec1217d5f007d22337985e8))

## [1.4.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.3.0...rho-coding-agent-v1.4.0) (2026-07-17)


### Features

* **tui:** render Mermaid diagrams in transcripts ([#348](https://github.com/matthewyjiang/rho/issues/348)) ([f91c478](https://github.com/matthewyjiang/rho/commit/f91c478b339534cc282b7d12615ff91d9af29d30))


### Bug Fixes

* **subagents:** improve background delegation flow ([#351](https://github.com/matthewyjiang/rho/issues/351)) ([80d0aff](https://github.com/matthewyjiang/rho/commit/80d0aff044d266295f80ba490b471018fb0e4af1))
* **tui:** preserve selection and delete paste markers atomically ([#352](https://github.com/matthewyjiang/rho/issues/352)) ([c1e699e](https://github.com/matthewyjiang/rho/commit/c1e699ed4da860dc4de7ea3cc6dce4e16234854f))
* **tui:** unify activity rail background ([#349](https://github.com/matthewyjiang/rho/issues/349)) ([a16f24e](https://github.com/matthewyjiang/rho/commit/a16f24e5e62629ca4ec8aafc842b6d27b0c947cc))

## [1.3.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.2.0...rho-coding-agent-v1.3.0) (2026-07-16)


### Features

* **subagents:** add read-only attachment ([#333](https://github.com/matthewyjiang/rho/issues/333)) ([e63340c](https://github.com/matthewyjiang/rho/commit/e63340ccb81dc501e483f3036871e688c63b3595))
* **tui:** add retractable pending input ([#334](https://github.com/matthewyjiang/rho/issues/334)) ([5f293a2](https://github.com/matthewyjiang/rho/commit/5f293a2221e0dcd5457eccbc8675eed2463d878e))
* **tui:** show running subagents ([#340](https://github.com/matthewyjiang/rho/issues/340)) ([5523a90](https://github.com/matthewyjiang/rho/commit/5523a907e2a8b87e910baea8a03c75a0173af9e2))


### Bug Fixes

* **providers:** show bounded error diagnostics ([#344](https://github.com/matthewyjiang/rho/issues/344)) ([e3fc489](https://github.com/matthewyjiang/rho/commit/e3fc48984590d34e19238e157e2479fa3c9d0d20))
* **release:** auto-merge Scoop manifest updates ([#329](https://github.com/matthewyjiang/rho/issues/329)) ([1aaf368](https://github.com/matthewyjiang/rho/commit/1aaf36827323856d96295aba958e02e5239937d4))
* **subagents:** discourage unnecessary delegation ([#332](https://github.com/matthewyjiang/rho/issues/332)) ([489a43f](https://github.com/matthewyjiang/rho/commit/489a43f9cbfa67f60d9f6125e447e42ffb6d05b4))
* **tui:** allow limits during model turns ([#331](https://github.com/matthewyjiang/rho/issues/331)) ([2f1c63a](https://github.com/matthewyjiang/rho/commit/2f1c63ae31bc823845221c2d4e45bcb0cb87d494))
* **tui:** make pending discard accessible ([#335](https://github.com/matthewyjiang/rho/issues/335)) ([c3e18ff](https://github.com/matthewyjiang/rho/commit/c3e18ffe6098337c1fa9f099bd6d307acac13cee))
* **tui:** prevent markdown table parser panic on lone pipe lines ([#338](https://github.com/matthewyjiang/rho/issues/338)) ([e54fd50](https://github.com/matthewyjiang/rho/commit/e54fd507b53b36a2791aa9861d7fc7e60e6bdf09)), closes [#336](https://github.com/matthewyjiang/rho/issues/336)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.0.2 to 1.1.0

## [1.2.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.1.0...rho-coding-agent-v1.2.0) (2026-07-16)


### Features

* **goal:** pause goals blocked on user action ([#317](https://github.com/matthewyjiang/rho/issues/317)) ([31fc341](https://github.com/matthewyjiang/rho/commit/31fc341d02c6918a73cc517003ac9e1a160976d5))
* **subagents:** configurable subagent presets with herdr pane integration ([#323](https://github.com/matthewyjiang/rho/issues/323)) ([b19edd6](https://github.com/matthewyjiang/rho/commit/b19edd684486a6c25e26ba76fa76ce0927a7f95f))


### Bug Fixes

* **tui:** correct cumulative token tracking ([#318](https://github.com/matthewyjiang/rho/issues/318)) ([db092a3](https://github.com/matthewyjiang/rho/commit/db092a3960de3f863b6554215d528560388190f3))
* **tui:** toggle tool output on click ([#325](https://github.com/matthewyjiang/rho/issues/325)) ([564592c](https://github.com/matthewyjiang/rho/commit/564592c128c1dd49a91a374f983d0914997a3f95))

## [1.1.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.0.5...rho-coding-agent-v1.1.0) (2026-07-16)


### Features

* **tui:** add deterministic PTY test harness ([#303](https://github.com/matthewyjiang/rho/issues/303)) ([272615d](https://github.com/matthewyjiang/rho/commit/272615d21298b66bdb52455c5c6a807b4aebad57))
* **tui:** colorize markdown heading hierarchy ([#308](https://github.com/matthewyjiang/rho/issues/308)) ([312b06f](https://github.com/matthewyjiang/rho/commit/312b06f7bf62101cb7da71a23cb18bc77e469c22))


### Bug Fixes

* **tui:** prevent agent output from starving input ([#304](https://github.com/matthewyjiang/rho/issues/304)) ([7bdcc3d](https://github.com/matthewyjiang/rho/commit/7bdcc3d4fea82f9fddba5cc0bc07bf976b228575))
* **tui:** prioritize interaction rendering ([#311](https://github.com/matthewyjiang/rho/issues/311)) ([0f2c0a8](https://github.com/matthewyjiang/rho/commit/0f2c0a8f84804767cb31185953307f7fa4a31524))
* **tui:** run inline shell commands during turns ([#309](https://github.com/matthewyjiang/rho/issues/309)) ([890a848](https://github.com/matthewyjiang/rho/commit/890a84826e42e6f01377ddc17268fdadce5dba69))
* **tui:** simplify shell output presentation ([#307](https://github.com/matthewyjiang/rho/issues/307)) ([f98e49f](https://github.com/matthewyjiang/rho/commit/f98e49fc51a1efcdcf02c2b461b9c77e0ee977fd))

## [1.0.5](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.0.4...rho-coding-agent-v1.0.5) (2026-07-16)


### Bug Fixes

* **models:** restore GPT-5.6 context limits ([#300](https://github.com/matthewyjiang/rho/issues/300)) ([71f2785](https://github.com/matthewyjiang/rho/commit/71f278592a187aaaf143b02ccd56c4682b21c211))

## [1.0.4](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.0.3...rho-coding-agent-v1.0.4) (2026-07-15)


### Bug Fixes

* **provider:** handle callback stream bursts ([#288](https://github.com/matthewyjiang/rho/issues/288)) ([0c996cf](https://github.com/matthewyjiang/rho/commit/0c996cf97f116d689e4363d2f28091a87468a12d))
* **reasoning:** refresh incomplete model metadata ([#289](https://github.com/matthewyjiang/rho/issues/289)) ([c2115f3](https://github.com/matthewyjiang/rho/commit/c2115f3103847ddff15dcbcdeeb091998dee1451))

## [1.0.3](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.0.2...rho-coding-agent-v1.0.3) (2026-07-15)


### Bug Fixes

* **skills:** load discovered skills outside workspace ([#285](https://github.com/matthewyjiang/rho/issues/285)) ([386173b](https://github.com/matthewyjiang/rho/commit/386173bad15f6ceafbee129cc1f4308004f0f924))


### Performance Improvements

* reduce hot-path allocations and redundant I/O ([#280](https://github.com/matthewyjiang/rho/issues/280)) ([c18e582](https://github.com/matthewyjiang/rho/commit/c18e5823156254dccf59080864e775990c1b89cb))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.0.1 to 1.0.2

## [1.0.2](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.0.1...rho-coding-agent-v1.0.2) (2026-07-15)


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 1.0.0 to 1.0.1

## [1.0.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v1.0.0...rho-coding-agent-v1.0.1) (2026-07-15)


### Bug Fixes

* **release:** separate application package ([#272](https://github.com/matthewyjiang/rho/issues/272)) ([55e8edf](https://github.com/matthewyjiang/rho/commit/55e8edfc950cddcd6ac94337d325a2408c8dac49))

## [1.0.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.29.1...rho-coding-agent-v1.0.0) (2026-07-15)


### Features

* **sdk:** add embeddable Rho runtime ([#262](https://github.com/matthewyjiang/rho/issues/262)) ([6fdac81](https://github.com/matthewyjiang/rho/commit/6fdac81b2a2d68331b72ecf768ad7631dada9d72))


### Bug Fixes

* **tui:** retry goal loop after incomplete runs ([#263](https://github.com/matthewyjiang/rho/issues/263)) ([35a6008](https://github.com/matthewyjiang/rho/commit/35a600899491129e290726e10067d08db1ce2498))


### Dependencies

* The following workspace dependencies were updated
  * dependencies
    * rho-sdk bumped from 0.1.0 to 1.0.0

## [0.29.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.29.0...rho-coding-agent-v0.29.1) (2026-07-15)


### Bug Fixes

* **anthropic:** use adaptive thinking effort ([#259](https://github.com/matthewyjiang/rho/issues/259)) ([39f875c](https://github.com/matthewyjiang/rho/commit/39f875c92e1196ba3255342656118fe1601371a0))
* **rtk:** record shell analytics ([#258](https://github.com/matthewyjiang/rho/issues/258)) ([66efc7b](https://github.com/matthewyjiang/rho/commit/66efc7b62c39eeb00803573bd5188fafdc3ec9f0))

## [0.29.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.28.1...rho-coding-agent-v0.29.0) (2026-07-14)


### Features

* **model:** preserve provider-native replay context ([#253](https://github.com/matthewyjiang/rho/issues/253)) ([3086c1a](https://github.com/matthewyjiang/rho/commit/3086c1a0f0dc11579efbf5b9573139afe239cb94))
* **tui:** add inline shell commands ([#254](https://github.com/matthewyjiang/rho/issues/254)) ([0cd61cd](https://github.com/matthewyjiang/rho/commit/0cd61cd14c9e4c011036221210125957fb57403d))

## [0.28.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.28.0...rho-coding-agent-v0.28.1) (2026-07-14)


### Bug Fixes

* **process:** render structured output ([#247](https://github.com/matthewyjiang/rho/issues/247)) ([2f422a3](https://github.com/matthewyjiang/rho/commit/2f422a3d81dbd9db4a57bacb8d2c34a352d4726a))
* **tui:** read Windows OSC palette responses ([#249](https://github.com/matthewyjiang/rho/issues/249)) ([51a3af3](https://github.com/matthewyjiang/rho/commit/51a3af37715e940724d66bc5588909410a402440))
* **tui:** reset jump button background ([#251](https://github.com/matthewyjiang/rho/issues/251)) ([45bc28c](https://github.com/matthewyjiang/rho/commit/45bc28cbd14c304cafbc77dee8e9fd54fff5df02))

## [0.28.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.27.1...rho-coding-agent-v0.28.0) (2026-07-14)


### Features

* **agent:** improve abort and steering lifecycle ([#238](https://github.com/matthewyjiang/rho/issues/238)) ([56b06cf](https://github.com/matthewyjiang/rho/commit/56b06cf3b9e09e03dfb8156cb5c5951385f21171))
* **export:** render LaTeX math in HTML transcripts ([#235](https://github.com/matthewyjiang/rho/issues/235)) ([c72d070](https://github.com/matthewyjiang/rho/commit/c72d07003356a63fa082c19d361c662759299a23))
* **tui:** make @ file search inline and directory-scoped ([#231](https://github.com/matthewyjiang/rho/issues/231)) ([f9bce1e](https://github.com/matthewyjiang/rho/commit/f9bce1e176ddf416837792f06b5e10f958edc28a))


### Bug Fixes

* **ci:** wait for descendant pid contents ([#236](https://github.com/matthewyjiang/rho/issues/236)) ([300a25e](https://github.com/matthewyjiang/rho/commit/300a25e031ab1d871993e991c5fef01bd9105c6e))
* **tui:** anchor spinner above composer ([#244](https://github.com/matthewyjiang/rho/issues/244)) ([432e64d](https://github.com/matthewyjiang/rho/commit/432e64d9b584a998c45f28368dadf68636e06fd2))
* **tui:** clarify goal command prompts ([#237](https://github.com/matthewyjiang/rho/issues/237)) ([e826729](https://github.com/matthewyjiang/rho/commit/e82672916a9887b13b6ef3b9d763af293b700f44))
* **tui:** preview streamed tool calls ([#243](https://github.com/matthewyjiang/rho/issues/243)) ([9d78c5d](https://github.com/matthewyjiang/rho/commit/9d78c5d74e05b0d0621d1f8c04ea024596ef3669))
* **tui:** show placeholder for hidden reasoning ([#242](https://github.com/matthewyjiang/rho/issues/242)) ([f1d1e8c](https://github.com/matthewyjiang/rho/commit/f1d1e8c534318dfa71c21e0aa62020bdb39f4dcf))

## [0.27.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.27.0...rho-coding-agent-v0.27.1) (2026-07-13)


### Bug Fixes

* **reasoning:** rehydrate incomplete model effort metadata ([#224](https://github.com/matthewyjiang/rho/issues/224)) ([85405ad](https://github.com/matthewyjiang/rho/commit/85405ad69411485121ce1a7c32ff72cb2ca4d28b))
* **tui:** keep mouse wheel working under wezterm on windows ([#228](https://github.com/matthewyjiang/rho/issues/228)) ([0c947c6](https://github.com/matthewyjiang/rho/commit/0c947c66c3f70248f078004e7d3ae28071550a49))
* **tui:** keep shift+tab on windows under conpty ([#226](https://github.com/matthewyjiang/rho/issues/226)) ([69fc13c](https://github.com/matthewyjiang/rho/commit/69fc13ccb25d1fab2f1da5eb410bd64b97473db5))
* **update:** detect Scoop installs on Windows ([#225](https://github.com/matthewyjiang/rho/issues/225)) ([f9c50ec](https://github.com/matthewyjiang/rho/commit/f9c50ec3b52c003fa38e5695e6ee6435e6658bbf))

## [0.27.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.26.0...rho-coding-agent-v0.27.0) (2026-07-13)


### Features

* **reasoning:** use model-supported effort levels ([#221](https://github.com/matthewyjiang/rho/issues/221)) ([54a5190](https://github.com/matthewyjiang/rho/commit/54a51908ae0b9664db1991c30857a35aa0f2d584))
* **xai:** add OAuth provider support ([#220](https://github.com/matthewyjiang/rho/issues/220)) ([b053c99](https://github.com/matthewyjiang/rho/commit/b053c9993e0df57fd27c07c191a4fbf594acc51b))

## [0.26.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.25.0...rho-coding-agent-v0.26.0) (2026-07-13)


### Features

* **diagnostics:** add rho runtime introspection ([#215](https://github.com/matthewyjiang/rho/issues/215)) ([6ff60f6](https://github.com/matthewyjiang/rho/commit/6ff60f62d452debf8d4adc1e76128142a84bcaa9))
* **tools:** add atomic multi-file edits ([#217](https://github.com/matthewyjiang/rho/issues/217)) ([f0318e0](https://github.com/matthewyjiang/rho/commit/f0318e03cc597c5cb535c41945a3440d9aed17e3))
* **tui:** add /export HTML session transcript command ([#216](https://github.com/matthewyjiang/rho/issues/216)) ([c0abace](https://github.com/matthewyjiang/rho/commit/c0abacec3b775ada2111e4a13dc664e72f539041))


### Bug Fixes

* **models:** reduce GPT-5.6 context limits ([#213](https://github.com/matthewyjiang/rho/issues/213)) ([2f52408](https://github.com/matthewyjiang/rho/commit/2f524085743293dd540ac9b530c08175d4bdc9a2))

## [0.25.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.24.1...rho-coding-agent-v0.25.0) (2026-07-13)


### ⚠ BREAKING CHANGES

* **tools:** start_process, poll_process, write_process, stop_process, and list_processes are replaced by the process tool with start, poll, and stop actions. Process stdin writing and listing are no longer supported.

### Features

* **prompt:** strengthen coding agent guidance ([#209](https://github.com/matthewyjiang/rho/issues/209)) ([3056bcc](https://github.com/matthewyjiang/rho/commit/3056bccddbd416943b636ea40dfad3eee7723508))
* **tui:** add OAuth usage limits command ([#210](https://github.com/matthewyjiang/rho/issues/210)) ([cef1f80](https://github.com/matthewyjiang/rho/commit/cef1f808a913a82161091aef5593ec6893d5fbe9))


### Bug Fixes

* address performance, rendering, and correctness audit ([#207](https://github.com/matthewyjiang/rho/issues/207)) ([28d4ac5](https://github.com/matthewyjiang/rho/commit/28d4ac56840ea67479e7ac292494f74495287837))


### Code Refactoring

* **tools:** collapse background process controls ([#205](https://github.com/matthewyjiang/rho/issues/205)) ([bfa31ae](https://github.com/matthewyjiang/rho/commit/bfa31ae744ff9d2a3dd45e083f912ebd9d8b5913))

## [0.24.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.24.0...rho-coding-agent-v0.24.1) (2026-07-12)


### Bug Fixes

* **ci:** treat zombie descendants as terminated ([#202](https://github.com/matthewyjiang/rho/issues/202)) ([9dae958](https://github.com/matthewyjiang/rho/commit/9dae95869556b3bfe8d5411a800bd22c46868708))

## [0.24.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.23.0...rho-coding-agent-v0.24.0) (2026-07-12)


### Features

* **tools:** add managed background processes ([#199](https://github.com/matthewyjiang/rho/issues/199)) ([9c6e75f](https://github.com/matthewyjiang/rho/commit/9c6e75f792e20041cfd2221e4fc170f04bcebbd3))
* **tui:** add colors for web and questionnaire tools ([#191](https://github.com/matthewyjiang/rho/issues/191)) ([01d7003](https://github.com/matthewyjiang/rho/commit/01d70037879219451a029778221f899d36e51af6))
* **tui:** add custom prompt templates ([#196](https://github.com/matthewyjiang/rho/issues/196)) ([f4b0ec1](https://github.com/matthewyjiang/rho/commit/f4b0ec139d2f1e062d7979aa682f0ed93e0e6363))
* **tui:** use fuzzy model search ([#197](https://github.com/matthewyjiang/rho/issues/197)) ([0e82857](https://github.com/matthewyjiang/rho/commit/0e82857a691827c89d5ef3c2aa413bcc20f3a1c0))


### Bug Fixes

* **openai:** stream Codex websocket events immediately ([#200](https://github.com/matthewyjiang/rho/issues/200)) ([1f28a48](https://github.com/matthewyjiang/rho/commit/1f28a48386b52f73de34226bb16f3a734c009169))
* **tui:** support ansi dimming on windows ([#192](https://github.com/matthewyjiang/rho/issues/192)) ([5a4d793](https://github.com/matthewyjiang/rho/commit/5a4d7933eb7a24013cdf37b5985150d5b80225c7))


### Performance Improvements

* optimize streaming, rendering, and session hot paths ([#198](https://github.com/matthewyjiang/rho/issues/198)) ([d043d1f](https://github.com/matthewyjiang/rho/commit/d043d1f3b580f3f62b82cc023ade095140c032ca))
* **tui:** keep input responsive during agent output ([#195](https://github.com/matthewyjiang/rho/issues/195)) ([4a8f63d](https://github.com/matthewyjiang/rho/commit/4a8f63dad80ef10c705a5d30c6dc3a0e34606772))

## [0.23.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.22.1...rho-coding-agent-v0.23.0) (2026-07-11)


### Features

* **config:** organize settings and add keybindings ([#186](https://github.com/matthewyjiang/rho/issues/186)) ([394aa35](https://github.com/matthewyjiang/rho/commit/394aa35d62af2b1f3e6558a39dedc188c063332f))
* **tui:** add diff and doctor commands ([#187](https://github.com/matthewyjiang/rho/issues/187)) ([4b59d6f](https://github.com/matthewyjiang/rho/commit/4b59d6f04e9ac92a72d27770c20926c5dbe36344))
* **tui:** add goal command ([#189](https://github.com/matthewyjiang/rho/issues/189)) ([e134003](https://github.com/matthewyjiang/rho/commit/e134003d8e5e70a32025f4437e3389bb54c7bfa3))


### Bug Fixes

* **agent:** bound invalid response retries ([#179](https://github.com/matthewyjiang/rho/issues/179)) ([168c6e3](https://github.com/matthewyjiang/rho/commit/168c6e3337879956d358fe515eb6d3c6b8de9b8a))
* **openai:** accept compact SSE data fields ([#180](https://github.com/matthewyjiang/rho/issues/180)) ([99e5da4](https://github.com/matthewyjiang/rho/commit/99e5da4e4dde45f22c6a17d982c340696d3889fa))
* **tools:** terminate bash process groups on timeout ([#181](https://github.com/matthewyjiang/rho/issues/181)) ([eb4863c](https://github.com/matthewyjiang/rho/commit/eb4863c1b5fa80560d1ee840c516b23e59bdcd8b))
* **tui:** interrupt active tool calls on esc ([#184](https://github.com/matthewyjiang/rho/issues/184)) ([8c08843](https://github.com/matthewyjiang/rho/commit/8c088436a7100479aaf75612c4354bfddafcdb9f))
* **tui:** keep running after cancelling questionnaire ([#182](https://github.com/matthewyjiang/rho/issues/182)) ([891aab6](https://github.com/matthewyjiang/rho/commit/891aab65a228cca2c511b8715b6bdfaaae5b8dab))

## [0.22.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.22.0...rho-coding-agent-v0.22.1) (2026-07-10)


### Bug Fixes

* **codex:** validate websocket continuation state ([#177](https://github.com/matthewyjiang/rho/issues/177)) ([41479d2](https://github.com/matthewyjiang/rho/commit/41479d26c04cbf06336fbe6b9d333acd397809c3))
* **tui:** capture mouse wheel events on windows ([#174](https://github.com/matthewyjiang/rho/issues/174)) ([cba1488](https://github.com/matthewyjiang/rho/commit/cba14886e1e46b374779bc271c53e9640a489c91))

## [0.22.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.21.1...rho-coding-agent-v0.22.0) (2026-07-10)


### Features

* **tools:** display colored file diffs ([#169](https://github.com/matthewyjiang/rho/issues/169)) ([b73e0fb](https://github.com/matthewyjiang/rho/commit/b73e0fb83fd88eae159d82a37a62281eba28afb0))


### Bug Fixes

* **model:** recover from stalled provider streams ([#171](https://github.com/matthewyjiang/rho/issues/171)) ([7232799](https://github.com/matthewyjiang/rho/commit/7232799e83efd97d9cd25ba18087a71ffed3f899))
* **tui:** restore transcript copy support ([#168](https://github.com/matthewyjiang/rho/issues/168)) ([8b9da7e](https://github.com/matthewyjiang/rho/commit/8b9da7ea37739934080a621e068d99ebf2ea8a09))

## [0.21.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.21.0...rho-coding-agent-v0.21.1) (2026-07-10)


### Bug Fixes

* **codex:** prevent Sol tool call loops ([#165](https://github.com/matthewyjiang/rho/issues/165)) ([2a16eca](https://github.com/matthewyjiang/rho/commit/2a16ecaba342e952b0ce09ab830481232c402ba0))

## [0.21.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.20.0...rho-coding-agent-v0.21.0) (2026-07-09)


### Features

* **tui:** render markdown tables ([#160](https://github.com/matthewyjiang/rho/issues/160)) ([2c2b83c](https://github.com/matthewyjiang/rho/commit/2c2b83cb4c3961ac07441fa0505170915721f6b2))


### Bug Fixes

* **codex:** align responses lite transport ([#162](https://github.com/matthewyjiang/rho/issues/162)) ([0791033](https://github.com/matthewyjiang/rho/commit/0791033d7c4796a328fa79254e2fbd3d6b8d3993))
* **tui:** fill tool rows containing control characters ([#159](https://github.com/matthewyjiang/rho/issues/159)) ([cd37440](https://github.com/matthewyjiang/rho/commit/cd37440837a22cec57ad6c2d2795eb052c4092e6))

## [0.20.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.19.0...rho-coding-agent-v0.20.0) (2026-07-09)


### Features

* **models:** add pinned model picker favorites ([#148](https://github.com/matthewyjiang/rho/issues/148)) ([ee8b5bc](https://github.com/matthewyjiang/rho/commit/ee8b5bc79abaaad8d443aea25c765ec694af8942))
* **tui:** add manual compact command ([#151](https://github.com/matthewyjiang/rho/issues/151)) ([1c39dec](https://github.com/matthewyjiang/rho/commit/1c39decd88aeee721c7cb855d9b1d12b2adb0710))
* **tui:** autocomplete file paths with @ ([#155](https://github.com/matthewyjiang/rho/issues/155)) ([beaaa9f](https://github.com/matthewyjiang/rho/commit/beaaa9fe84865a15fe9ffccc97362264b261ecb4))


### Bug Fixes

* **reasoning:** map codex effort by model ([#150](https://github.com/matthewyjiang/rho/issues/150)) ([e4a95e1](https://github.com/matthewyjiang/rho/commit/e4a95e14bc7faef48f431260680f36f06a0a7112))
* **tui:** defer model changes until agent run ends ([#152](https://github.com/matthewyjiang/rho/issues/152)) ([78dfd33](https://github.com/matthewyjiang/rho/commit/78dfd33344d0f4c39767ecd601d642a1b5a64b8a))
* **tui:** filter logout provider picker ([#153](https://github.com/matthewyjiang/rho/issues/153)) ([8a9e449](https://github.com/matthewyjiang/rho/commit/8a9e449df6e18c5833da6c19347eb74621799cdc))
* **tui:** hide inactive history scrollbar ([#147](https://github.com/matthewyjiang/rho/issues/147)) ([8db9843](https://github.com/matthewyjiang/rho/commit/8db9843ddaac2dc3f246452d1e5c1a91886c7e06))
* **tui:** restore multiline paste handling on Windows ([#157](https://github.com/matthewyjiang/rho/issues/157)) ([6d63adf](https://github.com/matthewyjiang/rho/commit/6d63adf4b0ea56d643fcb56ccf7034de9c3d1489))

## [0.19.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.18.1...rho-coding-agent-v0.19.0) (2026-07-09)


### Features

* **tui:** add app-owned transcript scrolling ([#144](https://github.com/matthewyjiang/rho/issues/144)) ([a62dbb5](https://github.com/matthewyjiang/rho/commit/a62dbb5bb9132157f45b642ec9c37d2bd80b938b))

## [0.18.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.18.0...rho-coding-agent-v0.18.1) (2026-07-09)


### Bug Fixes

* **model:** use copilot api models without fallback ([#140](https://github.com/matthewyjiang/rho/issues/140)) ([c5756d8](https://github.com/matthewyjiang/rho/commit/c5756d80750177d62ffd524cf376c8d17f7b13e5))
* **tui:** collapse pasted key bursts ([#139](https://github.com/matthewyjiang/rho/issues/139)) ([805fb4d](https://github.com/matthewyjiang/rho/commit/805fb4db38db5039557617ee9026f0ef9d1987f6))
* **tui:** place spinner above input box ([#141](https://github.com/matthewyjiang/rho/issues/141)) ([edb3093](https://github.com/matthewyjiang/rho/commit/edb3093780e6100e05e70bf159f2c2ce8f4b9b41))

## [0.18.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.17.1...rho-coding-agent-v0.18.0) (2026-07-09)


### Features

* **agent:** add auto compaction ([#131](https://github.com/matthewyjiang/rho/issues/131)) ([e4dbc74](https://github.com/matthewyjiang/rho/commit/e4dbc74f5c32a6d1c57a856e86979ba483f6f45c))

## [0.17.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.17.0...rho-coding-agent-v0.17.1) (2026-07-08)


### Bug Fixes

* **ci:** repair Arch package workflow ([#133](https://github.com/matthewyjiang/rho/issues/133)) ([8d351e7](https://github.com/matthewyjiang/rho/commit/8d351e7549217a4ebd94d7077f61882583a31d5f))

## [0.17.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.16.1...rho-coding-agent-v0.17.0) (2026-07-08)


### Features

* **auth:** add Codex device login ([#128](https://github.com/matthewyjiang/rho/issues/128)) ([135efef](https://github.com/matthewyjiang/rho/commit/135efeff41672a52b69c4819c76d4be2b8931f6c))
* **questionnaire:** add user question tool ([#127](https://github.com/matthewyjiang/rho/issues/127)) ([3ccef80](https://github.com/matthewyjiang/rho/commit/3ccef805ea852e54a5df00ad559189fd84ca8af7))

## [0.16.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.16.0...rho-coding-agent-v0.16.1) (2026-07-07)


### Bug Fixes

* **tui:** preview partial streaming lines ([#122](https://github.com/matthewyjiang/rho/issues/122)) ([2aa570f](https://github.com/matthewyjiang/rho/commit/2aa570f0c165f16b6b0fa86563a9ae03bbf3c87c))
* **tui:** remove status info line ([#123](https://github.com/matthewyjiang/rho/issues/123)) ([926666f](https://github.com/matthewyjiang/rho/commit/926666fb2ad9e4d5c725308192707c66b8915e9e))

## [0.16.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.15.3...rho-coding-agent-v0.16.0) (2026-07-07)


### Features

* **herdr:** report rho agent state ([#117](https://github.com/matthewyjiang/rho/issues/117)) ([fa4c18b](https://github.com/matthewyjiang/rho/commit/fa4c18bfa27fc19aa8b6094d19d8e0f47974c790))
* **tui:** style input by reasoning level ([#119](https://github.com/matthewyjiang/rho/issues/119)) ([8b9a71c](https://github.com/matthewyjiang/rho/commit/8b9a71c26efaf5a45a171be8204731b4149ef6ce))


### Bug Fixes

* **tui:** stabilize live rendering ([#120](https://github.com/matthewyjiang/rho/issues/120)) ([9ad7a9c](https://github.com/matthewyjiang/rho/commit/9ad7a9c42d3abb3cccc0ce881c212b2f1d0ab018))

## [0.15.3](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.15.2...rho-coding-agent-v0.15.3) (2026-07-04)


### Bug Fixes

* **commands:** treat multiline slash input as prompt ([#115](https://github.com/matthewyjiang/rho/issues/115)) ([1f0a0f5](https://github.com/matthewyjiang/rho/commit/1f0a0f59e0a927545c389db9606cfd371dc52906))
* **tools:** improve shell output robustness and edit/read validation ([#112](https://github.com/matthewyjiang/rho/issues/112)) ([6a0f1b1](https://github.com/matthewyjiang/rho/commit/6a0f1b16d4279eb268f93460a2b032ab5bb95c7b))
* **tui:** avoid rerendering history on viewport height changes ([#114](https://github.com/matthewyjiang/rho/issues/114)) ([2436480](https://github.com/matthewyjiang/rho/commit/2436480536f6ec8a0ef1b60e78e4a5614a2ab632))

## [0.15.2](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.15.1...rho-coding-agent-v0.15.2) (2026-07-01)


### Bug Fixes

* **edit-file:** normalize line endings for replacements ([#109](https://github.com/matthewyjiang/rho/issues/109)) ([c1b7b44](https://github.com/matthewyjiang/rho/commit/c1b7b4484fc2ff146c32593a470e1ac4acf69dfc))

## [0.15.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.15.0...rho-coding-agent-v0.15.1) (2026-07-01)


### Bug Fixes

* **update:** avoid automatic Windows updates ([#106](https://github.com/matthewyjiang/rho/issues/106)) ([738b4ed](https://github.com/matthewyjiang/rho/commit/738b4ed61241401bb08b9a6efec289f06b30e005))

## [0.15.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.14.1...rho-coding-agent-v0.15.0) (2026-06-30)


### Features

* **tools:** add built-in rtk command rewriting ([#103](https://github.com/matthewyjiang/rho/issues/103)) ([57e890b](https://github.com/matthewyjiang/rho/commit/57e890b05b43d7f0ade80c8050d4c1751fdbcdea))

## [0.14.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.14.0...rho-coding-agent-v0.14.1) (2026-06-30)


### Bug Fixes

* **windows:** avoid suspicious powershell install patterns ([#96](https://github.com/matthewyjiang/rho/issues/96)) ([6dd8009](https://github.com/matthewyjiang/rho/commit/6dd80098dac360c0532d13e255ae5fa28a316049))

## [0.14.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.13.1...rho-coding-agent-v0.14.0) (2026-06-30)


### Features

* **auth:** use device code login for GitHub Copilot ([#91](https://github.com/matthewyjiang/rho/issues/91)) ([7abae3c](https://github.com/matthewyjiang/rho/commit/7abae3cacdd87a22d95b6bba64a0b98670fbd2f4))


### Bug Fixes

* **tui:** collapse pasted input markers ([#94](https://github.com/matthewyjiang/rho/issues/94)) ([3cd0758](https://github.com/matthewyjiang/rho/commit/3cd07588ca1112ff6e30229bdb6921e35116d11f))
* **update:** defer windows executable replacement ([#92](https://github.com/matthewyjiang/rho/issues/92)) ([ffd839d](https://github.com/matthewyjiang/rho/commit/ffd839d3480fd5a94951065a0cc34444c2087e2f))

## [0.13.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.13.0...rho-coding-agent-v0.13.1) (2026-06-29)


### Bug Fixes

* **anthropic:** sanitize tool schemas ([#89](https://github.com/matthewyjiang/rho/issues/89)) ([7016a93](https://github.com/matthewyjiang/rho/commit/7016a93e38321c1eb8e63ab4a0a95157b103a64a))

## [0.13.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.12.1...rho-coding-agent-v0.13.0) (2026-06-29)


### Features

* **images:** support message image attachments ([#88](https://github.com/matthewyjiang/rho/issues/88)) ([5bef034](https://github.com/matthewyjiang/rho/commit/5bef034d3172320d784d5dd4546a9cf1f516b8a3))
* **provider:** add github copilot provider ([#81](https://github.com/matthewyjiang/rho/issues/81)) ([fc52828](https://github.com/matthewyjiang/rho/commit/fc528286ea685b3f88b206131eea49c6e9091683))
* **update:** add update checks and command ([#87](https://github.com/matthewyjiang/rho/issues/87)) ([b889907](https://github.com/matthewyjiang/rho/commit/b8899076ae78b7ae9f0fce9f3d17300299fd82a5))


### Bug Fixes

* **tui:** show tool calls before results ([#83](https://github.com/matthewyjiang/rho/issues/83)) ([b95727d](https://github.com/matthewyjiang/rho/commit/b95727df7d0b25567194e73de675d2874a0c5f24))

## [0.12.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.12.0...rho-coding-agent-v0.12.1) (2026-06-27)


### Bug Fixes

* **tui:** improve block foreground contrast ([#78](https://github.com/matthewyjiang/rho/issues/78)) ([12ae234](https://github.com/matthewyjiang/rho/commit/12ae2348111d161300be89973cf9d519b1970483))
* **web:** use hosted codex search ([#79](https://github.com/matthewyjiang/rho/issues/79)) ([41a4227](https://github.com/matthewyjiang/rho/commit/41a422736b89b21b8c3df00dded3448683d89c9f))

## [0.12.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.11.0...rho-coding-agent-v0.12.0) (2026-06-26)


### Features

* **tui:** add new session slash command ([#73](https://github.com/matthewyjiang/rho/issues/73)) ([f8a4bde](https://github.com/matthewyjiang/rho/commit/f8a4bde7ff8673a7460bc6c34cdb985bf95877a1))
* **tui:** add prompt history and queued edits ([#68](https://github.com/matthewyjiang/rho/issues/68)) ([8bf14bd](https://github.com/matthewyjiang/rho/commit/8bf14bdf6c90d48279b0be8d07609390fe2745ee))
* **tui:** add reasoning output toggle ([#72](https://github.com/matthewyjiang/rho/issues/72)) ([5fd989c](https://github.com/matthewyjiang/rho/commit/5fd989c28aeb86e928dd6f7929f8f81d17770b2f))
* **web:** add zero-config web access tools ([#77](https://github.com/matthewyjiang/rho/issues/77)) ([e3a0052](https://github.com/matthewyjiang/rho/commit/e3a00527af165a1fce3dad53a81716847c1f420a))

## [0.11.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.10.0...rho-coding-agent-v0.11.0) (2026-06-24)


### Features

* **packaging:** add Arch Linux package and mjiang-extras publishing ([#61](https://github.com/matthewyjiang/rho/issues/61)) ([c419184](https://github.com/matthewyjiang/rho/commit/c419184933805ba8d2da814a7fc26124678f25ba))


### Bug Fixes

* **packaging:** disable LTO to fix linking with Arch's lld ([#65](https://github.com/matthewyjiang/rho/issues/65)) ([11fbb4d](https://github.com/matthewyjiang/rho/commit/11fbb4d11fddf82e1ad5035a63d4e7d4b6731c59))
* **packaging:** set SQLITE3_LIB_DIR to fix system SQLite linking ([#63](https://github.com/matthewyjiang/rho/issues/63)) ([1803d5b](https://github.com/matthewyjiang/rho/commit/1803d5b5fae93d62e651c1ea47326e488b504971))
* **packaging:** use bundled SQLite instead of fighting system detection ([#64](https://github.com/matthewyjiang/rho/issues/64)) ([defb2f7](https://github.com/matthewyjiang/rho/commit/defb2f7e96d87746690f98b4317c47cd0ccc3456))
* **packaging:** use system SQLite and disable LTO ([#66](https://github.com/matthewyjiang/rho/issues/66)) ([d91b7d9](https://github.com/matthewyjiang/rho/commit/d91b7d9bde5144c97f1c8739db9a2db140430966))

## [0.10.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.9.3...rho-coding-agent-v0.10.0) (2026-06-24)


### Features

* **model:** add anthropic provider and registry ([#60](https://github.com/matthewyjiang/rho/issues/60)) ([037468c](https://github.com/matthewyjiang/rho/commit/037468c466baa2d305f37fdc001376a38838a0a7))


### Bug Fixes

* **auth:** chunk large windows credentials ([#57](https://github.com/matthewyjiang/rho/issues/57)) ([8515a41](https://github.com/matthewyjiang/rho/commit/8515a4177014dd6bcc08be9ffe64331649e27f20))

## [0.9.3](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.9.2...rho-coding-agent-v0.9.3) (2026-06-24)


### Bug Fixes

* **auth:** use localhost for Codex OAuth redirect ([#55](https://github.com/matthewyjiang/rho/issues/55)) ([1484983](https://github.com/matthewyjiang/rho/commit/14849830444bca9e9c6ebe7c0c638d77f3c830df))
* **windows:** silence terminal theme warnings ([#54](https://github.com/matthewyjiang/rho/issues/54)) ([88c3e33](https://github.com/matthewyjiang/rho/commit/88c3e33bcac46db8668fcb7964c3b006851d6af5))

## [0.9.2](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.9.1...rho-coding-agent-v0.9.2) (2026-06-24)


### Bug Fixes

* **tui:** tolerate unsupported keyboard enhancements ([#51](https://github.com/matthewyjiang/rho/issues/51)) ([176283c](https://github.com/matthewyjiang/rho/commit/176283c98ac5a0b7123ae3793e0dd15d5af000a4))

## [0.9.1](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.9.0...rho-coding-agent-v0.9.1) (2026-06-24)


### Bug Fixes

* **windows:** improve installer and shell support ([#47](https://github.com/matthewyjiang/rho/issues/47)) ([4d6da5b](https://github.com/matthewyjiang/rho/commit/4d6da5b7912a9a76a0b1cceee5ce491f45d7ed8f))

## [0.9.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.8.0...rho-coding-agent-v0.9.0) (2026-06-23)


### Features

* **install:** add prebuilt binary installers ([#45](https://github.com/matthewyjiang/rho/issues/45)) ([247538d](https://github.com/matthewyjiang/rho/commit/247538dac72b854c49adcac222f63ad33f877b3a))

## [0.8.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.7.0...rho-coding-agent-v0.8.0) (2026-06-23)


### Features

* **cli:** add context override flags ([#42](https://github.com/matthewyjiang/rho/issues/42)) ([53aa63e](https://github.com/matthewyjiang/rho/commit/53aa63e8c69607781eb9e3a722abc6b3005a0306))

## [0.7.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.6.0...rho-coding-agent-v0.7.0) (2026-06-23)


### Features

* **agent:** optimize token context handling ([#28](https://github.com/matthewyjiang/rho/issues/28)) ([e3957c2](https://github.com/matthewyjiang/rho/commit/e3957c2e1d2b40b15692423e0c0f001b1d9c870b))
* **tui:** add ansi theme and markdown rendering ([#32](https://github.com/matthewyjiang/rho/issues/32)) ([ad9b3f6](https://github.com/matthewyjiang/rho/commit/ad9b3f6430723e080f84b8c575121af3796d60d3))
* **tui:** add ansi themed markdown rendering ([#35](https://github.com/matthewyjiang/rho/issues/35)) ([976accd](https://github.com/matthewyjiang/rho/commit/976accd5bb39692bea7dbf00d2961d9b24dd2ad3))
* **tui:** add loading spinner for generation ([#37](https://github.com/matthewyjiang/rho/issues/37)) ([05d9600](https://github.com/matthewyjiang/rho/commit/05d9600d3dd005c45482a1f916923905ef6227a9))
* **tui:** keep composer interactive during turns ([#39](https://github.com/matthewyjiang/rho/issues/39)) ([2fcde2c](https://github.com/matthewyjiang/rho/commit/2fcde2cebb745f02b2671eef347246312aa7c68f))
* **tui:** truncate tool output lines ([#26](https://github.com/matthewyjiang/rho/issues/26)) ([5479372](https://github.com/matthewyjiang/rho/commit/54793729d1bc65bb3ab411a3631d4e0de8f5b9b5))


### Bug Fixes

* **tui:** anchor inline status line ([#36](https://github.com/matthewyjiang/rho/issues/36)) ([2716fd2](https://github.com/matthewyjiang/rho/commit/2716fd2604dc739239819f11437e9c7f9b57d33a))
* **tui:** clamp inline picker text ([#40](https://github.com/matthewyjiang/rho/issues/40)) ([89cc49a](https://github.com/matthewyjiang/rho/commit/89cc49ab5754e077d9eed5db4a2147cee911424a))
* **tui:** make model streaming append-only ([#30](https://github.com/matthewyjiang/rho/issues/30)) ([3878383](https://github.com/matthewyjiang/rho/commit/3878383ddbd6a084c61d945cdcae95bebd3660b4))
* **tui:** use latest response for cache hit rate ([#38](https://github.com/matthewyjiang/rho/issues/38)) ([136f054](https://github.com/matthewyjiang/rho/commit/136f054e190402679bed5993d641e261c7daa205))

## [0.6.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.5.0...rho-coding-agent-v0.6.0) (2026-06-22)


### Features

* **session:** add interactive resume picker ([#24](https://github.com/matthewyjiang/rho/issues/24)) ([19c5809](https://github.com/matthewyjiang/rho/commit/19c5809da34bb75f051d32062d3274d99ad54858))
* **tui:** add config picker and statusline ([#23](https://github.com/matthewyjiang/rho/issues/23)) ([2a179f7](https://github.com/matthewyjiang/rho/commit/2a179f7794967be6532772d7bbd40a2660fd2f31))


### Bug Fixes

* **tui:** reflow transcript on resize ([#21](https://github.com/matthewyjiang/rho/issues/21)) ([910518c](https://github.com/matthewyjiang/rho/commit/910518c9b4f0198ece896ed9b0d32d3f1f721d95))

## [0.5.0](https://github.com/matthewyjiang/rho/compare/rho-coding-agent-v0.4.0...rho-coding-agent-v0.5.0) (2026-06-22)


### Features

* **auth:** add interactive login credentials ([#18](https://github.com/matthewyjiang/rho/issues/18)) ([fd6a38e](https://github.com/matthewyjiang/rho/commit/fd6a38ee300dda9df429b059e22df56e24490b59))
* **skills:** add skill discovery and slash loading ([#19](https://github.com/matthewyjiang/rho/issues/19)) ([a0090de](https://github.com/matthewyjiang/rho/commit/a0090de12c408522bdcf0beb7f5c7c1f726741e0))


### Bug Fixes

* **release:** use stable release please component ([#16](https://github.com/matthewyjiang/rho/issues/16)) ([74df53a](https://github.com/matthewyjiang/rho/commit/74df53a59f0705db48028152b748c4cc1b9af97b))

## [0.4.0](https://github.com/matthewyjiang/rho/compare/rho-agent-v0.3.0...rho-coding-agent-v0.4.0) (2026-06-22)


### Features

* **model:** add static model catalog ([#10](https://github.com/matthewyjiang/rho/issues/10)) ([2f568a7](https://github.com/matthewyjiang/rho/commit/2f568a7518e1fecfa50693e2d1adb4d9386f8e89))

## [0.3.0](https://github.com/matthewyjiang/rho/compare/rho-agent-v0.2.0...rho-agent-v0.3.0) (2026-06-21)


### Features

* **session:** persist interactive sessions ([#8](https://github.com/matthewyjiang/rho/issues/8)) ([6b9393d](https://github.com/matthewyjiang/rho/commit/6b9393d272ef8b99b9aaaf1167d283888452ff48))


### Bug Fixes

* **docs:** set VitePress pages base ([#6](https://github.com/matthewyjiang/rho/issues/6)) ([af18224](https://github.com/matthewyjiang/rho/commit/af182243a8edae15ffde25a6e1fe1e1d4d84ef8c))

## [0.2.0](https://github.com/matthewyjiang/rho/compare/rho-agent-v0.1.0...rho-agent-v0.2.0) (2026-06-21)


### Features

* **tui:** add interactive ratatui shell ([#3](https://github.com/matthewyjiang/rho/issues/3)) ([85062d7](https://github.com/matthewyjiang/rho/commit/85062d72b5c59406431357d013250698efbec8f1))

## 0.1.0 (2026-06-21)


### Features

* **auth:** support codex oauth auth ([100233d](https://github.com/matthewyjiang/rho/commit/100233d2f5315254fc6ca195df8a5c031f9ca04d))
* **config:** persist provider and use current working directory ([179526b](https://github.com/matthewyjiang/rho/commit/179526b20f63fc56633aceb6f972acfd96a5a1b7))
* **history:** add persistent message history ([b28c1e9](https://github.com/matthewyjiang/rho/commit/b28c1e9e736161d934cd8cca7ff3f3111c5f242a))
* **model:** support openai tool call blocks ([9223c25](https://github.com/matthewyjiang/rho/commit/9223c252b9653b35035d2978120492724c8f730b))


### Bug Fixes

* **prompt:** harden prompt tool call parsing ([006258f](https://github.com/matthewyjiang/rho/commit/006258f61a51cf8aa6899eae5a1e62ff62e1b6ca))
* **prompt:** parse first fenced json object ([bdf6236](https://github.com/matthewyjiang/rho/commit/bdf62366257037356040f9bfd8ebc5e9e059b138))
