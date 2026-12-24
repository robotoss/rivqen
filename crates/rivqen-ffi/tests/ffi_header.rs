// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The C header `include/rivqen_stream.h` and the Rust source of the
//! exports are equal (WP-09 S1 T-06; review L-5): every constant, every
//! declaration with its parameter types, and every pointer contract.

#![allow(
    unsafe_code,
    clippy::panic,
    clippy::arithmetic_side_effects,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing
)]

use rivqen_ffi::abi::status::{STATUSES, error_number};
use rivqen_ffi::abi::{
    StreamRegistry, rq_stream_available, rq_stream_close, rq_stream_read, rq_stream_write,
};
use rivqen_model::error::ErrorCode;

const HEADER: &str = include_str!("../include/rivqen_stream.h");
const SOURCE: &str = include_str!("../src/abi/c.rs");

/// The exports in the order of the header.
const EXPORTS: [&str; 4] = [
    "rq_stream_read",
    "rq_stream_write",
    "rq_stream_close",
    "rq_stream_available",
];

/// Every `#define RQ_STREAM_…` line of the header is a status or a catalog
/// number of the Rust source, and every Rust value is in the header.
#[test]
fn ffi_header_constants_equal_the_rust_values() {
    let mut header: Vec<&str> = HEADER
        .lines()
        .filter(|l| l.starts_with("#define RQ_STREAM_"))
        .collect();
    let mut rust: Vec<String> = STATUSES
        .iter()
        .map(|(name, value)| format!("#define RQ_STREAM_{name} ({value})"))
        .chain(ErrorCode::ALL.iter().map(|code| {
            format!(
                "#define RQ_STREAM_ERROR_{} ({})",
                code.as_str(),
                error_number(*code)
            )
        }))
        .collect();
    assert_eq!(header.len(), 27);
    header.sort_unstable();
    rust.sort_unstable();
    assert_eq!(header, rust);
}

/// The C type of a header parameter as the Rust type of the export.
fn rust_type_of(c_type: &str) -> &'static str {
    match c_type {
        "const RqStreamRegistry *" => "*const StreamRegistry",
        "uint64_t" => "u64",
        "uint8_t *" => "*mut u8",
        "const uint8_t *" => "*const u8",
        "size_t" => "usize",
        "size_t *" => "*mut usize",
        other => panic!("a C type with no Rust type in this test: {other}"),
    }
}

/// The parameters of `name` in the header, as (name, Rust type).
fn header_params(name: &str) -> Vec<(String, &'static str)> {
    let decl = HEADER
        .lines()
        .find(|l| l.starts_with(&format!("int32_t {name}(")))
        .expect("declaration in the header");
    assert!(decl.ends_with(");"), "{decl}");
    let inner = &decl[decl.find('(').unwrap() + 1..decl.len() - 2];
    inner
        .split(',')
        .map(|p| {
            let p = p.trim();
            let at = p.rfind([' ', '*']).unwrap() + 1;
            let (ty, param) = p.split_at(at);
            (
                param.to_owned(),
                rust_type_of(ty.trim_end_matches(' ').trim()),
            )
        })
        .collect()
}

/// The source with every run of white space as one space.
fn normalized_source() -> String {
    SOURCE.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The parameters of `name` in the Rust source, as (name, type).
fn rust_params(source: &str, name: &str) -> Vec<(String, String)> {
    let start = format!("#[unsafe(no_mangle)] pub unsafe extern \"C\" fn {name}(");
    let at = source.find(&start).expect("export in the Rust source") + start.len();
    let rest = &source[at..];
    let end = rest.find(") -> i32 {").expect("returns i32");
    rest[..end]
        .split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (param, ty) = p.split_once(": ").unwrap();
            (param.to_owned(), ty.to_owned())
        })
        .collect()
}

