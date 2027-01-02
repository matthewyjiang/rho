# Changelog

## [2.0.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.45.0...rho-protocol-v2.0.0) (2027-01-02)


### ⚠ BREAKING CHANGES

* **protocol:** give the remaining messages one type each ([#3606](https://github.com/matthewyjiang/rho/issues/3606))
* **extensions:** keep extensions in one place ([#3593](https://github.com/matthewyjiang/rho/issues/3593))
* **protocol:** give the hello, status and pairing one type each ([#3578](https://github.com/matthewyjiang/rho/issues/3578))
* **protocol:** give each session message one type
* **protocol:** give each session message one type ([#3575](https://github.com/matthewyjiang/rho/issues/3575))
* **providers:** share setup forms between first run and login ([#3524](https://github.com/matthewyjiang/rho/issues/3524))
* **protocol:** speak 0.2 and name the older side of a link ([#3553](https://github.com/matthewyjiang/rho/issues/3553))
* **daemon:** `rho daemon serve --http` and `rho mcp serve --http` are removed. The daemon serves the bridge (`rho daemon bridge setup`) and MCP over HTTP (`rho mcp setup`) itself; a bridge service rho installed moves by itself.

### Features

* **daemon:** run the bridge and MCP server only in the daemon ([#3556](https://github.com/matthewyjiang/rho/issues/3556)) ([10e8d04](https://github.com/matthewyjiang/rho/commit/10e8d0416ebbf6b1e0a33a1e00a7ed696f8b2321))
* **extensions:** connect Codeberg, Gitea and GitCafe with built-in extensions ([#3535](https://github.com/matthewyjiang/rho/issues/3535)) ([768599a](https://github.com/matthewyjiang/rho/commit/768599a0ac8bcc3f657599ddb5aad03ba3a340aa))
* **extensions:** keep extensions in one place ([#3593](https://github.com/matthewyjiang/rho/issues/3593)) ([fab6836](https://github.com/matthewyjiang/rho/commit/fab6836d9956ce3b2b411116eefb875fa48d1db8))
* **extensions:** let scripts pass input and named variables to programs ([#3580](https://github.com/matthewyjiang/rho/issues/3580)) ([c4faad7](https://github.com/matthewyjiang/rho/commit/c4faad7c96bc025222fe22b84d1b47fc25136bd6))
* **extensions:** show extensions by their declared name ([#3577](https://github.com/matthewyjiang/rho/issues/3577)) ([5c5923a](https://github.com/matthewyjiang/rho/commit/5c5923a9d50e00c01605f34277c5408afee07f69))
* keep caches, logs and plugin state in state ([#3563](https://github.com/matthewyjiang/rho/issues/3563)) ([148e443](https://github.com/matthewyjiang/rho/commit/148e44321fa1005d582fc24ab3f1d8b1e3076378))
* **protocol:** read only what was said from a session's history ([#3560](https://github.com/matthewyjiang/rho/issues/3560)) ([f6480c1](https://github.com/matthewyjiang/rho/commit/f6480c126bff81be6dcf542057431c03146854d9))
* **protocol:** speak 0.2 and name the older side of a link ([#3553](https://github.com/matthewyjiang/rho/issues/3553)) ([6eff021](https://github.com/matthewyjiang/rho/commit/6eff021f0c46ee631665094fb69f0e95d502546b))
* **providers:** share setup forms between first run and login ([#3524](https://github.com/matthewyjiang/rho/issues/3524)) ([9475bfa](https://github.com/matthewyjiang/rho/commit/9475bfa3f0089244cc0de143f16d0b30d6a01244))
* **sessions:** remove an added directory from a session ([#3590](https://github.com/matthewyjiang/rho/issues/3590)) ([670c85e](https://github.com/matthewyjiang/rho/commit/670c85e88025aa7760e9a3b4ee656fc0920ca941))


### Code Refactoring

* **protocol:** give each session message one type ([b3bf2ef](https://github.com/matthewyjiang/rho/commit/b3bf2ef5f03f9bb9c43f11b297f16b5a586ba04c))
* **protocol:** give each session message one type ([#3575](https://github.com/matthewyjiang/rho/issues/3575)) ([b3bf2ef](https://github.com/matthewyjiang/rho/commit/b3bf2ef5f03f9bb9c43f11b297f16b5a586ba04c))
* **protocol:** give the hello, status and pairing one type each ([#3578](https://github.com/matthewyjiang/rho/issues/3578)) ([96af050](https://github.com/matthewyjiang/rho/commit/96af050d1aac2633856cbfe05d7803025ed72625))
* **protocol:** give the remaining messages one type each ([#3606](https://github.com/matthewyjiang/rho/issues/3606)) ([51d4618](https://github.com/matthewyjiang/rho/commit/51d46185690b15117a44fe15a90f4a2420892301))

## [1.45.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.44.0...rho-protocol-v1.45.0) (2027-01-02)


### Features

* **extensions:** add and remove reviewed copies from the terminal ([4a6c7c2](https://github.com/matthewyjiang/rho/commit/4a6c7c272705b800fdb533236e0994b6bed63909))
* **extensions:** add and remove reviewed copies from the terminal ([#3509](https://github.com/matthewyjiang/rho/issues/3509)) ([4a6c7c2](https://github.com/matthewyjiang/rho/commit/4a6c7c272705b800fdb533236e0994b6bed63909))
* **extensions:** ask or stop before a shell command runs ([#3520](https://github.com/matthewyjiang/rho/issues/3520)) ([1fc1d13](https://github.com/matthewyjiang/rho/commit/1fc1d13d6052841af2cc1c9f41dffcf2b211b6a5))
* **extensions:** compare and update managed copies on request ([e9196b5](https://github.com/matthewyjiang/rho/commit/e9196b5f8c4fe11eff8833d7974dcf7abc161fd8))
* **extensions:** compare and update managed copies on request ([#3513](https://github.com/matthewyjiang/rho/issues/3513)) ([e9196b5](https://github.com/matthewyjiang/rho/commit/e9196b5f8c4fe11eff8833d7974dcf7abc161fd8))
* **extensions:** let an extension ask or stop before a shell command runs ([1fc1d13](https://github.com/matthewyjiang/rho/commit/1fc1d13d6052841af2cc1c9f41dffcf2b211b6a5))
* **sessions:** keep where a person puts any session, whatever its mark ([#3533](https://github.com/matthewyjiang/rho/issues/3533)) ([016101b](https://github.com/matthewyjiang/rho/commit/016101b084a22969b4e666812d62f59a3078edf3))
* **update:** switch between stable releases and the 4.0 beta ([#3546](https://github.com/matthewyjiang/rho/issues/3546)) ([ce3e632](https://github.com/matthewyjiang/rho/commit/ce3e63267b128ad72e96d225c85e1b96baf49788))


### Bug Fixes

* **mesh:** say which linked machine needs the update ([#3545](https://github.com/matthewyjiang/rho/issues/3545)) ([c7c91fa](https://github.com/matthewyjiang/rho/commit/c7c91faec8158fbdf7b0c490a94e62d316f85c2d))
* **runtime:** find newly installed agents without restarting ([8f28fbd](https://github.com/matthewyjiang/rho/commit/8f28fbddffc444727ed3a58ca8ae176d141a432e))
* **runtime:** find newly installed agents without restarting ([#3471](https://github.com/matthewyjiang/rho/issues/3471)) ([8f28fbd](https://github.com/matthewyjiang/rho/commit/8f28fbddffc444727ed3a58ca8ae176d141a432e))

## [1.44.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.43.0...rho-protocol-v1.44.0) (2027-01-01)


### Features

* **daemon:** background running shell commands for a staged steer ([#3463](https://github.com/matthewyjiang/rho/issues/3463)) ([d312a30](https://github.com/matthewyjiang/rho/commit/d312a30906aff98a1376503681637e114810afc2))
* **extensions:** edit preferences without changing the script or config.toml ([#3506](https://github.com/matthewyjiang/rho/issues/3506)) ([5190681](https://github.com/matthewyjiang/rho/commit/51906813e39834c63f49b4f74df3300de9542638))
* **extensions:** review and turn extensions on or off in chat ([#3502](https://github.com/matthewyjiang/rho/issues/3502)) ([f0a29c5](https://github.com/matthewyjiang/rho/commit/f0a29c518ee218c533065d5cae670affe458c72f))
* **runtime:** add Claude Code account status and guarded sign-out ([#3499](https://github.com/matthewyjiang/rho/issues/3499)) ([d2fee76](https://github.com/matthewyjiang/rho/commit/d2fee76b4d144ce21775437fe134f5c26a42d45c))
* **runtime:** save per-runtime model and option defaults ([#3491](https://github.com/matthewyjiang/rho/issues/3491)) ([9c8b5e2](https://github.com/matthewyjiang/rho/commit/9c8b5e2661ff6a58a05a1dc3c49e88fe43f0acb5))
* **sessions:** let agents mark inactive sessions they started as done ([#3472](https://github.com/matthewyjiang/rho/issues/3472)) ([5cfcd16](https://github.com/matthewyjiang/rho/commit/5cfcd16432c0f3b8a38594a93a079fb8d90babdc))


### Performance Improvements

* **sessions:** render older replay rows from indexed records ([#3508](https://github.com/matthewyjiang/rho/issues/3508)) ([a889852](https://github.com/matthewyjiang/rho/commit/a889852de362536dceb31ba28807960b83baf38a))

## [1.43.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.42.0...rho-protocol-v1.43.0) (2027-01-01)


### Features

* **limits:** let paired frontends read direct provider limits ([#3464](https://github.com/matthewyjiang/rho/issues/3464)) ([d73532f](https://github.com/matthewyjiang/rho/commit/d73532fd438e89775949bcc7b74463a5f55161ab))
* **mcp:** check whether a server key is stored without returning it ([#3453](https://github.com/matthewyjiang/rho/issues/3453)) ([846185f](https://github.com/matthewyjiang/rho/commit/846185f32a43e2f0d5f5f9c3a1761ec758bf9a70))
* **process:** give background commands names and show their last output line ([#3456](https://github.com/matthewyjiang/rho/issues/3456)) ([84fb09e](https://github.com/matthewyjiang/rho/commit/84fb09ec702cf597874124ed7dfb6a0e32ee5239))
* **protocol:** include prompt sources and offer full text in the session tree ([#3462](https://github.com/matthewyjiang/rho/issues/3462)) ([b93c04d](https://github.com/matthewyjiang/rho/commit/b93c04dabadcdc5af48991523d7fc6dc55865c5a))


### Bug Fixes

* **daemon:** restore missing surfaces when a client reconnects ([#3448](https://github.com/matthewyjiang/rho/issues/3448)) ([5a4cc2a](https://github.com/matthewyjiang/rho/commit/5a4cc2a3a5ebbd3f5fd4847805b3908a4154ad01))
* **permissions:** check Auto when it is the default for a new session ([#3449](https://github.com/matthewyjiang/rho/issues/3449)) ([81f11ab](https://github.com/matthewyjiang/rho/commit/81f11ab70f9ba9b4fe403a2a9865abd1fdff1773))

## [1.42.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.41.0...rho-protocol-v1.42.0) (2027-01-01)


### Features

* **daemon:** switch a lead to claude code while its workers keep running ([#3443](https://github.com/matthewyjiang/rho/issues/3443)) ([e857071](https://github.com/matthewyjiang/rho/commit/e857071cba3b2305324652747eb0b1156f043eb0))
* **daemon:** switch a session from claude code back to rho ([#3445](https://github.com/matthewyjiang/rho/issues/3445)) ([2868d2b](https://github.com/matthewyjiang/rho/commit/2868d2b105c3790ef8c4472823bd52d0c044dd4e))

## [1.41.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.40.0...rho-protocol-v1.41.0) (2026-12-31)


### Features

* **agents:** ask for subagent approvals in the parent session ([#3419](https://github.com/matthewyjiang/rho/issues/3419)) ([020499b](https://github.com/matthewyjiang/rho/commit/020499bea00990f1625c65beff9a55b5368f3967))

## [1.40.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.39.0...rho-protocol-v1.40.0) (2026-12-30)


### Features

* **bot:** react and reply in the private chat ([#3410](https://github.com/matthewyjiang/rho/issues/3410)) ([769fcd9](https://github.com/matthewyjiang/rho/commit/769fcd91996c68f297ea24669d825169c5be5798))
* **bot:** save custom looks and keep faces for older clients ([b9aaacb](https://github.com/matthewyjiang/rho/commit/b9aaacba9fa20948312613673be96fdc31af97ca))
* **bot:** update the Discord picture when saving a look ([290f145](https://github.com/matthewyjiang/rho/commit/290f145ef1fec48c2ad32d9060153fe55177eb33))
* **daemon:** keep safe file names on uploaded attachments ([#3361](https://github.com/matthewyjiang/rho/issues/3361)) ([047c0ac](https://github.com/matthewyjiang/rho/commit/047c0acf49b1e3b0faaa3117249da8b281b09889))
* **sessions:** list what a person sees at once with the first page ([#3401](https://github.com/matthewyjiang/rho/issues/3401)) ([74627e8](https://github.com/matthewyjiang/rho/commit/74627e880d97baf105bf029a2aa0caa9803acd39)), refs [#3090](https://github.com/matthewyjiang/rho/issues/3090)


### Bug Fixes

* **protocol:** end a worktree list whose client is gone ([#3341](https://github.com/matthewyjiang/rho/issues/3341)) ([3f32472](https://github.com/matthewyjiang/rho/commit/3f32472b7c6433b5d054f89680d758d057001185))

## [1.39.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.38.0...rho-protocol-v1.39.0) (2026-12-29)


### Features

* **daemon:** keep a shell running across device disconnects ([#3325](https://github.com/matthewyjiang/rho/issues/3325)) ([27074b2](https://github.com/matthewyjiang/rho/commit/27074b2da4e586ca0d0247cf54b62b2e7c4124d4))
* **protocol:** list only the worktrees named, so deleting one checks no other ([#3295](https://github.com/matthewyjiang/rho/issues/3295)) ([3d96c95](https://github.com/matthewyjiang/rho/commit/3d96c953964c5814952082ac77babdad42955b20))
* **protocol:** send answers as data, question and reply apart ([#3324](https://github.com/matthewyjiang/rho/issues/3324)) ([2659680](https://github.com/matthewyjiang/rho/commit/2659680a43bfd3e0c35b4559635e4f195118b535))
* **sessions:** keep steers in the queue until the turn read them ([#3291](https://github.com/matthewyjiang/rho/issues/3291)) ([fd3a8d4](https://github.com/matthewyjiang/rho/commit/fd3a8d4e92b1b3be1b81d4deb426b1013f003e77))


### Bug Fixes

* **bot:** don't mark a silent turn of your Rho chat as unread ([#3330](https://github.com/matthewyjiang/rho/issues/3330)) ([217d899](https://github.com/matthewyjiang/rho/commit/217d8998404143fc82f842507221195d10294ce6))
* **bot:** let the bot stay silent after its reminder in your Rho chat ([#3329](https://github.com/matthewyjiang/rho/issues/3329)) ([f0361ee](https://github.com/matthewyjiang/rho/commit/f0361ee2758f548430015f932c40102718792100))
* **daemon:** don't open sessions a stop refuses anyway ([#3323](https://github.com/matthewyjiang/rho/issues/3323)) ([630733a](https://github.com/matthewyjiang/rho/commit/630733a85383dd5ce5dad7cbd419daa4fe7d4a3e))


### Performance Improvements

* **sessions:** acknowledge prompts once the target saves them ([#3313](https://github.com/matthewyjiang/rho/issues/3313)) ([ff992b8](https://github.com/matthewyjiang/rho/commit/ff992b8f372b685d49500ccc9a9089e2646577b2))

## [1.38.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.37.0...rho-protocol-v1.38.0) (2026-12-28)


### Features

* **bot:** mark the owner's own Discord messages ([#3235](https://github.com/matthewyjiang/rho/issues/3235)) ([6a872b1](https://github.com/matthewyjiang/rho/commit/6a872b1250c05d24a400936cd66386ea7701aff7))
* **daemon:** report the service's state in the daemon's status ([#3256](https://github.com/matthewyjiang/rho/issues/3256)) ([ada843e](https://github.com/matthewyjiang/rho/commit/ada843e30b5c01cb97f8509f3ee2e88c129f95c2))
* **daemon:** say on a session's job whether the session is settled ([#3237](https://github.com/matthewyjiang/rho/issues/3237)) ([a863483](https://github.com/matthewyjiang/rho/commit/a863483cdfcdcf07b48f170eeb4e9cdee0c8bf26))
* **daemon:** tell those who follow the jobs that the session list changed ([#3236](https://github.com/matthewyjiang/rho/issues/3236)) ([2c8a625](https://github.com/matthewyjiang/rho/commit/2c8a6257880189178fbc9c59ca0a074ed1e94904))
* **protocol:** keep the person's order of pinned sessions and bots ([#3267](https://github.com/matthewyjiang/rho/issues/3267)) ([3ca0a0e](https://github.com/matthewyjiang/rho/commit/3ca0a0e6121214cda733787e416481c96f8b2e86))
* **protocol:** say what workflow results and answers are about ([#3266](https://github.com/matthewyjiang/rho/issues/3266)) ([624d904](https://github.com/matthewyjiang/rho/commit/624d904a5a3e66e0041282e2e0af9d0e599a83d4))


### Bug Fixes

* **bot:** let replies, files and other bots ask for work ([#3271](https://github.com/matthewyjiang/rho/issues/3271)) ([188986e](https://github.com/matthewyjiang/rho/commit/188986e8831207a8d4ceef950315708d1fc0aef7))
* **sessions:** show a session as done only once its work is over ([#3239](https://github.com/matthewyjiang/rho/issues/3239)) ([55cfca3](https://github.com/matthewyjiang/rho/commit/55cfca3eac962e65b3a00565b31a139fceaeb4a4))


### Performance Improvements

* **sessions:** list only the jobs of the sessions asked for ([#3241](https://github.com/matthewyjiang/rho/issues/3241)) ([e268fee](https://github.com/matthewyjiang/rho/commit/e268feee113b9a2f44a062f4ec7721516596d5d1))

## [1.37.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.36.0...rho-protocol-v1.37.0) (2026-12-27)


### Features

* **bot:** choose the mode work from a channel runs in ([#3192](https://github.com/matthewyjiang/rho/issues/3192)) ([45cff5a](https://github.com/matthewyjiang/rho/commit/45cff5aeda4ac382253adf8f6dd50cfaee0cd09a))
* **bot:** let the bot run commands in a channel, in a sandbox ([#3178](https://github.com/matthewyjiang/rho/issues/3178)) ([21930a7](https://github.com/matthewyjiang/rho/commit/21930a719584c9d0bc11efd73e71ae27bddb083a))
* **bot:** let the owner give the bot web access in a channel ([#3174](https://github.com/matthewyjiang/rho/issues/3174)) ([2ae1f58](https://github.com/matthewyjiang/rho/commit/2ae1f58da07ca659d9616b7df70ccc229cae80d3))
* **bot:** let the owner turn off approval for posts to a channel ([#3166](https://github.com/matthewyjiang/rho/issues/3166)) ([507bf37](https://github.com/matthewyjiang/rho/commit/507bf373b86e1583f282ebfe9dfb89973c2f4e68))
* **daemon:** keep and run messages sent while a session is busy ([#2892](https://github.com/matthewyjiang/rho/issues/2892)) ([c2b2277](https://github.com/matthewyjiang/rho/commit/c2b2277acea9ef3b85be9520501bef8a44e0c258))
* **protocol:** list a pull request's artifacts ([#3205](https://github.com/matthewyjiang/rho/issues/3205)) ([056c931](https://github.com/matthewyjiang/rho/commit/056c931632b56c1c0e4190db051674a8e4fd642a))
* **protocol:** read a pull request that no session has linked ([#3218](https://github.com/matthewyjiang/rho/issues/3218)) ([41ce60f](https://github.com/matthewyjiang/rho/commit/41ce60f5c9a291bcbae6b8439594ee9de5be45e7))


### Bug Fixes

* **daemon:** keep your sign-in when a restart interrupts its renewal ([#3193](https://github.com/matthewyjiang/rho/issues/3193)) ([fad47ff](https://github.com/matthewyjiang/rho/commit/fad47ff894df7e988cddb54ad77f05faa3544df0))
* **daemon:** list a reopened subagent's session under its parent ([#2930](https://github.com/matthewyjiang/rho/issues/2930)) ([9e47e10](https://github.com/matthewyjiang/rho/commit/9e47e10d39a7c0920b02ba3ea8d71c4e43be5fbb))

## [1.36.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.35.0...rho-protocol-v1.36.0) (2026-12-26)


### Features

* **bot:** keep Discord writers’ pictures with their messages ([#3094](https://github.com/matthewyjiang/rho/issues/3094)) ([36c8290](https://github.com/matthewyjiang/rho/commit/36c8290021eb87da61167674bda7db71745083c2))
* **bot:** route channel work to a project or designated local lead ([#3108](https://github.com/matthewyjiang/rho/issues/3108)) ([5f3d623](https://github.com/matthewyjiang/rho/commit/5f3d6233db75d75b35c553017e07d6a117b16c42))
* **bot:** select and manage multiple bots by stable ID ([#3116](https://github.com/matthewyjiang/rho/issues/3116)) ([702f8a5](https://github.com/matthewyjiang/rho/commit/702f8a5e3f3fc9c1f996196c768b5bb8b4d0c240))
* **forge:** track and review GitLab.com merge requests with glab ([#3075](https://github.com/matthewyjiang/rho/issues/3075)) ([b604e3c](https://github.com/matthewyjiang/rho/commit/b604e3c02906eac1ace5ac3dc6e13481b2da0bea))
* **hooks:** run a hook when something keeps a trigger from running ([#3048](https://github.com/matthewyjiang/rho/issues/3048)) ([3ca261d](https://github.com/matthewyjiang/rho/commit/3ca261df1f843f2d10ae67c24d019e3d93791106))
* **mcp:** mark which tools only read ([#3111](https://github.com/matthewyjiang/rho/issues/3111)) ([ae8188c](https://github.com/matthewyjiang/rho/commit/ae8188c7ec19cc6221f4170f232a98b40db45703))
* **mesh:** follow jobs of sessions started on linked machines ([#3124](https://github.com/matthewyjiang/rho/issues/3124)) ([e4de4b3](https://github.com/matthewyjiang/rho/commit/e4de4b3efad80fff8aa36b32c811d11864b6a712))
* **triggers:** choose an agent and permission mode for new sessions ([#3112](https://github.com/matthewyjiang/rho/issues/3112)) ([f052808](https://github.com/matthewyjiang/rho/commit/f0528084218287c92dd515a69d5880656c67935e))
* **triggers:** deliver a prompt once at a timestamp or on first news ([#3133](https://github.com/matthewyjiang/rho/issues/3133)) ([3b171f6](https://github.com/matthewyjiang/rho/commit/3b171f67c13133643a416f9228ae8ba467db571c))
* **triggers:** hold an agent's trigger to the permission mode its session was in ([#3102](https://github.com/matthewyjiang/rho/issues/3102)) ([86b5a64](https://github.com/matthewyjiang/rho/commit/86b5a64b0c912cb77d256e6e931a2662190ca288))


### Bug Fixes

* **hooks:** allow one repair at a time and report missing hooks on observe ([#3104](https://github.com/matthewyjiang/rho/issues/3104)) ([2a52ef8](https://github.com/matthewyjiang/rho/commit/2a52ef89001891ef6198811619c8da373afb381a))
* **sessions:** hold steers and joined prompts to the sender's permission mode ([#3079](https://github.com/matthewyjiang/rho/issues/3079)) ([9fc86a0](https://github.com/matthewyjiang/rho/commit/9fc86a0560d86f3c2d118bfbb0a2ea234249597a))


### Performance Improvements

* **daemon:** let a client count the time of running turns itself ([#3073](https://github.com/matthewyjiang/rho/issues/3073)) ([c534fd2](https://github.com/matthewyjiang/rho/commit/c534fd2bc85819d0252c1a2877a1ee0ee060b7d5))

## [1.35.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.34.0...rho-protocol-v1.35.0) (2026-12-25)


### Features

* **daemon:** download the guest page's pack for a frontend ([#2951](https://github.com/matthewyjiang/rho/issues/2951)) ([2898e6d](https://github.com/matthewyjiang/rho/commit/2898e6d0c823519db555a824464ae43250fcfb29))
* **daemon:** say when something on a session's surfaces waits for the person ([#2828](https://github.com/matthewyjiang/rho/issues/2828)) ([3014cf4](https://github.com/matthewyjiang/rho/commit/3014cf4860d52567919ac9ded64931b1f9a598c3))
* **daemon:** serve MCP on the network itself ([#2950](https://github.com/matthewyjiang/rho/issues/2950)) ([1a1d077](https://github.com/matthewyjiang/rho/commit/1a1d0778d8fe3822e8f913da4262a79447e00f4d))
* **machines:** say what a restore allows and check what the person saw ([#2997](https://github.com/matthewyjiang/rho/issues/2997)) ([90ac7ae](https://github.com/matthewyjiang/rho/commit/90ac7aed4b6857799dac1cb1883ed4af11cf2780))
* **protocol:** read what a pull request changes ([#2940](https://github.com/matthewyjiang/rho/issues/2940)) ([dec4ea7](https://github.com/matthewyjiang/rho/commit/dec4ea7f745a6baa44646e3a6b034da6d7866abe))
* **protocol:** say which side a review thread's line is on ([#3014](https://github.com/matthewyjiang/rho/issues/3014)) ([a42b2cd](https://github.com/matthewyjiang/rho/commit/a42b2cd2369e308beeac029e9740e43c07e4b9f9))
* **sessions:** search linked machines ([#2996](https://github.com/matthewyjiang/rho/issues/2996)) ([711e659](https://github.com/matthewyjiang/rho/commit/711e6593c1fa0b2a1d9c93c3ab2968b96c92ae75))
* **triggers:** count a trigger added from a session's shell as its agent's ([#2979](https://github.com/matthewyjiang/rho/issues/2979)) ([7256b51](https://github.com/matthewyjiang/rho/commit/7256b515ee93af613893dff15d1978e4036193b9))
* **triggers:** keep failed runs in view and retry sessions that don't open ([#3036](https://github.com/matthewyjiang/rho/issues/3036)) ([47eff95](https://github.com/matthewyjiang/rho/commit/47eff9582ca8fd8cee53b2fa54cb9d8ad0ba791f))
* **triggers:** keep rho's words and the agent's apart in a trigger's approval ([#3042](https://github.com/matthewyjiang/rho/issues/3042)) ([5063d1f](https://github.com/matthewyjiang/rho/commit/5063d1ffc7bf2487b1c34439ed1b27e2d63fda20))
* **triggers:** let a person set a trigger's daily limit ([#2988](https://github.com/matthewyjiang/rho/issues/2988)) ([6471b1c](https://github.com/matthewyjiang/rho/commit/6471b1c4d1920ba945fe67d8fe8c6d39e480d83f))
* **triggers:** say what a trigger does when it asks for approval ([#3009](https://github.com/matthewyjiang/rho/issues/3009)) ([9075152](https://github.com/matthewyjiang/rho/commit/9075152f89fbbda1818b551d2cf6d9999c56d7c0))
* **tui:** show a session's token counts and cache hit rate in /info ([#2949](https://github.com/matthewyjiang/rho/issues/2949)) ([c298bdc](https://github.com/matthewyjiang/rho/commit/c298bdcec5ce7ae17cba78ab8cd13336b13667c1))
* **worktree:** give a session in a folder of repositories a worktree of each named ([#2831](https://github.com/matthewyjiang/rho/issues/2831)) ([9963238](https://github.com/matthewyjiang/rho/commit/9963238c78b7a021bdf69e3b57971a7e5b97a14b))
* **worktree:** treat a session's folder of worktrees like the folder it came from ([#3018](https://github.com/matthewyjiang/rho/issues/3018)) ([3d3ae7c](https://github.com/matthewyjiang/rho/commit/3d3ae7cb5472f81a6091f62529df3be9c13d474b))


### Bug Fixes

* **daemon:** forget a session's job when the session is deleted ([#2896](https://github.com/matthewyjiang/rho/issues/2896)) ([8a46fef](https://github.com/matthewyjiang/rho/commit/8a46fef349ad2a566b0c6d1b00665bd6dc9e92aa))
* **daemon:** have an update wait for sessions being opened ([#3032](https://github.com/matthewyjiang/rho/issues/3032)) ([a737f41](https://github.com/matthewyjiang/rho/commit/a737f418160b301ef4dceef4042944571c1829a5))
* **daemon:** limit how much waits for a client that doesn't read ([#2942](https://github.com/matthewyjiang/rho/issues/2942)) ([9ca360c](https://github.com/matthewyjiang/rho/commit/9ca360c8df65b881a9c5ab36fcec39719af8376e))
* **git:** list a bare repository's worktrees in place of the repository ([#3010](https://github.com/matthewyjiang/rho/issues/3010)) ([d5ec6ec](https://github.com/matthewyjiang/rho/commit/d5ec6ec2449bfb095ed4f24a88c2ebdfdb1f45b8))
* **hooks:** skip only the wrong entry of a hooks file and tell the person ([#3022](https://github.com/matthewyjiang/rho/issues/3022)) ([5026d58](https://github.com/matthewyjiang/rho/commit/5026d58625c28175c1233edce1c58fcde6eb742b))
* **mesh:** show a stopped machine as stopped though it was still connecting ([#2998](https://github.com/matthewyjiang/rho/issues/2998)) ([e440341](https://github.com/matthewyjiang/rho/commit/e440341d20eaef5801814a0b3d491331a7297393))
* **pull-requests:** don't take a git that didn't answer for no repository ([#2975](https://github.com/matthewyjiang/rho/issues/2975)) ([5bdfc61](https://github.com/matthewyjiang/rho/commit/5bdfc6124fbedfd6d9641ee286e39475ab9735ad))

## [1.34.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.33.0...rho-protocol-v1.34.0) (2026-12-25)


### Features

* **agents:** compact quiet leads before their prompt cache runs out ([#2908](https://github.com/matthewyjiang/rho/issues/2908)) ([54f648b](https://github.com/matthewyjiang/rho/commit/54f648b9f4cf176241ad2f0e5d545b63b6cdd174))
* **compaction:** choose when to compact from the model's context window ([#2918](https://github.com/matthewyjiang/rho/issues/2918)) ([14b7324](https://github.com/matthewyjiang/rho/commit/14b7324188d837290f8c01d2259b9b254230e04f))
* **daemon:** listen on the network itself, from a private record ([#2893](https://github.com/matthewyjiang/rho/issues/2893)) ([2005fa5](https://github.com/matthewyjiang/rho/commit/2005fa5592a0aa86e2e6f266f283650ca38ddab0))
* **daemon:** name every session job's agent, engine and title ([#2816](https://github.com/matthewyjiang/rho/issues/2816)) ([b37b710](https://github.com/matthewyjiang/rho/commit/b37b7105fb9237f5b2f737ccd5754a2b37050e0c))
* **daemon:** suggest the next message ([#2916](https://github.com/matthewyjiang/rho/issues/2916)) ([a667257](https://github.com/matthewyjiang/rho/commit/a667257728d37906dd15780085548c2f9d6d855c))
* **worktree:** clean up, delete and bring back a folder of worktrees as one ([#2861](https://github.com/matthewyjiang/rho/issues/2861)) ([f47f106](https://github.com/matthewyjiang/rho/commit/f47f106d0c647a6792abbf34b15655d8a7150b90))


### Bug Fixes

* **daemon:** reopen a session another session prompts with the setup it had ([#2914](https://github.com/matthewyjiang/rho/issues/2914)) ([ffa77fd](https://github.com/matthewyjiang/rho/commit/ffa77fd38e6aaca3736d0a48311f6f6de214fbc0))
* **daemon:** stop waiting minutes for a slow read at a restart ([#2806](https://github.com/matthewyjiang/rho/issues/2806)) ([54f97d0](https://github.com/matthewyjiang/rho/commit/54f97d0478fe15fa13b825658986cfb9ed5f8774))
* **pull-requests:** name the repositories the daemon knows when a folder's search is cut short ([#2933](https://github.com/matthewyjiang/rho/issues/2933)) ([75142e4](https://github.com/matthewyjiang/rho/commit/75142e435c87dccca43cf9bef3e99d2db5f4e477))

## [1.33.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.32.0...rho-protocol-v1.33.0) (2026-12-24)


### Features

* **daemon:** tell how each saved turn ended after a reopen ([#2867](https://github.com/matthewyjiang/rho/issues/2867)) ([7d2767b](https://github.com/matthewyjiang/rho/commit/7d2767b6a459020847fa63afacd20f8747dbd3ee))
* **forge:** let adapters find a checkout's pull request by its commit ([#2788](https://github.com/matthewyjiang/rho/issues/2788)) ([c857ec2](https://github.com/matthewyjiang/rho/commit/c857ec207972cf19ac44b59e186957dcc125c910))
* **forge:** let one pull request span several repositories ([#2785](https://github.com/matthewyjiang/rho/issues/2785)) ([1b52edb](https://github.com/matthewyjiang/rho/commit/1b52edb08877c2d3560589a8703a49f64c3f6d00))
* **hooks:** let a Rho setting decide whether projects' hooks run ([#2872](https://github.com/matthewyjiang/rho/issues/2872)) ([1454e3f](https://github.com/matthewyjiang/rho/commit/1454e3f1b85238bf23ba491773f0ae095b0f69c4))
* **mesh:** pass shared settings on between linked machines ([#2744](https://github.com/matthewyjiang/rho/issues/2744)) ([4ff277c](https://github.com/matthewyjiang/rho/commit/4ff277cea2309a8810ba2a3146b25575ac9b2f10))
* **pull-requests:** follow the repositories a session folder holds ([#2783](https://github.com/matthewyjiang/rho/issues/2783)) ([4661e76](https://github.com/matthewyjiang/rho/commit/4661e767b1769565fb687aca4b3ca1e322d28cb4))
* **sessions:** apply child settings to the next start across the session tree ([#2727](https://github.com/matthewyjiang/rho/issues/2727)) ([8e7d924](https://github.com/matthewyjiang/rho/commit/8e7d924c961b1ae174fa64b854efc0fa655d5dd8))
* **settings:** preserve local edits when sharing settings across machines ([#2743](https://github.com/matthewyjiang/rho/issues/2743)) ([6ebe532](https://github.com/matthewyjiang/rho/commit/6ebe532aab11b805a74fff91beb37aa4e5f8d36a))
* **triggers:** run a prompt on a schedule or when a check prints something new ([#2846](https://github.com/matthewyjiang/rho/issues/2846)) ([be8ccce](https://github.com/matthewyjiang/rho/commit/be8cccefa90979c2512a6851cab5665743d2e496))


### Bug Fixes

* **config:** use a one-minute prompt cache lifetime for the ChatGPT sign-in ([#2839](https://github.com/matthewyjiang/rho/issues/2839)) ([55427e2](https://github.com/matthewyjiang/rho/commit/55427e243333f8771c03324e195a5c160f3d79fe))
* **daemon:** find the user's systemd manager when its variables are empty or unset ([#2829](https://github.com/matthewyjiang/rho/issues/2829)) ([2c20ddc](https://github.com/matthewyjiang/rho/commit/2c20ddc5f1b1d589dd1c2a22cb2bcea97b538f6e))
* **daemon:** tell clients how long a retry really waits ([#2838](https://github.com/matthewyjiang/rho/issues/2838)) ([853f1de](https://github.com/matthewyjiang/rho/commit/853f1de22f3b531584a50bdd7f744694ecc33f1d))
* **forge:** keep a hanging adapter from holding up the pull request list ([#2858](https://github.com/matthewyjiang/rho/issues/2858)) ([c4be72a](https://github.com/matthewyjiang/rho/commit/c4be72a6acdc71bf02d0593b51822562555f98c7))
* **machines:** name machines whose rho can't sync, and don't wait for them ([#2886](https://github.com/matthewyjiang/rho/issues/2886)) ([46748bd](https://github.com/matthewyjiang/rho/commit/46748bd6bf99124463c51087635581e87805dcf3))
* **sdk:** keep a steer the model took when its response fails ([#2837](https://github.com/matthewyjiang/rho/issues/2837)) ([50da5c5](https://github.com/matthewyjiang/rho/commit/50da5c50d6a5d260d06daeec3eca399d4abcf53b))
* **tui:** keep unsent text when the drafts file fails for a moment ([#2863](https://github.com/matthewyjiang/rho/issues/2863)) ([464241e](https://github.com/matthewyjiang/rho/commit/464241e23445a95c8d3fae88eb14cc43935263a7))

## [1.32.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.31.0...rho-protocol-v1.32.0) (2026-12-24)


### Features

* **agents:** run Kiro as a preview runtime ([#2641](https://github.com/matthewyjiang/rho/issues/2641)) ([d6285f7](https://github.com/matthewyjiang/rho/commit/d6285f704ec7ceb2c30b1cec997b932ce33b7a4e))
* **daemon:** list a session's turns while it works ([#2706](https://github.com/matthewyjiang/rho/issues/2706)) ([88c68db](https://github.com/matthewyjiang/rho/commit/88c68dba57e9eacef052f9d4d0db7730fb534132))
* **daemon:** list the turns of a session that is not loaded ([#2800](https://github.com/matthewyjiang/rho/issues/2800)) ([71c2f22](https://github.com/matthewyjiang/rho/commit/71c2f221efb0f47b0fa527a21fcc23e5a4f4f437))
* **daemon:** say in the pull request list what conflicts and what is ready to merge ([#2807](https://github.com/matthewyjiang/rho/issues/2807)) ([5d56f55](https://github.com/matthewyjiang/rho/commit/5d56f5518ed162f3ed829ee07df3dd20f9b834c7))
* **mesh:** let a machine vouch for an app on its own socket ([#2708](https://github.com/matthewyjiang/rho/issues/2708)) ([d1a1811](https://github.com/matthewyjiang/rho/commit/d1a1811492a41677d116cf264185b29f2cb60269))
* **protocol:** write a file's text on the daemon's machine ([#2705](https://github.com/matthewyjiang/rho/issues/2705)) ([b21fe29](https://github.com/matthewyjiang/rho/commit/b21fe2929690747cfe0878694449757acd3d1ce7))


### Bug Fixes

* **codemode:** keep scripts running past a failed call and keep their images ([#2736](https://github.com/matthewyjiang/rho/issues/2736)) ([6d7a587](https://github.com/matthewyjiang/rho/commit/6d7a5874296176a89da74f612f70b802d3374fbd))
* **daemon:** leave auto out of rho's listed modes without a classifier ([#2747](https://github.com/matthewyjiang/rho/issues/2747)) ([1e0bbc0](https://github.com/matthewyjiang/rho/commit/1e0bbc00ed7c6c50b7704e1d5983a09f22f2305d))


### Performance Improvements

* **browser:** merge wheel events so fast scrolling keeps up ([#2768](https://github.com/matthewyjiang/rho/issues/2768)) ([a96ef4b](https://github.com/matthewyjiang/rho/commit/a96ef4bdcbd06cb15213698976eaa15a594493b5))

## [1.31.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.30.0...rho-protocol-v1.31.0) (2026-12-23)


### Features

* **daemon:** list skills and manage the user's own from a frontend ([#2686](https://github.com/matthewyjiang/rho/issues/2686)) ([bda41e4](https://github.com/matthewyjiang/rho/commit/bda41e417b78c6de10ec5b90b2c345ae51d42201))
* **daemon:** list, edit and delete per-model prompts from a frontend ([#2685](https://github.com/matthewyjiang/rho/issues/2685)) ([e2352fd](https://github.com/matthewyjiang/rho/commit/e2352fdfc55349189bb095344d45a7bed77c6dcd))
* **forge:** let adapters offer custom actions and resolve their own links ([#2691](https://github.com/matthewyjiang/rho/issues/2691)) ([86e868c](https://github.com/matthewyjiang/rho/commit/86e868c32d930f7e3f16bb682608a5cbd305df75))
* **worktrees:** delete kept worktrees after showing what each loses ([#2676](https://github.com/matthewyjiang/rho/issues/2676)) ([f47b0e5](https://github.com/matthewyjiang/rho/commit/f47b0e5b05e04d2abee4d6fe8d9142c6f1b6dbaf))


### Bug Fixes

* **daemon:** open sessions on other runtimes on the model their client names ([#2678](https://github.com/matthewyjiang/rho/issues/2678)) ([fc8454e](https://github.com/matthewyjiang/rho/commit/fc8454e20f12b5e467a50b43c93457a3ad394753))
* **forge:** link only pull requests, and let no hanging adapter block a session ([#2704](https://github.com/matthewyjiang/rho/issues/2704)) ([86d025a](https://github.com/matthewyjiang/rho/commit/86d025a0581b5686a3f0ee6ef7f31aa813785e46))
* **worktrees:** keep a worktree from a prune unless nothing in it is lost ([#2703](https://github.com/matthewyjiang/rho/issues/2703)) ([789330a](https://github.com/matthewyjiang/rho/commit/789330a88d564fcbbf300c1658a004c03cdc2fe1))

## [1.30.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.29.0...rho-protocol-v1.30.0) (2026-12-23)


### Features

* **daemon:** say when Claude Code or Antigravity is signed out ([#2671](https://github.com/matthewyjiang/rho/issues/2671)) ([103dad7](https://github.com/matthewyjiang/rho/commit/103dad7b23a50223dc3ca07f3e635a07cb898c85))
* **daemon:** sign Claude Code and Antigravity in for a client ([#2672](https://github.com/matthewyjiang/rho/issues/2672)) ([c898028](https://github.com/matthewyjiang/rho/commit/c898028a95e60a74f698fd43ffbe24fadc681b26))
* **sessions:** let rho's agents on Claude Code report, ask and lead ([#2642](https://github.com/matthewyjiang/rho/issues/2642)) ([d3971b4](https://github.com/matthewyjiang/rho/commit/d3971b4b5e2bf5333df1f55d49e1342d168eb67e))
* **sessions:** run rho's agents, such as lead, on Claude Code ([#2631](https://github.com/matthewyjiang/rho/issues/2631)) ([1ae95bd](https://github.com/matthewyjiang/rho/commit/1ae95bd5a7824a956c10f7a2c399894142a2027b))
* **sessions:** switch on rho's agents on Claude Code ([#2645](https://github.com/matthewyjiang/rho/issues/2645)) ([bd72f86](https://github.com/matthewyjiang/rho/commit/bd72f864ebba272656ab51f68ec481772a44be79))


### Bug Fixes

* **daemon:** keep request handlers off the dispatcher's stack ([#2644](https://github.com/matthewyjiang/rho/issues/2644)) ([ad29551](https://github.com/matthewyjiang/rho/commit/ad29551d51cfb1e546168fff41d5ecaf275a4347))
* **protocol:** require `answer` to change plugins ([#2673](https://github.com/matthewyjiang/rho/issues/2673)) ([c58b18d](https://github.com/matthewyjiang/rho/commit/c58b18de0aa33f2cad8dd823cad3d67413705d76))

## [1.29.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.28.0...rho-protocol-v1.29.0) (2026-12-22)


### Features

* **agents:** raise the concurrent agent cap to 512 and let it be turned off ([#2635](https://github.com/matthewyjiang/rho/issues/2635)) ([6df99ab](https://github.com/matthewyjiang/rho/commit/6df99ab59afe6ab3db9f974c181be9528c41b33d))
* **daemon:** act on a pull request by its id alone, on GitHub Enterprise too ([#2627](https://github.com/matthewyjiang/rho/issues/2627)) ([8d28de6](https://github.com/matthewyjiang/rho/commit/8d28de6ebc46898339a84e149083d0a289cde327))
* **daemon:** connect any source control forge with a small adapter program ([#2638](https://github.com/matthewyjiang/rho/issues/2638)) ([c85b92b](https://github.com/matthewyjiang/rho/commit/c85b92bc0e95fa8e4d80781e93c54a7bbabfeb8b))
* **daemon:** read and edit global instructions and prompt templates from a frontend ([#2640](https://github.com/matthewyjiang/rho/issues/2640)) ([8e6e1be](https://github.com/matthewyjiang/rho/commit/8e6e1be0e6c06fd39162e68510f64878b49248d4))

## [1.28.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.27.0...rho-protocol-v1.28.0) (2026-12-22)


### Features

* **acp:** reopen sessions with session/load ([#2628](https://github.com/matthewyjiang/rho/issues/2628)) ([73bb755](https://github.com/matthewyjiang/rho/commit/73bb755870a8563e17964578eab5b836a4d26192))
* **daemon:** answer each folder of rho/git/repos separately ([#2623](https://github.com/matthewyjiang/rho/issues/2623)) ([27488dd](https://github.com/matthewyjiang/rho/commit/27488dde25b6ce25be8840661e9a2956c1aeef17))
* **daemon:** install Claude Code's adapter for a frontend ([#2610](https://github.com/matthewyjiang/rho/issues/2610)) ([69dc503](https://github.com/matthewyjiang/rho/commit/69dc503c39301a3fe911cfac11083179549d7bd8))
* **daemon:** say who prompted each session's turn ([#2626](https://github.com/matthewyjiang/rho/issues/2626)) ([fa2a1d6](https://github.com/matthewyjiang/rho/commit/fa2a1d660642a69326d95bf3a0e3bd19857b4d09))
* **sync:** copy an MCP server's stored secrets with it ([#2613](https://github.com/matthewyjiang/rho/issues/2613)) ([89e04d1](https://github.com/matthewyjiang/rho/commit/89e04d1e938704df16a6f604bd0bf65437a06f8e))

## [1.27.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.26.0...rho-protocol-v1.27.0) (2026-12-21)


### Features

* **daemon:** keep guest links alive after the owner disconnects ([#2607](https://github.com/matthewyjiang/rho/issues/2607)) ([b5ba0b5](https://github.com/matthewyjiang/rho/commit/b5ba0b5b57ec869b8a882f7dcdf44408f39a71bd))

## [1.26.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.25.0...rho-protocol-v1.26.0) (2026-12-19)


### Features

* **limits:** expose local CLIProxyAPI window weights for plan estimates ([#2585](https://github.com/matthewyjiang/rho/issues/2585)) ([9ab9fa1](https://github.com/matthewyjiang/rho/commit/9ab9fa1c72d9d17ba872a332c87ee3aa0ebab73f))

## [1.25.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.24.0...rho-protocol-v1.25.0) (2026-12-18)


### Features

* **daemon:** download saved session transcripts ([#2580](https://github.com/matthewyjiang/rho/issues/2580)) ([70d7906](https://github.com/matthewyjiang/rho/commit/70d7906facdd30fcacca64f136d7dffa7530ab86))

## [1.24.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.23.0...rho-protocol-v1.24.0) (2026-12-17)


### Features

* **daemon:** let direct frontends read aggregate usage history ([#2571](https://github.com/matthewyjiang/rho/issues/2571)) ([e21e482](https://github.com/matthewyjiang/rho/commit/e21e482513f34a9f41cb1a817f23b299d7dc8050))

## [1.23.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.22.0...rho-protocol-v1.23.0) (2026-12-14)


### Features

* **daemon:** let frontends configure CLIProxyAPI inference on the selected machine ([#2562](https://github.com/matthewyjiang/rho/issues/2562)) ([232ece3](https://github.com/matthewyjiang/rho/commit/232ece371bd8b73f2811db4e70810db6f066f736))
* **limits:** validate CLIProxyAPI monitoring before enabling it ([#2565](https://github.com/matthewyjiang/rho/issues/2565)) ([c436d8f](https://github.com/matthewyjiang/rho/commit/c436d8fa520c679277d9a68b58e76558bc7dc88f))

## [1.22.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.21.0...rho-protocol-v1.22.0) (2026-12-13)


### Features

* **daemon:** send session attachments over existing frontend connections ([#2554](https://github.com/matthewyjiang/rho/issues/2554)) ([c0f7562](https://github.com/matthewyjiang/rho/commit/c0f75625bff0748dc90e566d342fb7e070bc6136))
* **limits:** share monitored CLIProxyAPI quota with paired model users ([#2553](https://github.com/matthewyjiang/rho/issues/2553)) ([799991e](https://github.com/matthewyjiang/rho/commit/799991ec81e1cf2e51cbda35e9753bdd25a834c0))
* **protocol:** read provider limits through the daemon ([#2542](https://github.com/matthewyjiang/rho/issues/2542)) ([d52fd56](https://github.com/matthewyjiang/rho/commit/d52fd564a7ff3031ad8914267b0dd5f0a85a490a))
* **protocol:** stream attachment batches to a session ([#2534](https://github.com/matthewyjiang/rho/issues/2534)) ([5980282](https://github.com/matthewyjiang/rho/commit/5980282e4eebfdaa540235e07b602cae2a4cc213))
* **sessions:** keep delayed steers on the intended turn ([#2521](https://github.com/matthewyjiang/rho/issues/2521)) ([407d231](https://github.com/matthewyjiang/rho/commit/407d231ed2279e48bbb1dbba8f466ce4879f8e25))


### Bug Fixes

* **daemon:** keep nested rho commands on the session's daemon ([#2528](https://github.com/matthewyjiang/rho/issues/2528)) ([6278e95](https://github.com/matthewyjiang/rho/commit/6278e959c0ae82b2eb5eadda726cb8bd8c54189b))
* **protocol:** abort unfinished uploads on invalid request ids ([#2549](https://github.com/matthewyjiang/rho/issues/2549)) ([b62dae3](https://github.com/matthewyjiang/rho/commit/b62dae356f304678dd29003c348958d8219b7b47))
* **protocol:** gate upload work across connections and preserve budget errors ([#2536](https://github.com/matthewyjiang/rho/issues/2536)) ([e5e4fb4](https://github.com/matthewyjiang/rho/commit/e5e4fb49593bfdbf19447c3776d1b7df986f78cb))

## [1.21.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.20.0...rho-protocol-v1.21.0) (2026-12-12)


### Features

* **protocol:** show when Devin needs a sign-in in the runtime list ([#2513](https://github.com/matthewyjiang/rho/issues/2513)) ([84e172a](https://github.com/matthewyjiang/rho/commit/84e172aaba720e2e1cc20e62d086ad77326868d3))
* **session:** offer persistent reasoning for long GPT-6.3 Astra turns ([#2519](https://github.com/matthewyjiang/rho/issues/2519)) ([3f2ee38](https://github.com/matthewyjiang/rho/commit/3f2ee389b68d822f50fd60ff6372bf34f770fdb3))

## [1.20.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.19.0...rho-protocol-v1.20.0) (2026-12-11)


### Features

* **daemon:** make a resent steer apply once ([#2507](https://github.com/matthewyjiang/rho/issues/2507)) ([5b0942e](https://github.com/matthewyjiang/rho/commit/5b0942e563e89820df6db2a2e9011078da7a5c96))
* **protocol:** add check_push_token beside check_push_key ([#2508](https://github.com/matthewyjiang/rho/issues/2508)) ([55ca176](https://github.com/matthewyjiang/rho/commit/55ca17695e2c8d094a4d5ad848aa1c4d2fa0b31a))
* **protocol:** check a push's fingerprint when answering from the lock screen ([#2505](https://github.com/matthewyjiang/rho/issues/2505)) ([993f878](https://github.com/matthewyjiang/rho/commit/993f878ece3927ad35023c30b233dd769f72fb97))
* **protocol:** list the permission modes each runtime takes ([#2509](https://github.com/matthewyjiang/rho/issues/2509)) ([35b40be](https://github.com/matthewyjiang/rho/commit/35b40beedec24cb16e4f3f26fc7985655ddf3f9b))

## [1.19.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.18.0...rho-protocol-v1.19.0) (2026-12-11)


### Features

* **daemon:** let a linked machine vouch for a device, so it pairs once for all ([#2474](https://github.com/matthewyjiang/rho/issues/2474)) ([9b911ae](https://github.com/matthewyjiang/rho/commit/9b911aef5d44bdb5340cc9d349b93276c6361904))
* **daemon:** link a new machine with all of them ([#2485](https://github.com/matthewyjiang/rho/issues/2485)) ([00d828b](https://github.com/matthewyjiang/rho/commit/00d828b802cef0f07255f96675339a1cc31d81e9))
* **daemon:** revoke a device everywhere ([#2489](https://github.com/matthewyjiang/rho/issues/2489)) ([2b20d59](https://github.com/matthewyjiang/rho/commit/2b20d5939c467f34b3c469c4aef054cc27400e6a))
* **mcp:** sign MCP servers in with OAuth from a client ([#2491](https://github.com/matthewyjiang/rho/issues/2491)) ([41c8745](https://github.com/matthewyjiang/rho/commit/41c87458391b9611510df98152e40789e10548f5))
* **protocol:** list only the runtime options a person chooses ([#2483](https://github.com/matthewyjiang/rho/issues/2483)) ([3e0ba5e](https://github.com/matthewyjiang/rho/commit/3e0ba5e3e3e05e17a08db06c18a15ccc14b4a179))
* **protocol:** open a session in the permission mode its new asks for ([#2492](https://github.com/matthewyjiang/rho/issues/2492)) ([a1fb21d](https://github.com/matthewyjiang/rho/commit/a1fb21de15429a31f2358bec9116b63c6726a312))
* **tui:** pick up prompt templates added while rho runs ([#2488](https://github.com/matthewyjiang/rho/issues/2488)) ([9b84bd5](https://github.com/matthewyjiang/rho/commit/9b84bd56b0d353b8ea577c51e1a2c46bb7269a24))

## [1.18.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.17.0...rho-protocol-v1.18.0) (2026-12-10)


### Features

* **daemon:** count every MCP server's sessions in one daemon table ([#2434](https://github.com/matthewyjiang/rho/issues/2434)) ([c73ae07](https://github.com/matthewyjiang/rho/commit/c73ae07423fc227e7517e3d9123656c87f365185))
* **daemon:** let a linked machine start sessions without a session ([#2433](https://github.com/matthewyjiang/rho/issues/2433)) ([259e0d7](https://github.com/matthewyjiang/rho/commit/259e0d71426cf758525cf98eda9d7bab890190c0))
* **mcp:** reach linked machines ([#2460](https://github.com/matthewyjiang/rho/issues/2460)) ([4217110](https://github.com/matthewyjiang/rho/commit/42171104c4680826e06fe3055dd3634439f6411e))
* **mcp:** report the server to its daemon ([#2473](https://github.com/matthewyjiang/rho/issues/2473)) ([958fc2f](https://github.com/matthewyjiang/rho/commit/958fc2f12155d01d23ee97744d615d9a1f6c5bdf))
* **protocol:** add the devin runtime ([#2437](https://github.com/matthewyjiang/rho/issues/2437)) ([11fca74](https://github.com/matthewyjiang/rho/commit/11fca7441ade8385a1c7c69db6d1a360c332917f))
* **protocol:** let a person choose the reasoning level of the sessions a session starts ([#2457](https://github.com/matthewyjiang/rho/issues/2457)) ([b27c8b3](https://github.com/matthewyjiang/rho/commit/b27c8b3acae5c747de1af08bedfdb29beeb1ef7f))
* **protocol:** list each model's reasoning levels ([#2454](https://github.com/matthewyjiang/rho/issues/2454)) ([a5481f2](https://github.com/matthewyjiang/rho/commit/a5481f27ab7f30848a648c5ccf7d6af4647d1ed7))
* **runtime:** set an external agent's session options from definitions, sessions and the protocol ([#2452](https://github.com/matthewyjiang/rho/issues/2452)) ([9608fae](https://github.com/matthewyjiang/rho/commit/9608faeb77b648c2f420d7051ce78f54776f2483))


### Bug Fixes

* **runtime:** let an option value the cache hasn't seen reach the turn's check ([#2455](https://github.com/matthewyjiang/rho/issues/2455)) ([d52b41a](https://github.com/matthewyjiang/rho/commit/d52b41ac0d0d5fff961d6b7b491da9a9cf15225c))

## [1.17.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.16.0...rho-protocol-v1.17.0) (2026-12-09)


### Features

* **daemon:** hand a Rho session off to Claude Code or Antigravity ([#2421](https://github.com/matthewyjiang/rho/issues/2421)) ([2cbe1db](https://github.com/matthewyjiang/rho/commit/2cbe1dbe416aa2c0d8f7fcdc4c73e832299d090c))
* **protocol:** change one part of a link's grant ([#2430](https://github.com/matthewyjiang/rho/issues/2430)) ([8ca0d7e](https://github.com/matthewyjiang/rho/commit/8ca0d7ec91de3ae07b84bb7b056c4cc13878169d))


### Bug Fixes

* **daemon:** show asleep on a goodbye and log which machines answered it ([#2420](https://github.com/matthewyjiang/rho/issues/2420)) ([0535d04](https://github.com/matthewyjiang/rho/commit/0535d04ec9ebdc73b6701c2876d3aa5850b1ff77))

## [1.16.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.15.0...rho-protocol-v1.16.0) (2026-12-09)


### Features

* **cli:** rho machines, and rho/mesh/listen to turn a machine's bridge on ([#2389](https://github.com/matthewyjiang/rho/issues/2389)) ([8311780](https://github.com/matthewyjiang/rho/commit/83117809b9e267e4472b848782226f759757d15f))
* **daemon:** a model switch hands off ([#2397](https://github.com/matthewyjiang/rho/issues/2397)) ([6e2f0cf](https://github.com/matthewyjiang/rho/commit/6e2f0cf04abea381904e4d239364afe61ddb60ef))
* **daemon:** keep a link up ([#2393](https://github.com/matthewyjiang/rho/issues/2393)) ([cbe125a](https://github.com/matthewyjiang/rho/commit/cbe125aa772f26e36f5a70db006235894fd2364b))
* **daemon:** let linked machines control sessions within their grant ([#2391](https://github.com/matthewyjiang/rho/issues/2391)) ([173f992](https://github.com/matthewyjiang/rho/commit/173f992ddbafeb8b657a37d1a8be58fca717141d))
* **daemon:** link two machines with a one-time link string ([#2385](https://github.com/matthewyjiang/rho/issues/2385)) ([0f30abc](https://github.com/matthewyjiang/rho/commit/0f30abc5706701e276d983bd4789a7d00f6648ab))
* **daemon:** no turn starts on history its model can't read ([#2403](https://github.com/matthewyjiang/rho/issues/2403)) ([2cfe404](https://github.com/matthewyjiang/rho/commit/2cfe404c6719f0565f68d615163db201d8852950))
* **daemon:** say goodbye before sleeping and show a link's path ([#2399](https://github.com/matthewyjiang/rho/issues/2399)) ([e3c3dd3](https://github.com/matthewyjiang/rho/commit/e3c3dd3a6128d67b594ad52c83fdaa43bbe31871))
* **daemon:** tell starters on linked machines how their turns ended ([#2404](https://github.com/matthewyjiang/rho/issues/2404)) ([e3cf365](https://github.com/matthewyjiang/rho/commit/e3cf36546f998f36806194b150275795a779fad3))
* **protocol:** ask a person for a secret for a session's commands ([#2416](https://github.com/matthewyjiang/rho/issues/2416)) ([e241f29](https://github.com/matthewyjiang/rho/commit/e241f29ad34f99b081887c07dabc868db22b2551))
* **protocol:** handoff trigger, SessionEvent::Handoff, TreeRowContent::Handoff ([#2395](https://github.com/matthewyjiang/rho/issues/2395)) ([69af099](https://github.com/matthewyjiang/rho/commit/69af099609016f4b670e675e0fc2b1bf81a20540))
* **protocol:** name each daemon and add SessionAddress ([#2381](https://github.com/matthewyjiang/rho/issues/2381)) ([e9adf6f](https://github.com/matthewyjiang/rho/commit/e9adf6ff80d17e0b00a1042a6119cd79549aa210))
* **sessions:** guard peer conversations ([#2390](https://github.com/matthewyjiang/rho/issues/2390)) ([569f19f](https://github.com/matthewyjiang/rho/commit/569f19f300f062f687daded13e63f30f08c5668e))
* **sessions:** keep prompted sessions at their own depth and make the depth limit a setting ([#2387](https://github.com/matthewyjiang/rho/issues/2387)) ([dbfd651](https://github.com/matthewyjiang/rho/commit/dbfd651f357c73c4147a1d4490a9294274534d98))
* **sessions:** route session control across linked machines ([#2398](https://github.com/matthewyjiang/rho/issues/2398)) ([7cb2fe2](https://github.com/matthewyjiang/rho/commit/7cb2fe233ae43ad5befdee307c9b6d42c9eb2e55))

## [1.15.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.14.0...rho-protocol-v1.15.0) (2026-12-07)


### Features

* **protocol:** list agents and edit agent files over the daemon ([#2379](https://github.com/matthewyjiang/rho/issues/2379)) ([b01a3fd](https://github.com/matthewyjiang/rho/commit/b01a3fd8533504f339098754ad4f7cf97c276355))

## [1.14.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.13.0...rho-protocol-v1.14.0) (2026-12-07)


### Features

* **daemon:** keep and list each session's ended background work ([#2372](https://github.com/matthewyjiang/rho/issues/2372)) ([bc6d770](https://github.com/matthewyjiang/rho/commit/bc6d770c3758835c98ca1c59bf8097e52bad7027))
* **daemon:** keep each session's seen state so Done is the same on every client ([#2373](https://github.com/matthewyjiang/rho/issues/2373)) ([6c435f5](https://github.com/matthewyjiang/rho/commit/6c435f50010babcee828102abb5aa94ff6a7e1df))
* **daemon:** send push notifications through APNs when a session needs you ([#2324](https://github.com/matthewyjiang/rho/issues/2324)) ([57e5f8b](https://github.com/matthewyjiang/rho/commit/57e5f8b7fc99d5d8afc7d16a957323abacfe0e87))
* **protocol:** register a device for push, with content sealed to its own key ([#2323](https://github.com/matthewyjiang/rho/issues/2323)) ([7b596c8](https://github.com/matthewyjiang/rho/commit/7b596c87304066383f7d05b6f6be2d147cfd68e9))


### Bug Fixes

* **daemon:** harden POST /pair: parse first, save only a take, cap redeems, drain them ([#2353](https://github.com/matthewyjiang/rho/issues/2353)) ([3b023f6](https://github.com/matthewyjiang/rho/commit/3b023f6e91b10378d8452dc1f2ac4337e1cd3919))
* **daemon:** name Rho UI in the bridge pairing output ([#2375](https://github.com/matthewyjiang/rho/issues/2375)) ([33e105c](https://github.com/matthewyjiang/rho/commit/33e105c8d2bf2c928f612b5716b1a0cd27a682a6))
* **daemon:** never reuse an input request id within a session ([#2360](https://github.com/matthewyjiang/rho/issues/2360)) ([870b97d](https://github.com/matthewyjiang/rho/commit/870b97de573d7e128334c57ca15fcf46615b91f2))
* **daemon:** pair, list and revoke devices in the bridge's credential store ([#2352](https://github.com/matthewyjiang/rho/issues/2352)) ([4a6b517](https://github.com/matthewyjiang/rho/commit/4a6b517a5571e92131fe2f239cd8ad0a876a2e29))

## [1.13.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.12.0...rho-protocol-v1.13.0) (2026-12-06)


### Features

* **protocol:** mark who wrote a user message the person did not ([#2344](https://github.com/matthewyjiang/rho/issues/2344)) ([2588821](https://github.com/matthewyjiang/rho/commit/25888219deb74507fa81488644f56d3fc78db0d8))
* **protocol:** name the device API's setters and keep the pairing code out of Debug ([#2341](https://github.com/matthewyjiang/rho/issues/2341)) ([7e66966](https://github.com/matthewyjiang/rho/commit/7e66966cc4e166372789aa109ff4883091ee819a))

## [1.12.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.11.0...rho-protocol-v1.12.0) (2026-12-05)


### Features

* **browser:** send the page's cursor under a person's pointer to the tab's watches ([#2312](https://github.com/matthewyjiang/rho/issues/2312)) ([79348b3](https://github.com/matthewyjiang/rho/commit/79348b357e493006e79100b9939095e2e7167216))
* **daemon:** keep a reporting session's questions across a daemon restart ([#2335](https://github.com/matthewyjiang/rho/issues/2335)) ([9dd9df9](https://github.com/matthewyjiang/rho/commit/9dd9df98a90f4d0c9c5fb55afa975a6564092c62))
* **daemon:** name the program in a shell's foreground (rho/host/shell/foreground) ([#2310](https://github.com/matthewyjiang/rho/issues/2310)) ([e24e94b](https://github.com/matthewyjiang/rho/commit/e24e94b105584a1948de551818ed9dd4fa2b66d7))
* **daemon:** pass a question its holder leaves unanswered up to the session it reports to ([#2332](https://github.com/matthewyjiang/rho/issues/2332)) ([a3c5425](https://github.com/matthewyjiang/rho/commit/a3c5425062c0ae96201b4c6085a7153ad7f7e842))
* **daemon:** redeem a pairing code for a device's own bridge token ([#2321](https://github.com/matthewyjiang/rho/issues/2321)) ([138c325](https://github.com/matthewyjiang/rho/commit/138c3258f07c9606f19a5c1e7a5278a41559aff9))
* **daemon:** report a reporting session's work to its starter ([#2329](https://github.com/matthewyjiang/rho/issues/2329)) ([7ae6041](https://github.com/matthewyjiang/rho/commit/7ae60417b47cd60f18ce585d5890e95c8cad69e4))
* **daemon:** show whether a bridge machine has a newer rho (rho/daemon/update/check) ([#2298](https://github.com/matthewyjiang/rho/issues/2298)) ([8a4a1a8](https://github.com/matthewyjiang/rho/commit/8a4a1a8333e27e7a9629ac01f5e6a0ec070aa341))
* **protocol:** add rho/browser/cursor, the page's cursor under a person's pointer ([#2305](https://github.com/matthewyjiang/rho/issues/2305)) ([3bad62b](https://github.com/matthewyjiang/rho/commit/3bad62b575d32b093aad4ee0ee83bdc368106b9e))
* **protocol:** add the bridge pairing string ([#2295](https://github.com/matthewyjiang/rho/issues/2295)) ([186c031](https://github.com/matthewyjiang/rho/commit/186c031b91be9df7839602ef6438a96682720a6e))
* **protocol:** answer a hello with the daemon's machine when it asks ([#2311](https://github.com/matthewyjiang/rho/issues/2311)) ([1ed1ddc](https://github.com/matthewyjiang/rho/commit/1ed1ddc5e9deb513098508507af74867cc988bb6))
* **protocol:** check for a newer rho over the daemon connection ([#2297](https://github.com/matthewyjiang/rho/issues/2297)) ([ae5e47d](https://github.com/matthewyjiang/rho/commit/ae5e47dbe5b8b10e9c3e012539701962b8d288bb))
* **protocol:** let a host stream's reads queue behind one another ([#2309](https://github.com/matthewyjiang/rho/issues/2309)) ([d4eb8be](https://github.com/matthewyjiang/rho/commit/d4eb8be59cb4ab77d5e53402c3141b9f561027b6))
* **protocol:** list and revoke the devices paired with the bridge ([#2322](https://github.com/matthewyjiang/rho/issues/2322)) ([05fc271](https://github.com/matthewyjiang/rho/commit/05fc2718723a48226f051e2dc612ba0d4376fe65))
* **protocol:** pair a device from a connected client with a one-time code ([#2320](https://github.com/matthewyjiang/rho/issues/2320)) ([4827bd1](https://github.com/matthewyjiang/rho/commit/4827bd172eb53703886e97e40efe1f934a6fa686))
* **protocol:** run a terminal's shell on the daemon's machine ([#2301](https://github.com/matthewyjiang/rho/issues/2301)) ([348eb49](https://github.com/matthewyjiang/rho/commit/348eb49160b3dc8b67c972e7228301c9d9b0acd0))


### Bug Fixes

* **browser:** let a person drive a session's browser when its agent has no browser tools ([#2300](https://github.com/matthewyjiang/rho/issues/2300)) ([9afd9b2](https://github.com/matthewyjiang/rho/commit/9afd9b273f98d4637bd8dd51c87c8beb0ad16b8e))
* **daemon:** settle a worker whose own pull request merged while no client listed it ([#2316](https://github.com/matthewyjiang/rho/issues/2316)) ([9b43bcf](https://github.com/matthewyjiang/rho/commit/9b43bcfbe8477cc13e211d8bc081111756ab291e))


### Performance Improvements

* **browser:** merge a person's mouse moves so input waits behind at most one ([#2303](https://github.com/matthewyjiang/rho/issues/2303)) ([1859ea0](https://github.com/matthewyjiang/rho/commit/1859ea0db47bdba098ab7ef21d7141073f77229a))

## [1.11.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.10.0...rho-protocol-v1.11.0) (2026-12-04)


### Features

* **daemon:** mark a question given to the starting session, and give it only to one that may answer ([#2283](https://github.com/matthewyjiang/rho/issues/2283)) ([78f2f3c](https://github.com/matthewyjiang/rho/commit/78f2f3c81c3914802eb1c23cc08a16f5d07e084d))
* **daemon:** relay the daemon's zstd stream over the WebSocket bridge ([#2287](https://github.com/matthewyjiang/rho/issues/2287)) ([499019f](https://github.com/matthewyjiang/rho/commit/499019f47188f72042a2c26c0b35accf1522aaea))
* **daemon:** settle a session when its own branch's pull request merges ([#2282](https://github.com/matthewyjiang/rho/issues/2282)) ([53e5ff6](https://github.com/matthewyjiang/rho/commit/53e5ff68ab6ed53b0d35749f27410346825b567e))
* **daemon:** stamp saved entries and resume an attach after one ([#2237](https://github.com/matthewyjiang/rho/issues/2237)) ([29d72cf](https://github.com/matthewyjiang/rho/commit/29d72cfc8995c1b93bc816eba0442742ce6673d7))
* **daemon:** start sessions on the runtime a person chose for them ([#2273](https://github.com/matthewyjiang/rho/issues/2273)) ([db0c9a5](https://github.com/matthewyjiang/rho/commit/db0c9a5fc882ca0a73ac17ee6fc9017263aab47d))
* **daemon:** update rho on the daemon's machine for a person's frontend ([#2250](https://github.com/matthewyjiang/rho/issues/2250)) ([bd48006](https://github.com/matthewyjiang/rho/commit/bd4800679ace26655ee51fb25bd2566c9159da1d))
* **protocol:** add a child role for children the agent runtime started ([#2231](https://github.com/matthewyjiang/rho/issues/2231)) ([0c363f8](https://github.com/matthewyjiang/rho/commit/0c363f86c48c71307fbc559dedfe033f3fad6db2))
* **protocol:** compress the daemon's stream with zstd ([#2260](https://github.com/matthewyjiang/rho/issues/2260)) ([9a4c702](https://github.com/matthewyjiang/rho/commit/9a4c7028a807db8180e991fadb0553a30e6648b7))
* **protocol:** decode the daemon's zstd stream in a browser build ([#2289](https://github.com/matthewyjiang/rho/issues/2289)) ([ffa0bb5](https://github.com/matthewyjiang/rho/commit/ffa0bb5703825ef6a3d6be75a3e19fcaa4b0c5da))
* **protocol:** fetch tool output on demand ([#2246](https://github.com/matthewyjiang/rho/issues/2246)) ([2a1b74f](https://github.com/matthewyjiang/rho/commit/2a1b74fb86b53964081334b12c9abe8eb4d60881))
* **protocol:** let a person choose the runtime of the sessions a session starts ([#2264](https://github.com/matthewyjiang/rho/issues/2264)) ([8d0881e](https://github.com/matthewyjiang/rho/commit/8d0881e0e77b7409164844ec8d2740ab748b8a6a))
* **protocol:** let a person's client size the browser it drives ([#2226](https://github.com/matthewyjiang/rho/issues/2226)) ([4c177be](https://github.com/matthewyjiang/rho/commit/4c177bedc19c5488f66012eb5f16439acec7cbfe))
* **protocol:** let a steer carry pasted images and files ([#2259](https://github.com/matthewyjiang/rho/issues/2259)) ([cbc6561](https://github.com/matthewyjiang/rho/commit/cbc656175f3264fa876a400d7f9055c0324334b9))
* **protocol:** name saved entries; resume and window an attach by them ([#2232](https://github.com/matthewyjiang/rho/issues/2232)) ([a8840aa](https://github.com/matthewyjiang/rho/commit/a8840aadcc085f0f0356c147bf67ece26ce52ac3))
* **protocol:** negotiate zstd compression in the hello ([#2251](https://github.com/matthewyjiang/rho/issues/2251)) ([5f08334](https://github.com/matthewyjiang/rho/commit/5f0833401d3ced06a756ee117dc88a1079dbd963))
* **protocol:** read and clone git repositories on the daemon's machine ([#2239](https://github.com/matthewyjiang/rho/issues/2239)) ([6976d17](https://github.com/matthewyjiang/rho/commit/6976d176095629027c235be09d83eb187a2bf0f3))
* **protocol:** read and make files on the daemon's machine ([#2238](https://github.com/matthewyjiang/rho/issues/2238)) ([52265f6](https://github.com/matthewyjiang/rho/commit/52265f69beb3530742cd959aec6d1df95cccbef9))
* **protocol:** read the daemon's machine through host calls and their streams ([#2233](https://github.com/matthewyjiang/rho/issues/2233)) ([5b1111d](https://github.com/matthewyjiang/rho/commit/5b1111d83d79b5a6648f1b74dc389bb074bef005))
* **protocol:** update rho on the daemon's machine, also from a refused hello ([#2243](https://github.com/matthewyjiang/rho/issues/2243)) ([7d190c6](https://github.com/matthewyjiang/rho/commit/7d190c62d8572212ea0255f539cfbc1e905f1303))
* **protocol:** use the forge CLI on the daemon's machine ([#2240](https://github.com/matthewyjiang/rho/issues/2240)) ([d0c2dea](https://github.com/matthewyjiang/rho/commit/d0c2deaef6a1900d5e5df6af0a2851c8b9bf2595))
* **tui:** show a question the lead will answer as asking it, and give it to the user when it's theirs ([#2285](https://github.com/matthewyjiang/rho/issues/2285)) ([890acac](https://github.com/matthewyjiang/rho/commit/890acac6b17a469ea813a9e2cf711059326799cb))


### Bug Fixes

* **acp:** remember what each adapter said: v1-only adapters start once, image-less ones stop offering attachments ([#2276](https://github.com/matthewyjiang/rho/issues/2276)) ([1054c6f](https://github.com/matthewyjiang/rho/commit/1054c6fe8753162d3567ff46797a8f5fc3c8cbc5))
* **daemon:** start a session's prompts and changes in the order the daemon read them ([#2291](https://github.com/matthewyjiang/rho/issues/2291)) ([d7dc215](https://github.com/matthewyjiang/rho/commit/d7dc2153fb41a332ee0561f808dcb99fff4afbb3))
* **daemon:** title started sessions and subagents by their prompt's plain first line ([#2270](https://github.com/matthewyjiang/rho/issues/2270)) ([2e7ab47](https://github.com/matthewyjiang/rho/commit/2e7ab47522eb52e328c5b161787fa9f8b29bf309))

## [1.10.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.9.0...rho-protocol-v1.10.0) (2026-12-03)


### Features

* **acp-runtime:** follow an external subagent run as a session ([#2140](https://github.com/matthewyjiang/rho/issues/2140)) ([5208d72](https://github.com/matthewyjiang/rho/commit/5208d723ae08ab8839a233cdee54f698f99392f5))
* **acp-runtime:** save an external subagent run's session and replay it from its journal ([#2143](https://github.com/matthewyjiang/rho/issues/2143)) ([5657dfa](https://github.com/matthewyjiang/rho/commit/5657dfa30eba574bd24de08d102e9514d17bdd61))
* **daemon:** let a person answer what an agent's session asks ([#2157](https://github.com/matthewyjiang/rho/issues/2157)) ([39bd1e9](https://github.com/matthewyjiang/rho/commit/39bd1e97c32f57dd88b5b120f624c17a76f94f53))
* **daemon:** let a person follow up a finished subagent ([#2145](https://github.com/matthewyjiang/rho/issues/2145)) ([eccac63](https://github.com/matthewyjiang/rho/commit/eccac6363f40606de89b823167c9452868338a77))
* **daemon:** let a person take a session's browser over ([#2176](https://github.com/matthewyjiang/rho/issues/2176)) ([a305e33](https://github.com/matthewyjiang/rho/commit/a305e336016d39e2940899fbecd26c5b6515100b))
* **daemon:** list antigravity's models from its last session and a refresh probe ([#2163](https://github.com/matthewyjiang/rho/issues/2163)) ([5dc8440](https://github.com/matthewyjiang/rho/commit/5dc84409267fbf46ea6e105791abaea77e592a96))
* **daemon:** name the browser in the hello and start it when a person takes over ([#2220](https://github.com/matthewyjiang/rho/issues/2220)) ([28693db](https://github.com/matthewyjiang/rho/commit/28693db34c35dbafa4c634a12baac13e5bac262c))
* **daemon:** report a session's browser ([#2161](https://github.com/matthewyjiang/rho/issues/2161)) ([f7902ad](https://github.com/matthewyjiang/rho/commit/f7902ad16a1acedc484cd783d12157031a4bca32))
* **hooks:** read and write one hook at a time with rho/hooks/config/* ([#2153](https://github.com/matthewyjiang/rho/issues/2153)) ([07950b3](https://github.com/matthewyjiang/rho/commit/07950b340f86fb1d7bb903e8c6831c84e03c83e8))
* **mcp:** let MCP clients answer a session's questions ([#2120](https://github.com/matthewyjiang/rho/issues/2120)) ([36c7736](https://github.com/matthewyjiang/rho/commit/36c7736993b05aa10ad99a5550059c9991459523))
* **mcp:** show each server's last status from any session in rho/mcp/list ([#2150](https://github.com/matthewyjiang/rho/issues/2150)) ([a34c66b](https://github.com/matthewyjiang/rho/commit/a34c66be1105b05ba0f4a22b7bbcfa24f24321a2))
* **mcp:** test an MCP server's connection before saving it with rho/mcp/probe ([#2151](https://github.com/matthewyjiang/rho/issues/2151)) ([d7671ec](https://github.com/matthewyjiang/rho/commit/d7671ec85616ff31555a406befe21617e0ac6097))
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
* **protocol:** tell a service which connection took a browser over ([#2170](https://github.com/matthewyjiang/rho/issues/2170)) ([ed426e3](https://github.com/matthewyjiang/rho/commit/ed426e34542679113f61807c23b078c42851eafe))


### Bug Fixes

* **config:** drop self-evident setting help strings ([#2209](https://github.com/matthewyjiang/rho/issues/2209)) ([5df7e1d](https://github.com/matthewyjiang/rho/commit/5df7e1d407430a7a424e4ab31d7b467948b1461e))
* **daemon:** list a queued subagent by its task ([#2186](https://github.com/matthewyjiang/rho/issues/2186)) ([7fb2297](https://github.com/matthewyjiang/rho/commit/7fb2297f6335b48c380025fdf8b8d362949c3a10))
* **daemon:** list a worktree subagent's job under its repository ([#2138](https://github.com/matthewyjiang/rho/issues/2138)) ([b20fd51](https://github.com/matthewyjiang/rho/commit/b20fd51d51a7027cf34c2bf8e78341d26ead9fbf))
* **daemon:** refuse a new session on a runtime the machine cannot run ([#2197](https://github.com/matthewyjiang/rho/issues/2197)) ([cb32d68](https://github.com/matthewyjiang/rho/commit/cb32d680069d26d8d252ca3e9590260824aa9905))

## [1.9.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.8.0...rho-protocol-v1.9.0) (2026-12-01)


### Features

* **daemon:** rewind a turn with every turn after it ([#2117](https://github.com/matthewyjiang/rho/issues/2117)) ([e2a6252](https://github.com/matthewyjiang/rho/commit/e2a6252d66ebe29c03ab89d12d9919abc1904a00))
* **mcp:** let MCP servers read API keys stored on the daemon ([#2104](https://github.com/matthewyjiang/rho/issues/2104)) ([e875a57](https://github.com/matthewyjiang/rho/commit/e875a5706cbd4676917c9bd0a6f212ee83b283b8))
* **mcp:** let the agent ask the user for an MCP server's secret ([#2107](https://github.com/matthewyjiang/rho/issues/2107)) ([d40e3bf](https://github.com/matthewyjiang/rho/commit/d40e3bf95d52e7d54de18a17b1e554677aab0359))
* **mcp:** reload a session's MCP servers in place ([#2105](https://github.com/matthewyjiang/rho/issues/2105)) ([5366fe1](https://github.com/matthewyjiang/rho/commit/5366fe1eb9014ac2742ab3aa13a611733d61f5b1))
* **protocol:** answer a workspace rewind with what it did ([#2119](https://github.com/matthewyjiang/rho/issues/2119)) ([39cd850](https://github.com/matthewyjiang/rho/commit/39cd850725dc9bbe2cc6da34891deeaa1fad3487))
* **protocol:** count the other connected clients in rho/daemon/status ([#2108](https://github.com/matthewyjiang/rho/issues/2108)) ([f51f24b](https://github.com/matthewyjiang/rho/commit/f51f24b35d3235fc9aa7d5998be05abbdc7ea9b8))
* **protocol:** list a session's conversation tree and preview a workspace rewind ([#2110](https://github.com/matthewyjiang/rho/issues/2110)) ([06b4fee](https://github.com/matthewyjiang/rho/commit/06b4feef72c71481a5e9dc4f8ef0440c57d2cf16))
* **protocol:** say which background work a session waits on ([#2112](https://github.com/matthewyjiang/rho/issues/2112)) ([9df75b8](https://github.com/matthewyjiang/rho/commit/9df75b8e6f6698069c6848c623319967b49edd6b))

## [1.8.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.7.0...rho-protocol-v1.8.0) (2026-11-30)


### Features

* **protocol:** start a queued timed questionnaire's clock when it reaches the front ([#2096](https://github.com/matthewyjiang/rho/issues/2096)) ([898d988](https://github.com/matthewyjiang/rho/commit/898d9888593ddd32d9fd7f5fd30c041a00705797))
* **protocol:** tell every client when the daemon stops or restarts ([#2099](https://github.com/matthewyjiang/rho/issues/2099)) ([1a44d6a](https://github.com/matthewyjiang/rho/commit/1a44d6a5edefc7ad4c9fface9f3836bfb840dad2))

## [1.7.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.6.0...rho-protocol-v1.7.0) (2026-11-29)


### Features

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
* **tui:** give sessions tool calls their own cards ([#2091](https://github.com/matthewyjiang/rho/issues/2091)) ([c8dee75](https://github.com/matthewyjiang/rho/commit/c8dee7533d3276b0d03e5f73bcc23226a74b629e))


### Bug Fixes

* **acp:** report ACP v2 tool calls, plans, diffs and elicitations in their Preview shapes ([#2080](https://github.com/matthewyjiang/rho/issues/2080)) ([8429455](https://github.com/matthewyjiang/rho/commit/8429455eeb246e0efbd6396449081bf643deca72))
* **daemon:** don't replay a compaction summary as a reply ([#2093](https://github.com/matthewyjiang/rho/issues/2093)) ([66c0846](https://github.com/matthewyjiang/rho/commit/66c08462538675d2f67692d6ac0f6259054226d8))

## [1.6.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.5.0...rho-protocol-v1.6.0) (2026-11-27)


### Features

* **protocol:** carry a questionnaire's reason to whoever answers it ([#2056](https://github.com/matthewyjiang/rho/issues/2056)) ([048d5ea](https://github.com/matthewyjiang/rho/commit/048d5ea5afbf92e8f4120c06db698ab5c39077a9))
* **protocol:** give each notification item its own tone ([#2054](https://github.com/matthewyjiang/rho/issues/2054)) ([551667b](https://github.com/matthewyjiang/rho/commit/551667b497f4d50f71a22adfe4dabf9b7435e8f0))
* **protocol:** manage agent plugins over the daemon ([#2055](https://github.com/matthewyjiang/rho/issues/2055)) ([8e7a278](https://github.com/matthewyjiang/rho/commit/8e7a278d440e339ec81cf9c0586d0dfa11fe60b0))
* **protocol:** polish session MCP errors, notification item urgency and hooks errors before 1.6.0 ([#2052](https://github.com/matthewyjiang/rho/issues/2052)) ([65fff27](https://github.com/matthewyjiang/rho/commit/65fff27a677c64e6de7122bbf8553a7651001839))
* **protocol:** read configured MCP servers and hooks without a session ([#2045](https://github.com/matthewyjiang/rho/issues/2045)) ([2fa1597](https://github.com/matthewyjiang/rho/commit/2fa159719ab0577e0b4fc98da3144c80f65123f1))
* **protocol:** search saved sessions' transcripts ([#2053](https://github.com/matthewyjiang/rho/issues/2053)) ([ba586be](https://github.com/matthewyjiang/rho/commit/ba586bec824a02bece67af51989377c72afad239))
* **protocol:** time session events and structure notification cards ([#2048](https://github.com/matthewyjiang/rho/issues/2048)) ([fed8b6b](https://github.com/matthewyjiang/rho/commit/fed8b6ba282e0ee00a08718e0e3d7e35c78d84d1))
* **protocol:** type the session inspect reports ([#2040](https://github.com/matthewyjiang/rho/issues/2040)) ([51013f4](https://github.com/matthewyjiang/rho/commit/51013f45787dcf22050c551018a1ff9a905a5493))


### Bug Fixes

* **hooks:** read the hooks report without reloading the session's hooks ([#2049](https://github.com/matthewyjiang/rho/issues/2049)) ([d70d6ed](https://github.com/matthewyjiang/rho/commit/d70d6ed41ef78b56fafa0d0f18f23abfd8ca53a1))
* **session:** keep a message's live id on replay ([#2058](https://github.com/matthewyjiang/rho/issues/2058)) ([149f21c](https://github.com/matthewyjiang/rho/commit/149f21c44b4c8924736234ace03a948852378eec))

## [1.5.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.4.0...rho-protocol-v1.5.0) (2026-11-25)


### Features

* **daemon:** fork a saved session into a supervised side session ([#2017](https://github.com/matthewyjiang/rho/issues/2017)) ([166fa2b](https://github.com/matthewyjiang/rho/commit/166fa2bcf0899bd7f9626ef2cecff63123de32cb))
* **daemon:** keep session marks on the daemon and mark a session done when its pull request merges ([#2027](https://github.com/matthewyjiang/rho/issues/2027)) ([eba0536](https://github.com/matthewyjiang/rho/commit/eba05366f69ff9a7fe2e3abb012a3cdffe8f72f9))
* **daemon:** let a person choose the permission mode and model of the sessions a session starts ([#2025](https://github.com/matthewyjiang/rho/issues/2025)) ([af3f686](https://github.com/matthewyjiang/rho/commit/af3f686b67749218a774f614f46ff11906b6519a))
* **daemon:** let a session answer the questions of sessions it started ([#2023](https://github.com/matthewyjiang/rho/issues/2023)) ([e23a34a](https://github.com/matthewyjiang/rho/commit/e23a34ac172b761113ecb792a84fcadcacdd0150))
* **daemon:** mark a session done when all its linked pull requests have merged, watched or not ([#2029](https://github.com/matthewyjiang/rho/issues/2029)) ([8913bf5](https://github.com/matthewyjiang/rho/commit/8913bf54e07bd84e97873ea9054b36c889385a9f))
* **daemon:** replay a saved compaction as a compaction event ([#2033](https://github.com/matthewyjiang/rho/issues/2033)) ([07f5560](https://github.com/matthewyjiang/rho/commit/07f55600aeda3c399be28b31aa1e0ef0f861195a))
* **daemon:** wake a session when a session it started ends or asks a question ([#2026](https://github.com/matthewyjiang/rho/issues/2026)) ([efff3d7](https://github.com/matthewyjiang/rho/commit/efff3d7ffdf86c1be5bb1b54b048583f424c65cb))
* **protocol:** list sessions with their agent and the session that started them ([#2024](https://github.com/matthewyjiang/rho/issues/2024)) ([910fd2a](https://github.com/matthewyjiang/rho/commit/910fd2a596158a188e75ab48cba422e056594780))


### Bug Fixes

* **agents:** stop rho contradicting a lead about worktrees, delegation, and its tools ([#2035](https://github.com/matthewyjiang/rho/issues/2035)) ([7a00817](https://github.com/matthewyjiang/rho/commit/7a00817fba37744827285d54deafac1d64c4777c))

## [1.4.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.3.0...rho-protocol-v1.4.0) (2026-11-24)


### Features

* **daemon:** serve rho-protocol over HTTP WebSockets so hosts can skip SSH ([#2000](https://github.com/matthewyjiang/rho/issues/2000)) ([18c36d6](https://github.com/matthewyjiang/rho/commit/18c36d68ec4930227905d07e0ca91b3bd9720c78))
* **protocol:** let clients list and refresh available models ([#2005](https://github.com/matthewyjiang/rho/issues/2005)) ([7623f23](https://github.com/matthewyjiang/rho/commit/7623f23f25512834d3666ecea5c5803532ae0783))
* **protocol:** let clients list and show a session's pull requests from the daemon ([#2009](https://github.com/matthewyjiang/rho/issues/2009)) ([472467e](https://github.com/matthewyjiang/rho/commit/472467e152c0a8969b01d6b64c103f9bbc3db0fd))
* **protocol:** report the agent a session runs as ([#2001](https://github.com/matthewyjiang/rho/issues/2001)) ([255bbb4](https://github.com/matthewyjiang/rho/commit/255bbb454a90dfd3b9c744320fd75cda1a494c36))

## [1.3.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.2.0...rho-protocol-v1.3.0) (2026-11-18)


### Features

* **daemon:** clean up squash-merged and foreground worktrees and show their disk use ([#1990](https://github.com/matthewyjiang/rho/issues/1990)) ([8189050](https://github.com/matthewyjiang/rho/commit/81890506342f8185287706b7417617ea65e6d59e))

## [1.2.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.1.0...rho-protocol-v1.2.0) (2026-11-16)


### Features

* **daemon:** report when a session settles and add process kinds ([#1973](https://github.com/matthewyjiang/rho/issues/1973)) ([6d371fc](https://github.com/matthewyjiang/rho/commit/6d371fc21c5b289a2064db90e71259ca85f0e930))
* **protocol:** build the client for the browser ([#1983](https://github.com/matthewyjiang/rho/issues/1983)) ([b81ff5a](https://github.com/matthewyjiang/rho/commit/b81ff5a9ef168750f2b636e8137bfd7596d4575d))
* **protocol:** let LocalDaemon reach the daemon on Windows ([#1972](https://github.com/matthewyjiang/rho/issues/1972)) ([0bffb06](https://github.com/matthewyjiang/rho/commit/0bffb06ae314e5eccb6d547531589ea3e2b71675))
* **protocol:** list every loaded session's background work in one request ([#1978](https://github.com/matthewyjiang/rho/issues/1978)) ([076ac6e](https://github.com/matthewyjiang/rho/commit/076ac6eacf6da35cd75f37935e221fe7f9ac96e1))
* **tools:** let the model show the user a form or choice and get the answer back ([#1977](https://github.com/matthewyjiang/rho/issues/1977)) ([c99b141](https://github.com/matthewyjiang/rho/commit/c99b141ae65e54097d6a6909cfad84db1f36243e))

## [1.1.0](https://github.com/matthewyjiang/rho/compare/rho-protocol-v1.0.0...rho-protocol-v1.1.0) (2026-11-14)


### Features

* **acp:** keep T3 Code's injected context out of session titles and user messages ([#1961](https://github.com/matthewyjiang/rho/issues/1961)) ([5b8d93f](https://github.com/matthewyjiang/rho/commit/5b8d93f69eec162d39024ead8c4c44dccd95fbb5))

## 1.0.0 (2026-11-13)


### ⚠ BREAKING CHANGES

* **daemon:** Message::User, Message::Assistant and Message::BoundaryInput hold Arc<[ContentBlock]> instead of Vec<ContentBlock>; Message::ToolResult holds Arc<ToolResult>; Message::EnrichedAssistant and Message::AbortedAssistant hold Arc instead of Box. Build them with `.into()` and change a shared payload with Arc::make_mut.

### Features

* **acp:** report and cancel background work over ACP v2 ([#1947](https://github.com/matthewyjiang/rho/issues/1947)) ([bc47bd7](https://github.com/matthewyjiang/rho/commit/bc47bd773a8431638aac618dc558c8b3bfb201fa))
* **acp:** run T3 Code child threads from daemon sessions ([#1750](https://github.com/matthewyjiang/rho/issues/1750)) ([33f646f](https://github.com/matthewyjiang/rho/commit/33f646fb9a069e0e9fdbeabadac440f3c67147e0))
* **attach:** answer, steer, and cancel a daemon session's turn from the terminal ([#1727](https://github.com/matthewyjiang/rho/issues/1727)) ([f4fba7e](https://github.com/matthewyjiang/rho/commit/f4fba7e259ce6e6c1ae0a2f64be1bd2733f94bb5))
* **attach:** follow a daemon session's turn over the protocol ([#1726](https://github.com/matthewyjiang/rho/issues/1726)) ([c3bf68e](https://github.com/matthewyjiang/rho/commit/c3bf68e72a65b0b0ddbf72f04ced8b9c2fa25e1e))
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
* **daemon:** sign the daemon in and out over its socket and let every session follow credential writes ([#1737](https://github.com/matthewyjiang/rho/issues/1737)) ([f0ad271](https://github.com/matthewyjiang/rho/commit/f0ad2710fa6ce454aba211e7fd90b667a36c6fbf))
* **daemon:** stream session events to attached clients ([#1715](https://github.com/matthewyjiang/rho/issues/1715)) ([198bfa3](https://github.com/matthewyjiang/rho/commit/198bfa3a334f5a71e5d41b88ea9828d060ea2bf5))
* **daemon:** take a subagent's question whether or not a turn runs ([#1838](https://github.com/matthewyjiang/rho/issues/1838)) ([abb432c](https://github.com/matthewyjiang/rho/commit/abb432c89cd835401344f879ee0f70cecc4dc115))
* **daemon:** take feedback with a plan approval ([#1811](https://github.com/matthewyjiang/rho/issues/1811)) ([8ce524b](https://github.com/matthewyjiang/rho/commit/8ce524bf87cf79cc31cdcf0d561bef28ce4e85f6))
* **daemon:** take workspace checkpoints and rewind in a daemon session ([#1806](https://github.com/matthewyjiang/rho/issues/1806)) ([115c679](https://github.com/matthewyjiang/rho/commit/115c67932c70c90da8f3b3e60b6e783eafe442b3))
* **daemon:** tell a client at rho/hello when the daemon is another build ([#1887](https://github.com/matthewyjiang/rho/issues/1887)) ([79b8be5](https://github.com/matthewyjiang/rho/commit/79b8be5b2babfd65d94d1e4fd0db5d2911c743b0))
* **daemon:** tell clients how each turn ended ([#1723](https://github.com/matthewyjiang/rho/issues/1723)) ([75362cc](https://github.com/matthewyjiang/rho/commit/75362cc94be9a02a036df8f79a2d56069a86d2be))
* **daemon:** time out questions with their fallback answers ([#1722](https://github.com/matthewyjiang/rho/issues/1722)) ([613022e](https://github.com/matthewyjiang/rho/commit/613022e50f479b0035fa27f0ab76f30b93569ec9))
* **daemon:** upgrade the daemon in place without interrupting work ([#1772](https://github.com/matthewyjiang/rho/issues/1772)) ([341efb4](https://github.com/matthewyjiang/rho/commit/341efb4c13228546dbd593f0b73898fea8e3831f))
* **protocol:** carry cost, titles, compactions and rich prompt content in daemon sessions ([#1739](https://github.com/matthewyjiang/rho/issues/1739)) ([bf6261a](https://github.com/matthewyjiang/rho/commit/bf6261afa7941b122c245c33fdfc5d6b338054f5))
* **protocol:** identify steers on the wire and let clients withdraw them ([#1756](https://github.com/matthewyjiang/rho/issues/1756)) ([23c8e7f](https://github.com/matthewyjiang/rho/commit/23c8e7f1ba2d525796a9a9f775b40414f587176c))
* **protocol:** let frontends find and start the daemon, and default unserved Service methods ([#1928](https://github.com/matthewyjiang/rho/issues/1928)) ([0dbff61](https://github.com/matthewyjiang/rho/commit/0dbff614fb19cc1a9d59573dbd3624050a5b7b03))
* **protocol:** list each job's title, model, cost, and open prompts ([#1897](https://github.com/matthewyjiang/rho/issues/1897)) ([934d5cd](https://github.com/matthewyjiang/rho/commit/934d5cd25bb9e003822a101d78dbb602b7e9e34d))
* **protocol:** publish the protocol as JSON Schema with a compatibility check ([#1716](https://github.com/matthewyjiang/rho/issues/1716)) ([ba78abd](https://github.com/matthewyjiang/rho/commit/ba78abd1d2606ee7427077ba98f0e4b5e472da4c))
* **protocol:** send the TUI's tool cards on daemon tool calls ([#1754](https://github.com/matthewyjiang/rho/issues/1754)) ([9691ca0](https://github.com/matthewyjiang/rho/commit/9691ca0de58a11e6352e5e2a940ac9e56a48fc7e))
* **rho-protocol:** serve a connection's requests concurrently ([#1710](https://github.com/matthewyjiang/rho/issues/1710)) ([81f5e0a](https://github.com/matthewyjiang/rho/commit/81f5e0ae3e9d3875a3d862650f2aa7f0580312f5))
* **run:** start a run in the daemon with rho run --detach ([#1728](https://github.com/matthewyjiang/rho/issues/1728)) ([8f3e7e9](https://github.com/matthewyjiang/rho/commit/8f3e7e91af02a4ddde0010e285a5d76946319447))
* **sdk:** add a session-control capability for acting on other sessions ([91b250f](https://github.com/matthewyjiang/rho/commit/91b250f5cfdabbd2e478d4067a299acb861de566))
* **tui:** add directories, read context and hooks reports, and refresh models on the daemon ([#1798](https://github.com/matthewyjiang/rho/issues/1798)) ([679e0cf](https://github.com/matthewyjiang/rho/commit/679e0cfccede134dd20004b04c335e0ced50d369))
* **tui:** apply --auth, --no-save and --agent on resume to a daemon session ([#1807](https://github.com/matthewyjiang/rho/issues/1807)) ([a08a0db](https://github.com/matthewyjiang/rho/commit/a08a0dbfa9fd7e3410868834b35b788acc34b3bc))
* **tui:** attach MCP resources and complete prompt arguments in daemon sessions ([#1870](https://github.com/matthewyjiang/rho/issues/1870)) ([f84b70a](https://github.com/matthewyjiang/rho/commit/f84b70ae747ce11f0f49804553fb0b0f1e28a7ad))
* **tui:** delete sessions the daemon holds through the daemon ([#1816](https://github.com/matthewyjiang/rho/issues/1816)) ([e347fbd](https://github.com/matthewyjiang/rho/commit/e347fbd4961d334a64510538932154043bd824e9))
* **tui:** end a daemon turn while its subagents run and deliver their results when idle ([#1836](https://github.com/matthewyjiang/rho/issues/1836)) ([3134b0d](https://github.com/matthewyjiang/rho/commit/3134b0db9ac5769c0e375fef964d9a067b003f57))
* **tui:** end a daemon turn while its workflow runs and deliver the result when idle ([#1825](https://github.com/matthewyjiang/rho/issues/1825)) ([a8b7141](https://github.com/matthewyjiang/rho/commit/a8b7141dd498b5bd49bc0e065edf05c29bb1f48a))
* **tui:** remember instructions, title sessions, and run shell commands in daemon sessions ([#1791](https://github.com/matthewyjiang/rho/issues/1791)) ([d783c45](https://github.com/matthewyjiang/rho/commit/d783c457f4cf21f90c87d0ab67db410fc3c5a5e1))
* **tui:** run /goal and /mcp against the daemon session ([#1762](https://github.com/matthewyjiang/rho/issues/1762)) ([57d735e](https://github.com/matthewyjiang/rho/commit/57d735eea68b25ba5598900e37da84675690d6ee))
* **tui:** show a daemon session's processes on the rail and in peek ([#1853](https://github.com/matthewyjiang/rho/issues/1853)) ([e34c49f](https://github.com/matthewyjiang/rho/commit/e34c49fb2d08ea09ac354f266dcaa84112bfc2da))
* **tui:** show a daemon session's subagents, answer their questions, and manage agents ([#1793](https://github.com/matthewyjiang/rho/issues/1793)) ([42289f0](https://github.com/matthewyjiang/rho/commit/42289f07a00c491e9f5463ed7f9bb79c2579a7fd))
* **tui:** show compaction on a daemon session as in process ([#1834](https://github.com/matthewyjiang/rho/issues/1834)) ([6ecc03d](https://github.com/matthewyjiang/rho/commit/6ecc03d3cf05b690edf69d657e356bba03602707))
* **tui:** show provider retries, hosted searches and diagnostics on a daemon session ([#1829](https://github.com/matthewyjiang/rho/issues/1829)) ([6c21ce7](https://github.com/matthewyjiang/rho/commit/6c21ce72e4f89f43b9e0e44d9b475350fa1c4a57))


### Bug Fixes

* **daemon:** cut a loaded session's memory from 7x its content to under 2x ([#1935](https://github.com/matthewyjiang/rho/issues/1935)) ([8bb80e5](https://github.com/matthewyjiang/rho/commit/8bb80e58d46a849353fb1999d8f2093d9cb95adc)), closes [#1927](https://github.com/matthewyjiang/rho/issues/1927)
* **daemon:** end an unreachable provider's turn with one clear error ([#1913](https://github.com/matthewyjiang/rho/issues/1913)) ([5a2f4c7](https://github.com/matthewyjiang/rho/commit/5a2f4c7503b79fece7646a8f3d29b7e10d801bbf))
* **daemon:** give each session its own client's credentials ([#1787](https://github.com/matthewyjiang/rho/issues/1787)) ([517312a](https://github.com/matthewyjiang/rho/commit/517312ac71c9571c8e9ae61afe718191e1ef0dd8)), closes [#1779](https://github.com/matthewyjiang/rho/issues/1779)
* **daemon:** name the prompt file of a model switched to before the first prompt ([#1843](https://github.com/matthewyjiang/rho/issues/1843)) ([78d0d76](https://github.com/matthewyjiang/rho/commit/78d0d765d60cba35a5606285a6cc55fa1da63b21))
* **daemon:** start a hub workflow without saving its prompt as a user message ([#1873](https://github.com/matthewyjiang/rho/issues/1873)) ([8029034](https://github.com/matthewyjiang/rho/commit/8029034d9655b18046a68f4cfa4b5c1b4c278761))
* **daemon:** stop the first client deciding project trust for every session ([#1785](https://github.com/matthewyjiang/rho/issues/1785)) ([97864fa](https://github.com/matthewyjiang/rho/commit/97864fabac34cd49b3380470c5255d8cce2a68f5))
* **tui:** ask before a daemon session omits provider-native context ([#1858](https://github.com/matthewyjiang/rho/issues/1858)) ([cb55f47](https://github.com/matthewyjiang/rho/commit/cb55f4733474aa348313768710acc26f8babb603))
* **tui:** dismiss only a subagent's question on Esc while the parent turn runs ([#1860](https://github.com/matthewyjiang/rho/issues/1860)) ([7daaefc](https://github.com/matthewyjiang/rho/commit/7daaefc30b286831a360280accd3e3053216f2ee))
* **tui:** hold a daemon session's prompt while its OpenAPI sources load ([#1864](https://github.com/matthewyjiang/rho/issues/1864)) ([9b48ec9](https://github.com/matthewyjiang/rho/commit/9b48ec95c7df26d9df3e1c0bae638b8b503893d5))
* **tui:** keep a daemon session's finished workflow row until its result is delivered ([#1872](https://github.com/matthewyjiang/rho/issues/1872)) ([73f6488](https://github.com/matthewyjiang/rho/commit/73f648815f961d67e1f113aec9614bc196f9ab1f))
* **tui:** keep a reopened daemon turn's clock and show waiting for provider ([#1886](https://github.com/matthewyjiang/rho/issues/1886)) ([762186b](https://github.com/matthewyjiang/rho/commit/762186b03dd38255deb0e224408f8555ed2aabee))
* **tui:** match in process when a daemon session's compaction fails ([#1877](https://github.com/matthewyjiang/rho/issues/1877)) ([e2660a4](https://github.com/matthewyjiang/rho/commit/e2660a4aaa7c1ddc5c7fc099ce7d0969cda667a7))
* **tui:** start a daemon session signed out when its saved model has no login ([#1835](https://github.com/matthewyjiang/rho/issues/1835)) ([71db3f0](https://github.com/matthewyjiang/rho/commit/71db3f078ae0f3e8b0ae5d18f15b57876ba54d11))
