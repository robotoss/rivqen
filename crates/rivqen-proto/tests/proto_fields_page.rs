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
