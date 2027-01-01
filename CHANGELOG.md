# Changelog

Rendered by CI and committed back at the end of a release -- do not edit by
hand. Release notes also appear on the GitHub Releases page, one per tag.

## [1.0.18](https://github.com/hyperi-io/vector-vrl/compare/v1.0.17...v1.0.18) (2027-01-01)

### Bug Fixes

* **api:** return one result per input ([2fca69a](https://github.com/hyperi-io/vector-vrl/commit/2fca69a298c76fa0f21be8dbb687574746b5c0e1))
* **build:** handle crate build failures and missing extensions ([a145f3f](https://github.com/hyperi-io/vector-vrl/commit/a145f3ff9f25d3c1fb878943ffa1a0ccdd769378))
* **deps:** test against Vector 0.64.0 ([#112](https://github.com/hyperi-io/vector-vrl/issues/112)) ([d7c94b0](https://github.com/hyperi-io/vector-vrl/commit/d7c94b05504e48038fe90adc1367b4457bd61171)), references [#95](https://github.com/hyperi-io/vector-vrl/issues/95)
* **deps:** update create-github-app-token to 3.5.0 ([944fd97](https://github.com/hyperi-io/vector-vrl/commit/944fd973391aafa3481061635f7de0e12218940c))
* fail only the event when a VRL program goes wrong ([3384018](https://github.com/hyperi-io/vector-vrl/commit/338401828d5b4ffaa11fbf5697ab94a052ea95f0))
* mask secrets with the standard token ([0506620](https://github.com/hyperi-io/vector-vrl/commit/0506620db37d00895ddb6d293cba56ea60dc9515))
* **package:** mark vector-vrl as stable ([53bc97e](https://github.com/hyperi-io/vector-vrl/commit/53bc97e1f560c594c757e6db3c6d027ee77ba4d1))

## [1.0.17](https://github.com/hyperi-io/vector-vrl/compare/v1.0.16...v1.0.17) (2026-12-23)

### Bug Fixes

* **ci:** clear the commit-msg hook and blocked-words CI warnings ([3084809](https://github.com/hyperi-io/vector-vrl/commit/3084809b41a64a0deb7d1255391ef7e7329da28f))
* **ci:** pick runners by visibility and drop the unused uv cache ([512e4fa](https://github.com/hyperi-io/vector-vrl/commit/512e4fa5200e93b7642c9acd1125600635d12f38))
* **ci:** pin the Rust toolchain to 1.100.1 ([f19e638](https://github.com/hyperi-io/vector-vrl/commit/f19e63867f97ad32ceffc9b39a1e7f1f84e57cc1))
* **ci:** run hyperi-ci on Python 3.15 ([72ff516](https://github.com/hyperi-io/vector-vrl/commit/72ff5168b9d4523bca6c04f5fecc6269a51e2937))
* **deps:** bump maxminddb from 0.32.0 to 0.34.0 in /vector-bindings ([cd2c2d4](https://github.com/hyperi-io/vector-vrl/commit/cd2c2d4f2941cac688253f861657fd17cfcef4f3))
* **deps:** bump pyo3 from 0.29.3 to 0.30.1 in /vector-bindings ([0a23b90](https://github.com/hyperi-io/vector-vrl/commit/0a23b905c819485b64ce84e36c7c2ad10b9fa124))
* **deps:** bump vrl from `e1d7a78` to `fef9da4` in /vector-bindings ([d8356b4](https://github.com/hyperi-io/vector-vrl/commit/d8356b4d06b6dfda80927276f99f8796afc3466e))
* **deps:** move serde to 1.0.230 ([bc918cc](https://github.com/hyperi-io/vector-vrl/commit/bc918cca98bd02a6750f61d6b75dde66cd99687b))
* **deps:** move serde_json to 1.0.157 for RUSTSEC-2026-0649/0650 ([ec74f02](https://github.com/hyperi-io/vector-vrl/commit/ec74f02afa3b5c94e6672b3e2e72943a87d7cbb7)), closes [#90](https://github.com/hyperi-io/vector-vrl/issues/90)
* **deps:** move vrl to 4c91f18 ([0381144](https://github.com/hyperi-io/vector-vrl/commit/03811444737575754caba909ec3872d8adef78b9)), closes [#97](https://github.com/hyperi-io/vector-vrl/issues/97)
* **deps:** take vrl 9e6a3e7 and add one function, parse_ddtags ([9e16a9b](https://github.com/hyperi-io/vector-vrl/commit/9e16a9be53ee7da6a63cd543e3f450316fdd3102))
* **deps:** test against Vector 0.63.0 ([ba113c7](https://github.com/hyperi-io/vector-vrl/commit/ba113c7b1b61938f2a7381d37bcfdcd5d88d14e8))
* **deps:** use .into() for vrl function expressions ([e049811](https://github.com/hyperi-io/vector-vrl/commit/e049811c5ef68f1f6bedf6cc9ca72b6454b1a99e))

## [1.0.16](https://github.com/hyperi-io/vector-vrl/compare/v1.0.15...v1.0.16) (2026-11-27)

### Bug Fixes

* keep deep events off the caller stack and redact secrets ([0ff23a7](https://github.com/hyperi-io/vector-vrl/commit/0ff23a749ac484d4464dd3c59eaa9448155e4dce))

## [1.0.15](https://github.com/hyperi-io/vector-vrl/compare/v1.0.14...v1.0.15) (2026-11-24)

### Bug Fixes

* **ci:** lint the root docs in CI ([6045256](https://github.com/hyperi-io/vector-vrl/commit/6045256026cfb125e7d3d71b60d3f1688e896338))
* **ci:** run the locked semantic-release ([f5ce218](https://github.com/hyperi-io/vector-vrl/commit/f5ce2183cdaadd07cb4a1894df276c9c3050902c))
* **deps:** accept the pin-utils unmaintained advisory ([#65](https://github.com/hyperi-io/vector-vrl/issues/65)) ([1317768](https://github.com/hyperi-io/vector-vrl/commit/13177682b92e1805ea452e1ffcf753a38f2b8f8e))
* **deps:** move to Vector 0.62 ([6b946d9](https://github.com/hyperi-io/vector-vrl/commit/6b946d952b272cd333382ac43c0ee8cdff0f18e3)), closes [#73](https://github.com/hyperi-io/vector-vrl/issues/73)
* **licences:** record the loguru and httpx licences for the gate ([#66](https://github.com/hyperi-io/vector-vrl/issues/66)) ([acf80d2](https://github.com/hyperi-io/vector-vrl/commit/acf80d231d7fa934644bf19ff7f7d0943bf7dda9))

## [1.0.14](https://github.com/hyperi-io/vector-vrl/compare/v1.0.13...v1.0.14) (2026-11-12)

### Bug Fixes

* **runner:** read results from a file sink ([#63](https://github.com/hyperi-io/vector-vrl/issues/63)) ([8987da0](https://github.com/hyperi-io/vector-vrl/commit/8987da0a78106674d0b71d16748326468e7fc8fb))
* **vector:** bump pinned version to 0.61.0-debian ([6bb22c8](https://github.com/hyperi-io/vector-vrl/commit/6bb22c8a0211e9a0147d7fd24b2a39814f08c512))

## [1.0.13](https://github.com/hyperi-io/vector-vrl/compare/v1.0.12...v1.0.13) (2026-11-01)

### Bug Fixes

* **vector-vrl:** fix VRL guards, GIL handling and test runner ([#60](https://github.com/hyperi-io/vector-vrl/issues/60)) ([4d0beab](https://github.com/hyperi-io/vector-vrl/commit/4d0beab2042718c1b8e23799669fc9e5fd96ff10))

## [1.0.12](https://github.com/hyperi-io/vector-vrl/compare/v1.0.11...v1.0.12) (2026-10-31)

### Bug Fixes

* declare the repo classification as oss ([#57](https://github.com/hyperi-io/vector-vrl/issues/57)) ([7fe3f4d](https://github.com/hyperi-io/vector-vrl/commit/7fe3f4dbeb4d981c1d9e4ffcffc64dfc134dad1d))
* run the Python test suites in parallel ([#56](https://github.com/hyperi-io/vector-vrl/issues/56)) ([e4ce7f4](https://github.com/hyperi-io/vector-vrl/commit/e4ce7f4206825569434e2a73bb8a89c3a4a5e06f))
* run VRL on its own stack, fail infinite floats and stream the performance run ([#58](https://github.com/hyperi-io/vector-vrl/issues/58)) ([c12f30b](https://github.com/hyperi-io/vector-vrl/commit/c12f30b2611d71eee4e1af28293e6c6bdf986bc9))
* **security:** take ctutils 0.4.5 and key the uv cache per wheel ([#50](https://github.com/hyperi-io/vector-vrl/issues/50)) ([019601b](https://github.com/hyperi-io/vector-vrl/commit/019601bedbdefcc72385a7b180935e3f9e04c4f5))
* test against Vector 0.60.0 and follow vrl 0.37 ([#55](https://github.com/hyperi-io/vector-vrl/issues/55)) ([44aa1d3](https://github.com/hyperi-io/vector-vrl/commit/44aa1d37653c2f1a62168bc0d908071a705c495c))

## [1.0.11](https://github.com/hyperi-io/vector-vrl/compare/v1.0.10...v1.0.11) (2026-10-23)

### Bug Fixes

* **security:** update rustls-webpki to 0.103.16 and certifi to 2026.10.19 ([#49](https://github.com/hyperi-io/vector-vrl/issues/49)) ([96cc9ae](https://github.com/hyperi-io/vector-vrl/commit/96cc9aeb3f6b57ff4e737643a72a4347b959ceb8))

## [1.0.10](https://github.com/hyperi-io/vector-vrl/compare/v1.0.9...v1.0.10) (2026-10-14)

### Bug Fixes

* bump pinned Vector version to 0.59.0-debian ([#45](https://github.com/hyperi-io/vector-vrl/issues/45)) ([8e2a1b3](https://github.com/hyperi-io/vector-vrl/commit/8e2a1b39dd831d9b77abcf6b1299f70301c45f59))
* repair the Vector auto-update workflow ([#43](https://github.com/hyperi-io/vector-vrl/issues/43)) ([744af29](https://github.com/hyperi-io/vector-vrl/commit/744af2962b976f9aac4ba4a83c68c7fb744e72c0))
* take rustls 0.23.46 and domain 0.12.3 ([#46](https://github.com/hyperi-io/vector-vrl/issues/46)) ([cb364ac](https://github.com/hyperi-io/vector-vrl/commit/cb364ac7052167a02d7ad22c1a343abe95c80d5b))

## [1.0.9](https://github.com/hyperi-io/vector-vrl/compare/v1.0.8...v1.0.9) (2026-10-14)

### Bug Fixes

* **ci:** install hyperi-ci on Python 3.14 so the release stage exists ([#40](https://github.com/hyperi-io/vector-vrl/issues/40)) ([ce5c65a](https://github.com/hyperi-io/vector-vrl/commit/ce5c65a12dc95e3c33221f1e022c531048576bca))

## [1.0.7](https://github.com/hyperi-io/vector-vrl/compare/v1.0.6...v1.0.7) (2026-09-01)

### Bug Fixes

* **ci:** give the publish step a gh token so it can cut the release ([5125dc2](https://github.com/hyperi-io/vector-vrl/commit/5125dc26b4b8ea21ca6765561ece393cce460375))
