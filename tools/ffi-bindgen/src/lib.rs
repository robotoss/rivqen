// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The binding generator of the FFI library (WP-09 S2 T-08; DL-247, H-164).
//!
//! 1. Builds `rivqen-ffi` as a `cdylib` for the host with
//!    `cargo rustc --crate-type cdylib` in the root workspace (no change of
//!    the crate manifest).
//! 2. Copies the library to `<out>/lib`.
//! 3. Writes the Kotlin and Swift sources with `uniffi_bindgen` 0.32.2 in
//!    library mode to `<out>/kotlin` and `<out>/swift`.
//!
//! The output is build output: never commit it, never edit it (DL-247,
//! H-178).

use anyhow::{Context, Result, bail};
use camino::{Utf8Path, Utf8PathBuf};
use std::process::Command;
use uniffi_bindgen::BindgenPaths;
use uniffi_bindgen::bindings::{GenerateOptions, TargetLanguage, generate_with_bindgen_paths};

/// The package of the FFI library in the root workspace.
pub const PACKAGE: &str = "rivqen-ffi";
/// The library name of the package (`[lib] name`).
pub const LIB_NAME: &str = "rivqen_ffi";

/// The usage text.
pub const USAGE: &str = "usage: ffi-bindgen --out <dir> [--repo <dir>] [--features <list>]";

/// What to build and where to write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// The root of the repository (the root Cargo workspace).
    pub repo: Utf8PathBuf,
    /// The output directory.
    pub out: Utf8PathBuf,
    /// Cargo features of `rivqen-ffi` (comma list), for example `legacy`.
    pub features: Option<String>,
}

/// Reads the arguments (without the program name). `default_repo` is the
/// repository root when `--repo` is absent.
///
/// # Errors
///
/// An unknown argument, a missing value, or no `--out`.
pub fn parse_args<I>(args: I, default_repo: &Utf8Path) -> Result<Options>
where
    I: IntoIterator<Item = String>,
{
    let mut repo = None;
    let mut out = None;
    let mut features = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let slot = match arg.as_str() {
            "--repo" => &mut repo,
            "--out" => &mut out,
            "--features" => &mut features,
            other => bail!("unknown argument {other:?}\n{USAGE}"),
        };
        let Some(value) = args.next().filter(|v| !v.is_empty()) else {
            bail!("{arg} needs a value\n{USAGE}");
        };
        if slot.replace(value).is_some() {
            bail!("{arg} is given twice\n{USAGE}");
        }
    }
    let Some(out) = out else {
        bail!("--out is required\n{USAGE}");
    };
    Ok(Options {
        repo: repo.map_or_else(|| default_repo.to_owned(), Utf8PathBuf::from),
        out: Utf8PathBuf::from(out),
        features,
    })
}

/// The file name of the shared library on the host OS (`linux`, `macos`).
///
/// # Errors
///
/// An OS without a host build of the suites.
pub fn library_file(os: &str) -> Result<String> {
    match os {
        "linux" => Ok(format!("lib{LIB_NAME}.so")),
        "macos" => Ok(format!("lib{LIB_NAME}.dylib")),
        other => bail!("no host build for the OS {other:?} (Linux or macOS only)"),
    }
}

/// The arguments of the `cargo` build of the `cdylib`.
#[must_use]
pub fn cargo_args(features: Option<&str>) -> Vec<String> {
    let mut args: Vec<String> = [
        "rustc",
        "--locked",
        "--package",
        PACKAGE,
        "--lib",
        "--crate-type",
        "cdylib",
    ]
    .map(str::to_owned)
    .to_vec();
    if let Some(features) = features {
        args.push("--features".to_owned());
        args.push(features.to_owned());
    }
    args
}

/// The generator options of one language. `format` is off: the hosts
/// compile the text as `UniFFI` writes it (no `ktlint`, no `swiftformat`).
#[must_use]
pub fn generate_options(
    library: &Utf8Path,
    out: &Utf8Path,
    language: TargetLanguage,
) -> GenerateOptions {
    let dir = match language {
        TargetLanguage::Kotlin => "kotlin",
        TargetLanguage::Swift => "swift",
        TargetLanguage::Python => "python",
        TargetLanguage::Ruby => "ruby",
    };
    GenerateOptions {
        languages: vec![language],
        source: library.to_owned(),
        out_dir: out.join(dir),
        config_override: None,
        format: false,
        crate_filter: Some(LIB_NAME.to_owned()),
        metadata_no_deps: true,
    }
}

