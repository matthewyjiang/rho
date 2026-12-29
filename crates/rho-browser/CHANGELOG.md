# Changelog

## [0.8.0](https://github.com/matthewyjiang/rho/compare/rho-browser-v0.7.0...rho-browser-v0.8.0) (2026-12-29)


### Features

* **browser:** run frames from other sites in processes of their own ([#3049](https://github.com/matthewyjiang/rho/issues/3049)) ([926b19d](https://github.com/matthewyjiang/rho/commit/926b19d2218485d944189b17a8721d3057a46e0e))

## [0.7.0](https://github.com/matthewyjiang/rho/compare/rho-browser-v0.6.0...rho-browser-v0.7.0) (2026-12-26)


### Features

* **browser:** return from a tab that keeps moving, and note little text less often ([#3051](https://github.com/matthewyjiang/rho/issues/3051)) ([99ed237](https://github.com/matthewyjiang/rho/commit/99ed237851c4ad09ffae3ea0d7ca4c761f3e5982))

## [0.6.0](https://github.com/matthewyjiang/rho/compare/rho-browser-v0.5.0...rho-browser-v0.6.0) (2026-12-25)


### Features

* **browser:** follow a page that sends the tab on by itself ([#3040](https://github.com/matthewyjiang/rho/issues/3040)) ([370cd75](https://github.com/matthewyjiang/rho/commit/370cd754b838cffdce80272a40b943071b16b0cb))
* **browser:** read only the part of the page in view ([af2018e](https://github.com/matthewyjiang/rho/commit/af2018eb0c312d02e6ea227198bd10eaf356fc0a))
* **browser:** say at once that a page's process died ([#3057](https://github.com/matthewyjiang/rho/issues/3057)) ([af158ad](https://github.com/matthewyjiang/rho/commit/af158ada337df6ea21359c7c0872e00c0d1f5893))


### Bug Fixes

* **browser:** finish what site isolation breaks in the browser tools ([#2963](https://github.com/matthewyjiang/rho/issues/2963)) ([6625628](https://github.com/matthewyjiang/rho/commit/662562834680d75d482e7a211a87154463f3e39a))


### Performance Improvements

* **browser:** return on a page that keeps loading once it can be read ([#2970](https://github.com/matthewyjiang/rho/issues/2970)) ([30d02f3](https://github.com/matthewyjiang/rho/commit/30d02f31b8a31d3397067ce7ba8259325a506cc6))

## [0.5.0](https://github.com/matthewyjiang/rho/compare/rho-browser-v0.4.0...rho-browser-v0.5.0) (2026-12-25)


### Features

* **browser:** read and act by ref in a page's frames ([#2899](https://github.com/matthewyjiang/rho/issues/2899)) ([ea0a238](https://github.com/matthewyjiang/rho/commit/ea0a2381bd29fa52e11b11a2411b55a4fca0dbfc))


### Bug Fixes

* **browser:** wait for a tab's next page before watching it ([#2932](https://github.com/matthewyjiang/rho/issues/2932)) ([cbfee30](https://github.com/matthewyjiang/rho/commit/cbfee301d54b0515c4770fa10ea28e386b54a0fc))


### Performance Improvements

* **browser:** load pages sooner by sending the end of each response at once ([#2909](https://github.com/matthewyjiang/rho/issues/2909)) ([162357d](https://github.com/matthewyjiang/rho/commit/162357d915d59b90a3cac7603406f71691b1f3bd))

## [0.4.0](https://github.com/matthewyjiang/rho/compare/rho-browser-v0.3.0...rho-browser-v0.4.0) (2026-12-24)


### Features

* **browser:** always show the live view where a page came to rest ([#2817](https://github.com/matthewyjiang/rho/issues/2817)) ([b0c482f](https://github.com/matthewyjiang/rho/commit/b0c482f8c110806c9ccdc24cd7ba3b47fc0a888a))
* **browser:** ask the policy about the frame that gets a click or a key ([#2869](https://github.com/matthewyjiang/rho/issues/2869)) ([a6601d2](https://github.com/matthewyjiang/rho/commit/a6601d275c6d2cadd91cf0b3110127daa815d2a8))
* **browser:** keep free space while downloads run ([#2824](https://github.com/matthewyjiang/rho/issues/2824)) ([8abd9b4](https://github.com/matthewyjiang/rho/commit/8abd9b43349b8ed2cbf8b859e8bb39d23eacc9d9))


### Performance Improvements

* **browser:** close the browser once its last context is released ([#2834](https://github.com/matthewyjiang/rho/issues/2834)) ([cade0cf](https://github.com/matthewyjiang/rho/commit/cade0cfdc2e469c95ccddcfc1ff054a4d877dcd4))
* **browser:** decode each answer from Chrome once ([#2818](https://github.com/matthewyjiang/rho/issues/2818)) ([b84c751](https://github.com/matthewyjiang/rho/commit/b84c75113bd47aa8f91ff20e514e8c07b89a2571))

## [0.3.0](https://github.com/matthewyjiang/rho/compare/rho-browser-v0.2.1...rho-browser-v0.3.0) (2026-12-24)


### Features

* **browser:** let agents download files into a private session directory ([#2754](https://github.com/matthewyjiang/rho/issues/2754)) ([c7121f7](https://github.com/matthewyjiang/rho/commit/c7121f729aaf589d93ae3b5c879be644f7c19baf))
* **browser:** show agents why a page failed to load ([#2741](https://github.com/matthewyjiang/rho/issues/2741)) ([ef04d52](https://github.com/matthewyjiang/rho/commit/ef04d5214d777abd5e42b73b9295f7daa350f120))


### Bug Fixes

* **browser:** keep a request's kind when network capture restarts ([#2803](https://github.com/matthewyjiang/rho/issues/2803)) ([97ded64](https://github.com/matthewyjiang/rho/commit/97ded64b68f8af976aae906ce6e3b626e78a0b0a))

## [0.2.1](https://github.com/matthewyjiang/rho/compare/rho-browser-v0.2.0...rho-browser-v0.2.1) (2026-12-22)


### Bug Fixes

* **browser:** keep a person's hold on the browser they drive ([#2629](https://github.com/matthewyjiang/rho/issues/2629)) ([c374d82](https://github.com/matthewyjiang/rho/commit/c374d8271717669f9c464c84a746b0f1e800db8d))

## [0.2.0](https://github.com/matthewyjiang/rho/compare/rho-browser-v0.1.0...rho-browser-v0.2.0) (2026-12-04)


### Features

* **browser:** render a person's tabs at the size they view them ([#2228](https://github.com/matthewyjiang/rho/issues/2228)) ([f64b316](https://github.com/matthewyjiang/rho/commit/f64b316e9eaae58a26edc2fd3916a160a050eb09))

## 0.1.0 (2026-12-03)


### Features

* **browser:** add rho-browser crate with a pipe CDP client ([#2124](https://github.com/matthewyjiang/rho/issues/2124)) ([38f8401](https://github.com/matthewyjiang/rho/commit/38f8401c3ed0234e0df21092b47a49c4867397d1))
* **browser:** download and verify the pinned chrome-headless-shell ([#2128](https://github.com/matthewyjiang/rho/issues/2128)) ([08fb0e3](https://github.com/matthewyjiang/rho/commit/08fb0e3bad3b21677e18df1384fee1cde530962c))
* **browser:** share a lazy, idle-closing browser and add rho browser install ([#2136](https://github.com/matthewyjiang/rho/issues/2136)) ([faf80e2](https://github.com/matthewyjiang/rho/commit/faf80e239dc28195d53a8708b5991fc0aec30abd))
* **daemon:** let a person drive a session's browser ([#2177](https://github.com/matthewyjiang/rho/issues/2177)) ([d3efdaa](https://github.com/matthewyjiang/rho/commit/d3efdaa8abff8f61d838fea9f07ddfbe11c42550))
* **daemon:** report a session's browser ([#2161](https://github.com/matthewyjiang/rho/issues/2161)) ([f7902ad](https://github.com/matthewyjiang/rho/commit/f7902ad16a1acedc484cd783d12157031a4bca32))
* **daemon:** stream a session's browser tab ([#2167](https://github.com/matthewyjiang/rho/issues/2167)) ([221bb1c](https://github.com/matthewyjiang/rho/commit/221bb1cea5ae50dcc40015ea4fd9cd1b5ae3bdd3))
* **tools:** add browser page actions ([#2152](https://github.com/matthewyjiang/rho/issues/2152)) ([f11ef0c](https://github.com/matthewyjiang/rho/commit/f11ef0c28f2e3c5e172c7a52de40a8371c693263))
* **tools:** give daemon sessions browser tools ([#2142](https://github.com/matthewyjiang/rho/issues/2142)) ([5230ebd](https://github.com/matthewyjiang/rho/commit/5230ebdaa003639fa54a8e89dad1d4d653c686b4))
* **tools:** opt-in javascript_exec and file_upload ([#2180](https://github.com/matthewyjiang/rho/issues/2180)) ([0ec80b0](https://github.com/matthewyjiang/rho/commit/0ec80b03ad45dde4da514b998a2d76afed6e00ba))
* **tools:** take tabs a page opens into the session ([#2154](https://github.com/matthewyjiang/rho/issues/2154)) ([f4077ad](https://github.com/matthewyjiang/rho/commit/f4077ad76dd033e78f587d5278423c042038305c))


### Bug Fixes

* **browser:** connect only to addresses rho checked, through its own proxy ([#2148](https://github.com/matthewyjiang/rho/issues/2148)) ([d0bdc92](https://github.com/matthewyjiang/rho/commit/d0bdc920afb30979367218f6ea2bd1c60a5cefa5))
