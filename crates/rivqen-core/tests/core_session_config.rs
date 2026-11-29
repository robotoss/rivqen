// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! `Engine::new` and the origin lists of `ProtocolConfig` (WP-08 S4, T-03;
//! negotiation section 6.1 rule 1: H-69, H-70, DL-041, DL-042).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use rivqen_core::config::{
    ConfigError, Engine, EngineConfig, OriginError, OriginList, OriginReason,
};
use rivqen_model::error::ErrorCode;
use rivqen_model::limits::{Limit, ResourceLimits};

/// A configuration with `entries` in the RQP allowlist.
fn with_allowlist(entries: &[&str]) -> EngineConfig {
    let mut config = EngineConfig::default();
    config.protocols.rqp_allowlist = entries.iter().map(|e| (*e).to_owned()).collect();
    config
}

fn refused(config: EngineConfig) -> OriginError {
    let error = Engine::new(config).unwrap_err();
    assert_eq!(error.code(), ErrorCode::ConfigInvalid);
    assert!(ConfigError::of(&error).is_none());
    *OriginError::of(&error).expect("the cause is an OriginError")
}

#[test]
fn core_session_config_serialized_origins_pass() {
    let entries = [
        "https://shop.example.com",
        "https://shop.example.com:8443",
        "http://localhost:8080",
        "https://127.0.0.1",
        "https://[::1]",
    ];
    let mut config = with_allowlist(&entries);
    config.protocols.public_origins = vec!["https://cdn.example.com".to_owned()];
    #[cfg(feature = "legacy")]
    {
        config.protocols.legacy_origins = vec!["https://old.example.com".to_owned()];
    }
    let engine = Engine::new(config).unwrap();
    assert_eq!(engine.config().protocols.rqp_allowlist.len(), entries.len());
}

#[test]
fn core_session_config_each_bad_entry_is_refused_with_its_reason() {
    let cases = [
        ("https://Shop.example.com", OriginReason::NotOrigin),
        ("https://shop.example.com:443", OriginReason::NotOrigin),
        ("http://shop.example.com:80", OriginReason::NotOrigin),
        ("https://shop.example.com/", OriginReason::NotOrigin),
        ("https://shop.example.com/catalog", OriginReason::NotOrigin),
        ("https://shop.example.com?q=1", OriginReason::NotOrigin),
        ("https://user@shop.example.com", OriginReason::UserInfo),
        ("https://user:pass@shop.example.com", OriginReason::UserInfo),
        ("https://faß.example", OriginReason::Host),
        ("https://xn--fa-hia.example", OriginReason::Host),
        ("*", OriginReason::Wildcard),
        ("https://*.example.com", OriginReason::Wildcard),
        ("shop.example.com", OriginReason::NotUrl),
        ("", OriginReason::NotUrl),
        ("ftp://shop.example.com", OriginReason::Scheme),
        ("wss://shop.example.com", OriginReason::Scheme),
    ];
    for (entry, reason) in cases {
        let error = refused(with_allowlist(&["https://ok.example.com", entry]));
        assert_eq!(error.list(), OriginList::RqpAllowlist, "{entry}");
        assert_eq!(error.index(), 1, "{entry}");
        assert_eq!(error.reason(), reason, "{entry}");
    }
}

#[test]
fn core_session_config_the_error_never_holds_the_entry() {
    let entry = "https://PLANTED:secret@shop.example.com";
    let error = Engine::new(with_allowlist(&[entry])).unwrap_err();
    let cause = *OriginError::of(&error).unwrap();
    for text in [
        error.to_string(),
        format!("{error:?}"),
        cause.to_string(),
        format!("{cause:?}"),
    ] {
        assert!(!text.contains("PLANTED"), "{text}");
        assert!(!text.contains("secret"), "{text}");
    }
    assert_eq!(
        cause.to_string(),
        "entry 0 of rqp_allowlist is refused: it has user information"
    );
}

#[test]
fn core_session_config_every_list_is_checked() {
    let mut config = EngineConfig::default();
    config.protocols.public_origins = vec![
        "https://cdn.example.com".to_owned(),
        "https://cdn.example.com/".to_owned(),
    ];
    let error = refused(config);
    assert_eq!(error.list(), OriginList::PublicOrigins);
    assert_eq!(error.index(), 1);
    assert_eq!(error.reason(), OriginReason::NotOrigin);
}

#[cfg(feature = "legacy")]
#[test]
fn core_session_config_legacy_origins_are_checked() {
    let mut config = EngineConfig::default();
    config.protocols.legacy_origins = vec!["https://OLD.example.com".to_owned()];
    let error = refused(config);
    assert_eq!(error.list(), OriginList::LegacyOrigins);
    assert_eq!(error.index(), 0);
}

#[test]
fn core_session_config_first_refused_entry_wins_in_list_order() {
    let mut config = with_allowlist(&["https://a.example.com", "https://B.example.com"]);
    config.protocols.public_origins = vec!["*".to_owned()];
    let error = refused(config);
    assert_eq!(error.list(), OriginList::RqpAllowlist);
    assert_eq!(error.index(), 1);
}

#[test]
fn core_session_config_limits_are_checked_before_the_origins() {
    let limits = ResourceLimits {
        max_active_sessions: 0,
        ..ResourceLimits::default()
    };
    let mut config = EngineConfig::new(limits);
    config.protocols.rqp_allowlist = vec!["*".to_owned()];
    let error = Engine::new(config).unwrap_err();
    assert!(OriginError::of(&error).is_none());
    assert_eq!(
        ConfigError::of(&error).unwrap().limit(),
        Limit::MaxActiveSessions
    );
}

#[test]
fn core_session_config_list_names_are_the_field_names() {
    assert_eq!(OriginList::RqpAllowlist.name(), "rqp_allowlist");
    assert_eq!(OriginList::PublicOrigins.name(), "public_origins");
    assert_eq!(OriginList::LegacyOrigins.name(), "legacy_origins");
}