/// Each header declaration has the parameters of the Rust export, in the
/// same order and with the matching types; the header and the Rust source
/// have the same four exports and no other.
#[test]
fn ffi_header_declarations_equal_the_exports() {
    let declared: Vec<&str> = HEADER
        .lines()
        .filter(|l| l.starts_with("int32_t rq_stream_"))
        .map(|l| &l["int32_t ".len()..l.find('(').unwrap()])
        .collect();
    assert_eq!(declared, EXPORTS);
    let source = normalized_source();
    assert_eq!(source.matches("pub unsafe extern \"C\" fn").count(), 4);
    assert_eq!(
        source.matches("extern \"C\" fn").count(),
        4,
        "no other export"
    );
    assert_eq!(source.matches("#[unsafe(no_mangle)]").count(), 4);
    for name in EXPORTS {
        let header: Vec<(String, String)> = header_params(name)
            .into_iter()
            .map(|(p, t)| (p, t.to_owned()))
            .collect();
        assert_eq!(header, rust_params(&source, name), "{name}");
    }
    // The compiler checks the Rust side of the same signatures.
    let _: unsafe extern "C" fn(*const StreamRegistry, u64, *mut u8, usize, *mut usize) -> i32 =
        rq_stream_read;
    let _: unsafe extern "C" fn(*const StreamRegistry, u64, *const u8, usize, *mut usize) -> i32 =
        rq_stream_write;
    let _: unsafe extern "C" fn(*const StreamRegistry, u64) -> i32 = rq_stream_close;
    let _: unsafe extern "C" fn(*const StreamRegistry, u64, *mut usize) -> i32 =
        rq_stream_available;
}

/// The `Safety:` lines of the comment right above the declaration of
/// `name`, without the prefix and the final period.
fn header_safety(name: &str) -> Vec<String> {
    let at = HEADER
        .find(&format!("int32_t {name}("))
        .expect("declaration");
    let before = &HEADER[..at];
    let start = before.rfind("/*").unwrap();
    let end = before.rfind("*/").unwrap();
    assert!(end > start, "a comment right above {name}");
    assert!(before[end + 2..].trim().is_empty(), "nothing between");
    before[start..end + 2]
        .lines()
        .filter_map(|l| {
            l.trim_start_matches([' ', '/', '*'])
                .strip_prefix("Safety: ")
        })
        .map(|l| l.trim_end_matches(" */").trim_end_matches('.').to_owned())
        .collect()
}

/// The bullets of the `# Safety` section of the export `name`, without the
/// backticks and the final period.
fn rust_safety(name: &str) -> Vec<String> {
    let at = SOURCE
        .find(&format!("pub unsafe extern \"C\" fn {name}("))
        .expect("export");
    let before = &SOURCE[..at];
    let section = before.rfind("/// # Safety").expect("a # Safety section");
    before[section..]
        .lines()
        .filter_map(|l| l.strip_prefix("/// - "))
        .map(|l| l.replace('`', "").trim_end_matches('.').to_owned())
        .collect()
}

/// Review L-5: each pointer contract of a `# Safety` section is in the
/// header above the same function, word for word (without the backticks),
/// and the header has no other one.
#[test]
fn ffi_header_pointer_contracts_equal_the_safety_sections() {
    for name in EXPORTS {
        let rust = rust_safety(name);
        assert!(!rust.is_empty(), "{name} has a pointer contract");
        assert_eq!(header_safety(name), rust, "{name}");
    }
    assert_eq!(rust_safety("rq_stream_close").len(), 1);
    assert_eq!(rust_safety("rq_stream_read").len(), 6);
    assert_eq!(rust_safety("rq_stream_write").len(), 6);
    assert_eq!(rust_safety("rq_stream_available").len(), 3);
    let safety_lines = HEADER.matches("Safety: ").count();
    assert_eq!(safety_lines, 16, "no Safety line outside the four comments");
}

/// Every export of the Rust source has a `# Safety` section, and every
/// `unsafe fn` too.
#[test]
fn ffi_header_every_unsafe_fn_has_a_safety_section() {
    let unsafe_fns = SOURCE.matches("unsafe fn ").count() + SOURCE.matches("unsafe extern").count();
    assert_eq!(unsafe_fns, 5, "four exports and `put`");
    assert_eq!(SOURCE.matches("/// # Safety").count(), unsafe_fns);
}

#[test]
fn ffi_header_abi_version_matches_control() {
    use rivqen_ffi::control::{RQ_ABI_LEGACY_BIT, RQ_ABI_VERSION_BASE};
    assert_eq!(
        HEADER
            .lines()
            .filter(|s| s.starts_with("#define RQ_ABI_"))
            .collect::<Vec<_>>(),
        [
            format!("#define RQ_ABI_VERSION_BASE ({RQ_ABI_VERSION_BASE}u)"),
            format!("#define RQ_ABI_LEGACY_BIT ({RQ_ABI_LEGACY_BIT:#x}u)"),
        ]
    );
}
