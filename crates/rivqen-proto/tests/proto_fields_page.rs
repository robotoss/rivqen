// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! CL-21 shared field validation and protection (DL-263).

use proptest::prelude::*;
use rivqen_model::http::FieldLine;
use rivqen_proto::fields::page::{
    PROTECTED_FIELD_PREFIX, PROTECTED_FIELDS, is_protected_field, is_valid_field_line, page_fields,
};

#[test]
fn proto_fields_page_protects_the_full_list_in_both_views() {
    assert_eq!(PROTECTED_FIELD_PREFIX, "cross-origin-");
    for name in [
        "content-security-policy",
        "content-security-policy-report-only",
        "x-frame-options",
        "x-content-type-options",
        "permissions-policy",
        "referrer-policy",
        "strict-transport-security",
        "feature-policy",
        "origin-agent-cluster",
        "document-policy",
        "document-isolation-policy",
        "integrity-policy",
        "x-xss-protection",
        "reporting-endpoints",
    ] {
        assert!(PROTECTED_FIELDS.contains(&name));
        let upper = name.to_ascii_uppercase();
        let fields = [
            FieldLine::new("Connection", &upper),
            FieldLine::new(&upper, "policy"),
        ];
        for etag in [None, Some(upper.as_str())] {
            assert_eq!(page_fields(&fields, etag), [FieldLine::new(name, "policy")]);
        }
    }
}

#[test]
fn proto_fields_page_connection_drops_only_unprotected_extensions() {
    assert!(!is_protected_field("X-Hop"));
    let fields = [
        FieldLine::new("Connection", "X-Hop, Content-Type, Cross-Origin-Example"),
        FieldLine::new("x-hop", "local"),
        FieldLine::new("Content-Type", "text/html"),
        FieldLine::new("Cross-Origin-Example", "policy"),
    ];
    let policy = FieldLine::new("cross-origin-example", "policy");
    assert_eq!(
        page_fields(&fields, Some("etag")),
        [FieldLine::new("content-type", "text/html"), policy.clone()]
    );
    assert_eq!(page_fields(&fields, None), [policy]);
}

#[test]
fn proto_fields_page_rejects_non_token_names_even_with_valid_values() {
    for name in ["", "bad name", "bad:name"] {
        let line = FieldLine::new(name, "valid");
        assert!(!is_valid_field_line(&line));
        assert_eq!(page_fields(&[line], None), []);
    }
}

#[test]
fn proto_fields_page_values_allow_space_and_only_htab_among_controls() {
    for byte in (0u8..=0x20).chain([0x7f]) {
        let line = FieldLine::new("x-test", format!("a{}b", char::from(byte)));
        let allowed = matches!(byte, b' ' | b'\t');
        assert_eq!(is_valid_field_line(&line), allowed, "{byte:#x}");
        assert_eq!(
            page_fields(&[line], None).len(),
            usize::from(allowed),
            "{byte:#x}"
        );
    }
}

proptest! {
    #[test]
    fn proto_fields_page_prop_validation_ignores_ascii_case(name in any::<String>(), value in any::<String>()) {
        let upper = FieldLine::new(name.to_ascii_uppercase(), value.to_ascii_uppercase());
        prop_assert_eq!(is_valid_field_line(&FieldLine::new(name, value)), is_valid_field_line(&upper));
    }

    #[test]
    fn proto_fields_page_prop_protection_ignores_ascii_case(
        name in prop_oneof![any::<String>(), "cross-origin-.*", proptest::sample::select(PROTECTED_FIELDS.to_vec()).prop_map(String::from)]
    ) {
        prop_assert_eq!(is_protected_field(&name), is_protected_field(&name.to_ascii_uppercase()));
    }
}
