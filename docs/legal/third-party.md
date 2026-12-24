# Third-party dependencies

This page defines which third-party licenses Rivqen accepts, how they are checked, and how notices are delivered.

**Status:** <Badge type="info" text="DESIGN" /> policy; enforcement starts with WP-20.

## 1. License classes

| Class | Licenses | Rule |
|---|---|---|
| **Allowed** | MIT, Apache-2.0, BSD-2-Clause, BSD-3-Clause, ISC, Zlib, 0BSD, CC0-1.0, Unicode-3.0, NCSA, PSF-2.0 (tools only) | Use freely; keep notices |
| **Allowed by exception** | MPL-2.0 (file-level copyleft), EPL-2.0 (build tools only) | Maintainer approval; list in this page |
| **Not allowed** | GPL-2.0/3.0, LGPL (in distributed artifacts), AGPL, SSPL, BUSL, Commons Clause, "non-commercial" | Never in distributed artifacts |

## 2. Approved exceptions

| Component | License | Why | Conditions |
|---|---|---|---|
| UniFFI 0.32.2 (`uniffi*` crates) | MPL-2.0 | Standard Rust → Kotlin/Swift bindings tool; the control plane of `rivqen-ffi` (ADR-002, ADR-019) | Version `=0.32.2`; the eight crates are MPL-2.0 exceptions in `deny.toml` (H-164, human, 2026-11-30). No change of a UniFFI file. The generated Kotlin and Swift code follows the interim rule of [§2.1](#_2-1-the-ffi-layer-uniffi-and-jna) (H-178) |
| JUnit Jupiter (`org.junit:junit-bom` 5.14.4) | EPL-2.0 | Standard Java test framework; test scope only, never in a distributed artifact | Test dependency only. Approved by the human on 2026-10-09 ([WP-17 S1](/engineering/plan/sprints/WP-17-S1) H-19) |
| `caniuse-lite` 1.0.30001826 (`tools/rqp-markup/node`, `tools/rqp-protocol`, `tools/upstream-lab/client`) (npm, via `@stryker-mutator/core`) | CC-BY-4.0 | Browser data used by the mutation test tool of `tools/rqp-markup/node` and `tools/rqp-protocol` | Dev only; never in a distributed artifact. Approved by the human on 2026-10-11 ([WP-17 S1](/engineering/plan/sprints/WP-17-S1) H-29) |
| `minimatch` 10.2.6 (npm, via `@stryker-mutator/core`) | BlueOak-1.0.0 | Glob matching in the mutation test tool of `tools/rqp-markup/node` and `tools/rqp-protocol` | Dev only; never in a distributed artifact. Approved by the human on 2026-10-11 (H-29) |
| `robust-predicates` 3.0.3 (npm, via `mermaid`) | Unlicense | Geometry predicates in the diagram renderer of the documentation site | Documentation site only; never in an SDK artifact. Approved by the human on 2026-10-11 ([WP-17 S1](/engineering/plan/sprints/WP-17-S1) H-33) |
| PCOV (PHP extension `pcov` 1.0.12) | PHP-3.01 | Code coverage driver for PHPUnit 12 and Infection; PHPUnit 12 (`php-code-coverage`) supports only PCOV and Xdebug | Developer and CI machines only (installed with `pecl`); never a Composer dependency and never in a distributed artifact. Approved by the human on 2026-10-11 ([WP-17 S1](/engineering/plan/sprints/WP-17-S1) H-24) |

### 2.1 The FFI layer: UniFFI and JNA

The FFI library `rivqen-ffi` uses UniFFI for the control plane (ADR-002, H-135). The Kotlin code that UniFFI generates calls the native library through JNA. This section gives the facts and the rules for both.

<Badge type="tip" text="FACT" /> Facts, checked on 2026-12-16:

| Fact | Source |
|---|---|
| The eight crates `uniffi`, `uniffi_core`, `uniffi_macros`, `uniffi_internal_macros`, `uniffi_meta`, `uniffi_pipeline`, `uniffi_bindgen` and `uniffi_udl`, version 0.32.2, declare `license = "MPL-2.0"` and the repository `https://github.com/mozilla/uniffi-rs` | The `Cargo.toml` of each crate package that cargo downloaded from crates.io (`https://crates.io/crates/uniffi/0.32.2`) |
| The workspace build of Rivqen links `uniffi`, `uniffi_core`, `uniffi_internal_macros`, `uniffi_macros`, `uniffi_meta` and `uniffi_pipeline`. `uniffi_bindgen` and `uniffi_udl` are only in the binding generator (today the benchmark `tools/platform-spikes/ffi-bench`) | Root `Cargo.lock`; `tools/platform-spikes/ffi-bench/Cargo.lock` |
| The crate packages hold no license text file. The Rust source files have the MPL-2.0 header | The packages of the eight crates (no file `LICENSE*`, `NOTICE*` or `COPYING*`); for example `uniffi_bindgen-0.32.2/src/lib.rs` |
| The Kotlin and Swift templates (43 Kotlin and 38 Swift files in `uniffi_bindgen-0.32.2/src/bindings/{kotlin,swift}/templates`) have no license header. A generated file starts with a comment that the `uniffi` crate generated it | The package of `uniffi_bindgen` 0.32.2 |
| A statement of the UniFFI project on the license of the generated code | **NOT FOUND**: not in the crate packages, and not found by a web search (2026-12-16). H-178 records the same gap |
| The generated Kotlin code imports `com.sun.jna` | `uniffi_bindgen-0.32.2/src/bindings/kotlin/templates/wrapper.kt` |
| JNA 5.19.1 (`net.java.dev.jna:jna`) has two licenses: "LGPL, version 2.1 or later, or the Apache License, version 2.0. You can freely decide which license you want to apply" | The POM: `https://repo1.maven.org/maven2/net/java/dev/jna/jna/5.19.1/jna-5.19.1.pom` |
| The JNA 5.19.1 JAR has `META-INF/LICENSE` (`SPDX-License-Identifier: Apache-2.0 OR LGPL-2.1-or-later`), `META-INF/AL2.0` and `META-INF/LGPL2.1`. The JAR SHA-1 equals the published `.sha1` (`ca303052cd617c1af2e2c8d344c98a706fb63143`) | `https://repo1.maven.org/maven2/net/java/dev/jna/jna/5.19.1/jna-5.19.1.jar` |
| The JNA 5.19.1 AAR holds `classes.jar` (with the same three license files) and `libjnidispatch.so` for `arm64-v8a`, `armeabi-v7a`, `x86`, `x86_64` and older ABIs | `https://repo1.maven.org/maven2/net/java/dev/jna/jna/5.19.1/jna-5.19.1.aar` |
| The WP-04 benchmark uses `net.java.dev.jna:jna:5.19.1` (JAR on the JVM, AAR on Android) | `tools/platform-spikes/ffi-bench/jvm/build.gradle.kts` |

<Badge type="info" text="DESIGN" /> Rules:

1. **UniFFI crates.** Use version `=0.32.2` only (H-164). Do not change a file of a UniFFI crate. A new version or a new `uniffi*` crate needs a new human decision and a new `deny.toml` entry.
2. **JNA.** Rivqen uses JNA 5.19.1 under the **Apache-2.0** option (H-164). The LGPL-2.1 option is not used, so JNA is in the class "Allowed" (§1). The notice file of the Android artifact names JNA, its version, the chosen license and the Apache-2.0 text. A new JNA version needs the same check of its POM and its license files.
3. **Generated code (interim rule, H-178, human).** Until the UniFFI project answers:
   1. Put the full MPL-2.0 text and a link to the UniFFI v0.32.2 sources (`https://github.com/mozilla/uniffi-rs/tree/v0.32.2`) into the Android AAR and the iOS XCFramework.
   2. Never edit a generated file. Generate it again from the Rust definitions.
   3. Keep each generated file as a separate file. Do not copy generated code into a Rivqen source file.
4. If the UniFFI project gives an answer, update this section and the rule of item 3 in the same change.

<Badge type="danger" text="GATE" /> Before the first release, the human asks the question of H-178 in a UniFFI issue. The architect writes the text. The answer is recorded here before the release.

<Badge type="warning" text="RESEARCH" /> The link to the sources at the tag `v0.32.2` was not opened: GitHub is closed from the sandbox of WP-09 S2. Check that the link opens before the first artifact.

## 3. Per-ecosystem checks

| Ecosystem | Tool |
|---|---|
| Rust | `cargo-deny` (licenses, bans, advisories, sources) |
| Android/Kotlin | Gradle license report plugin + dependency verification |
| iOS/Swift | Swift Package dependencies reviewed manually (SDK uses system frameworks only) |
| npm | `license-checker`-style CI step on the production dependency tree |
| Java | Maven/Gradle license plugin |
| PHP | `composer licenses` |
| All | SBOM (CycloneDX or SPDX) per artifact; REUSE lint for own files |

### WebView lab (`tools/webview-lab/app`, WP-17 S5)

<Badge type="tip" text="FACT" /> The lab is a test tool; nothing in it ships (human decision H-93). The project started from the IDE Kotlin Multiplatform template. It now uses only Apache-2.0 components (checked 2026-10-20 in `gradle/libs.versions.toml`): Kotlin 2.4.20 (the Kotlin Gradle plugin on the build class path), Android Gradle Plugin 9.1.1, `androidx.webkit:webkit` 1.17.1 (with `androidx.annotation:annotation-experimental`, `androidx.core`, `org.jspecify:jspecify` 1.0.0), `org.jetbrains.kotlinx:kotlinx-coroutines-android` 1.11.0, and the Gradle wrapper (distribution 9.9.1 since DL-188, wrapper JAR of 9.5.1; both SHA-256 values equal the values that `services.gradle.org` publishes). The iOS app is pure Swift with a local Swift package (`LabCore`, no external dependency) and uses system frameworks only. Removed from the template: JUnit 4 (EPL-1.0, not in the allowed classes), the Android host and device test set-up, and the unused `shared` module with Compose Multiplatform 1.12.1, Material 3 and the AndroidX `activity`, `appcompat` and `lifecycle` libraries (WP-17 close, DL-064).

## 4. Notices in artifacts

1. Each artifact includes `LICENSE`, `NOTICE` and a generated third-party notice file for the dependencies it contains.
2. Android AAR: notices in the AAR; apps can merge them with the OSS licenses plugin. The AAR also holds the MPL-2.0 text and the link to the UniFFI v0.32.2 sources, and the JNA notice under Apache-2.0 (§2.1, H-178).
3. iOS: notices in the XCFramework bundle. The XCFramework also holds the MPL-2.0 text and the link to the UniFFI v0.32.2 sources (§2.1, H-178).
4. npm / Maven / Composer: notices in the package root.

## 5. Documentation site dependencies

| Component | License |
|---|---|
| VitePress 1.6.4 | MIT |
| Mermaid 11.17.2 | MIT |
| vitepress-plugin-mermaid 2.0.17 | MIT |
