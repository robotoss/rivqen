// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! `ffi-bindgen --out <dir>`: builds `librivqen_ffi` for the host and writes
//! its Kotlin and Swift bindings (see the crate text of `ffi_bindgen`).

use camino::Utf8Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    // This crate is tools/ffi-bindgen: the repository root is two levels up.
    let default_repo = Utf8Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let result = ffi_bindgen::parse_args(std::env::args().skip(1), &default_repo)
        .and_then(|options| ffi_bindgen::run(&options));
    match result {
        Ok(library) => {
            eprintln!("ffi-bindgen: bindings written for {library}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("ffi-bindgen: {error:#}");
            ExitCode::FAILURE
        }
    }
}