/// Builds the library, copies it to `<out>/lib` and writes the bindings.
/// Returns the path of the copied library.
///
/// # Errors
///
/// A failed `cargo` run, a missing library, an I/O error, or an error of
/// the generator.
pub fn run(options: &Options) -> Result<Utf8PathBuf> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let status = Command::new(&cargo)
        .args(cargo_args(options.features.as_deref()))
        .current_dir(&options.repo)
        // R-11: build only in the target dir of this worktree.
        .env_remove("CARGO_TARGET_DIR")
        .status()
        .with_context(|| format!("cannot start {cargo}"))?;
    if !status.success() {
        bail!("the cdylib build of {PACKAGE} failed ({status})");
    }
    let file = library_file(std::env::consts::OS)?;
    let built = options.repo.join("target").join("debug").join(&file);
    let lib_dir = options.out.join("lib");
    std::fs::create_dir_all(&lib_dir).with_context(|| format!("cannot create {lib_dir}"))?;
    let library = lib_dir.join(&file);
    std::fs::copy(&built, &library).with_context(|| format!("cannot copy {built} to {library}"))?;
    for language in [TargetLanguage::Kotlin, TargetLanguage::Swift] {
        let generate = generate_options(&library, &options.out, language);
        let dir = generate.out_dir.clone();
        generate_with_bindgen_paths(generate, BindgenPaths::default())
            .with_context(|| format!("cannot generate the bindings in {dir}"))?;
    }
    Ok(library)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    const REPO: &str = "/repo";

    #[test]
    fn parse_args_takes_out_repo_and_features() -> Result<()> {
        let got = parse_args(
            args(&["--out", "/o", "--repo", "/r", "--features", "legacy"]),
            Utf8Path::new(REPO),
        )?;
        assert_eq!(
            got,
            Options {
                repo: "/r".into(),
                out: "/o".into(),
                features: Some("legacy".to_owned()),
            }
        );
        Ok(())
    }

    #[test]
    fn parse_args_uses_the_default_repo() -> Result<()> {
        let got = parse_args(args(&["--out", "/o"]), Utf8Path::new(REPO))?;
        assert_eq!(got.repo, REPO);
        assert_eq!(got.features, None);
        Ok(())
    }

    #[test]
    fn parse_args_refuses_bad_input() {
        let cases: [(&[&str], &str); 5] = [
            (&[], "--out is required"),
            (&["--out"], "--out needs a value"),
            (&["--out", ""], "--out needs a value"),
            (&["--out", "/a", "--out", "/b"], "--out is given twice"),
            (&["--target-dir", "/t"], "unknown argument \"--target-dir\""),
        ];
        for (input, expected) in cases {
            let message = match parse_args(args(input), Utf8Path::new(REPO)) {
                Ok(o) => format!("accepted: {o:?}"),
                Err(e) => e.to_string(),
            };
            assert!(message.starts_with(expected), "{input:?}: {message}");
            assert!(message.ends_with(USAGE), "{input:?}: {message}");
        }
    }

    #[test]
    fn library_file_per_os() -> Result<()> {
        assert_eq!(library_file("linux")?, "librivqen_ffi.so");
        assert_eq!(library_file("macos")?, "librivqen_ffi.dylib");
        let err = library_file("windows").err().map(|e| e.to_string());
        assert_eq!(
            err.as_deref(),
            Some("no host build for the OS \"windows\" (Linux or macOS only)")
        );
        Ok(())
    }

    #[test]
    fn cargo_args_build_a_locked_cdylib() {
        assert_eq!(
            cargo_args(None),
            args(&[
                "rustc",
                "--locked",
                "--package",
                "rivqen-ffi",
                "--lib",
                "--crate-type",
                "cdylib"
            ])
        );
        let with = cargo_args(Some("legacy"));
        assert_eq!(with.get(7..), Some(&args(&["--features", "legacy"])[..]));
    }

    #[test]
    fn generate_options_one_language_per_dir_without_format() {
        let lib = Utf8Path::new("/o/lib/librivqen_ffi.so");
        for (language, dir) in [
            (TargetLanguage::Kotlin, "/o/kotlin"),
            (TargetLanguage::Swift, "/o/swift"),
            (TargetLanguage::Python, "/o/python"),
            (TargetLanguage::Ruby, "/o/ruby"),
        ] {
            let got = generate_options(lib, Utf8Path::new("/o"), language);
            assert_eq!(got.out_dir, dir);
            assert_eq!(got.source, lib);
            assert_eq!(got.languages.len(), 1);
            assert!(!got.format);
            assert!(got.metadata_no_deps);
            assert_eq!(got.crate_filter.as_deref(), Some("rivqen_ffi"));
            assert_eq!(got.config_override, None);
        }
    }
}
