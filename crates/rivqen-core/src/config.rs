// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Engine configuration and its check (core API section 1; resource-limits
//! sections 1.1 and 3). Owner: WP-05 S2 T-04; the engine and the origin
//! check: WP-08 S4 T-03 (H-161, H-69).
//!
//! [`Engine::new`] accepts a configuration only when every limit is inside
//! its safe range ([`Limit::range`]), every pair of [`Limit::NOT_ABOVE`]
//! holds, and every entry of an origin list of [`ProtocolConfig`] is its own
//! serialized origin ([`OriginError`]; negotiation section 6.1, H-69, H-70,
//! DL-041). The limit check only compares numbers: no arithmetic, no
//! allocation except the boxed cause of the error.

use core::error::Error;
use core::fmt;

use rivqen_model::context::{Context, RivqenError};
use rivqen_model::error::{ErrorCode, HasErrorCode};
use rivqen_model::limits::{Limit, ResourceLimits};
use rivqen_session::common::Deadlines;
#[cfg(feature = "legacy")]
use rivqen_session::legacy::engine::LegacyEngine;
#[cfg(feature = "legacy")]
use rivqen_session::legacy::types::LegacyConfig;
use rivqen_session::rqp::engine::{RqpEngine, RqpEngineConfig};
use rivqen_session::rqp::types::{Build, RqpConfig};
use rivqen_url::UrlError;

use crate::session::{ProtocolConfig, Sessions};

/// The operation name in the [`Context`] of a configuration error.
pub const CONFIG_OP: &str = "engine_new";

/// The configuration of an [`Engine`]. Later work packages add fields (stores,
/// trust policy); build it with [`EngineConfig::new`] or [`Default`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct EngineConfig {
    /// The resource limits (resource-limits section 1).
    pub limits: ResourceLimits,
    /// The protocol settings of the app (WP-08 S4).
    pub protocols: ProtocolConfig,
}

impl EngineConfig {
    /// A configuration with these limits.
    #[must_use]
    pub fn new(limits: ResourceLimits) -> Self {
        Self {
            limits,
            protocols: ProtocolConfig::default(),
        }
    }

    /// Checks every limit against its safe range, in the order of
    /// [`Limit::ALL`], then the pairs of [`Limit::NOT_ABOVE`]. The first
    /// failure wins.
    ///
    /// # Errors
    ///
    /// [`ConfigError`] with the limit and the kind of violation.
    pub fn check(&self) -> Result<(), ConfigError> {
        for limit in Limit::ALL {
            let value = self.limits.get(limit);
            let range = limit.range();
            if value < range.min() {
                return Err(ConfigError::new(limit, Violation::BelowMin));
            }
            if value > range.max() {
                return Err(ConfigError::new(limit, Violation::AboveMax));
            }
        }
        for (limit, bound) in Limit::NOT_ABOVE {
            if self.limits.get(limit) > self.limits.get(bound) {
                return Err(ConfigError::new(limit, Violation::Above(bound)));
            }
        }
        Ok(())
    }
}

/// How a limit breaks the rules of resource-limits section 1.1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Violation {
    /// The value is below the minimum of the range.
    BelowMin,
    /// The value is above the maximum of the range.
    AboveMax,
    /// The value is above the value of this other limit.
    Above(Limit),
    /// The value does not fit the `usize` of this target (a target with a
    /// `usize` smaller than 64 bits).
    TargetSize,
}

/// A configuration value outside its safe range. It names the limit and the
/// rule; it never holds the value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConfigError {
    limit: Limit,
    violation: Violation,
}

impl ConfigError {
    pub(crate) const fn new(limit: Limit, violation: Violation) -> Self {
        Self { limit, violation }
    }

    /// The limit that failed.
    #[must_use]
    pub const fn limit(&self) -> Limit {
        self.limit
    }

    /// The rule that failed.
    #[must_use]
    pub const fn violation(&self) -> Violation {
        self.violation
    }

    /// The configuration error inside an error of [`Engine::new`], if any.
    #[must_use]
    pub fn of(error: &RivqenError) -> Option<&Self> {
        error
            .source()
            .and_then(|cause| cause.downcast_ref::<Self>())
    }
}

impl HasErrorCode for ConfigError {
    /// `CONFIG_INVALID` (errors.md section 2, DL-158): a configuration
    /// outside the safe range is a bug of the host app; the adapter loads
    /// pages normally.
    fn code(&self) -> ErrorCode {
        ErrorCode::ConfigInvalid
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = self.limit.name();
        match self.violation {
            Violation::BelowMin => write!(f, "{name} is below its safe range"),
            Violation::AboveMax => write!(f, "{name} is above its safe range"),
            Violation::Above(bound) => write!(f, "{name} is above {}", bound.name()),
            Violation::TargetSize => write!(f, "{name} does not fit this target"),
        }
    }
}

impl Error for ConfigError {}

/// The origin list of [`ProtocolConfig`] that holds a refused entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum OriginList {
    /// [`ProtocolConfig::rqp_allowlist`].
    RqpAllowlist,
    /// [`ProtocolConfig::public_origins`].
    PublicOrigins,
    /// `ProtocolConfig::legacy_origins` (feature `legacy`).
    LegacyOrigins,
}

impl OriginList {
    /// The name of the list in the configuration.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::RqpAllowlist => "rqp_allowlist",
            Self::PublicOrigins => "public_origins",
            Self::LegacyOrigins => "legacy_origins",
        }
    }
}

/// Why an origin entry is refused (negotiation section 6.1, rule 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum OriginReason {
    /// The entry holds `*` (H-70): an exact host, never a wildcard.
    Wildcard,
    /// The URL parser refuses the text (not an absolute URL, over the size
    /// limit).
    NotUrl,
    /// The scheme is not `https` or `http` (DL-041).
    Scheme,
    /// The entry has a user name or a password (H-68).
    UserInfo,
    /// The host is absent, not ASCII, or has a punycode label: a navigation
    /// to such a host never gets a session (DL-225), so the entry can never
    /// match.
    Host,
    /// The entry is not equal to its own serialized origin (upper case, a
    /// default port, a path, a trailing `/`; H-69).
    NotOrigin,
}

impl OriginReason {
    const fn text(self) -> &'static str {
        match self {
            Self::Wildcard => "it holds a wildcard",
            Self::NotUrl => "it is not an absolute URL",
            Self::Scheme => "its scheme is not https or http",
            Self::UserInfo => "it has user information",
            Self::Host => "its host is absent, not ASCII or punycode",
            Self::NotOrigin => "it is not its own serialized origin",
        }
    }
}

/// An entry of an origin list that is not a serialized origin (H-69). It
/// names the list, the index of the entry and the reason; never the entry
/// text, which can hold a password (DL-042).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OriginError {
    list: OriginList,
    index: usize,
    reason: OriginReason,
}

impl OriginError {
    /// The list of the entry.
    #[must_use]
    pub const fn list(&self) -> OriginList {
        self.list
    }

    /// The index of the entry in its list (from 0).
    #[must_use]
    pub const fn index(&self) -> usize {
        self.index
    }

    /// The reason.
    #[must_use]
    pub const fn reason(&self) -> OriginReason {
        self.reason
    }

    /// The origin error inside an error of [`Engine::new`], if any.
    #[must_use]
    pub fn of(error: &RivqenError) -> Option<&Self> {
        error
            .source()
            .and_then(|cause| cause.downcast_ref::<Self>())
    }
}

impl HasErrorCode for OriginError {
    /// `CONFIG_INVALID` (H-69): the SDK does not start with an entry that
    /// can never match.
    fn code(&self) -> ErrorCode {
        ErrorCode::ConfigInvalid
    }
}

impl fmt::Display for OriginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "entry {} of {} is refused: {}",
            self.index,
            self.list.name(),
            self.reason.text()
        )
    }
}

impl Error for OriginError {}

/// The reason why `entry` is not a serialized origin, or `None` when it is
/// one.
fn origin_reason(entry: &str) -> Option<OriginReason> {
    if entry.contains('*') {
        return Some(OriginReason::Wildcard);
    }
    match rivqen_url::parse(entry) {
        Ok(url) if url.origin() == entry => None,
        Ok(_) => Some(OriginReason::NotOrigin),
        Err(UrlError::Scheme) => Some(OriginReason::Scheme),
        Err(UrlError::UserInfo) => Some(OriginReason::UserInfo),
        Err(UrlError::Host) => Some(OriginReason::Host),
        Err(_) => Some(OriginReason::NotUrl),
    }
}

/// The first refused entry of the lists of `protocols`, in the order
/// RQP allowlist, public origins, legacy origins.
fn check_origins(protocols: &ProtocolConfig) -> Result<(), OriginError> {
    let lists = [
        (OriginList::RqpAllowlist, &protocols.rqp_allowlist),
        (OriginList::PublicOrigins, &protocols.public_origins),
        #[cfg(feature = "legacy")]
        (OriginList::LegacyOrigins, &protocols.legacy_origins),
    ];
    for (list, entries) in lists {
        for (index, entry) in entries.iter().enumerate() {
            if let Some(reason) = origin_reason(entry) {
                return Err(OriginError {
                    list,
                    index,
                    reason,
                });
            }
        }
    }
    Ok(())
}

/// The error of [`Engine::new`] for `cause`.
fn config_error<E>(cause: E) -> RivqenError
where
    E: HasErrorCode + Error + Send + Sync + 'static,
{
    RivqenError::new(cause.code(), Context::new(CONFIG_OP)).with_source(cause)
}

/// A limit that does not fit `usize` on this target.
const fn target_size(limit: Limit) -> ConfigError {
    ConfigError::new(limit, Violation::TargetSize)
}

/// The configuration of the RQP engine (DL-234): the navigation settings of
/// [`ProtocolConfig`], the patch limits, the document limit, the session
/// bound and the deadlines of the checked limits.
fn rqp_config(config: &EngineConfig) -> Result<RqpEngineConfig, ConfigError> {
    let limits = &config.limits;
    let protocols = &config.protocols;
    let navigation = RqpConfig {
        allowlist: protocols.rqp_allowlist.clone(),
        build: protocols.build.unwrap_or(Build::Release),
        allow_http: protocols.allow_http,
        public_enabled: protocols.public_enabled,
        public_origins: protocols.public_origins.clone(),
        authenticated_cache: protocols.authenticated_cache,
        // The patch limits of `rivqen-diff` (not a dependency of this
        // crate: the type comes from the field). After the range check only
        // a value over `usize` fails.
        limits: match limits.try_into() {
            Ok(patch) => patch,
            Err(error) => return Err(target_size(error.limit())),
        },
    };
    Ok(RqpEngineConfig {
        navigation,
        max_document_bytes: usize::try_from(limits.max_document_bytes)
            .map_err(|_| target_size(Limit::MaxDocumentBytes))?,
        max_sessions: usize::try_from(limits.max_active_sessions)
            .map_err(|_| target_size(Limit::MaxActiveSessions))?,
        deadlines: Deadlines::from_limits(limits),
    })
}

/// The legacy engine of `config`, or `None` when no origin is in legacy
/// mode (feature `legacy`).
#[cfg(feature = "legacy")]
fn legacy_engine(config: &EngineConfig) -> Result<Option<LegacyEngine>, ConfigError> {
    let protocols = &config.protocols;
    if protocols.legacy_origins.is_empty() {
        return Ok(None);
    }
    let limits = &config.limits;
    let options = protocols.legacy;
    let template = match rivqen_template::limits::TemplateLimits::try_from(limits) {
        Ok(template) => template,
        Err(error) => return Err(target_size(error.limit())),
    };
    let max_body = usize::try_from(limits.max_document_bytes)
        .map_err(|_| target_size(Limit::MaxDocumentBytes))?;
    let max_sessions = usize::try_from(limits.max_active_sessions)
        .map_err(|_| target_size(Limit::MaxActiveSessions))?;
    Ok(Some(LegacyEngine::new(LegacyConfig {
        presentation: options.presentation,
        accept_diff: options.accept_diff,
        authenticated_cache: protocols.authenticated_cache,
        unavailable_time_ms: options.unavailable_time_ms,
        template,
        body: rivqen_proto_legacy::body::BodyLimits::new(
            max_body,
            rivqen_proto_legacy::body::DATA_BODY_DEPTH,
        ),
        deadlines: Deadlines::from_limits(limits),
        max_sessions,
        support_local_server: options.support_local_server,
    })))
}

/// The core engine (core API section 1, H-161): the checked configuration,
/// the RQP engine, the legacy engine (feature `legacy`) and the handles of
/// the open sessions. The session calls are in [`crate::session`].
pub struct Engine {
    pub(crate) config: EngineConfig,
    pub(crate) rqp: RqpEngine,
    /// The legacy engine (feature `legacy`); `None` when the configuration
    /// names no legacy origin.
    #[cfg(feature = "legacy")]
    pub(crate) legacy: Option<LegacyEngine>,
    pub(crate) sessions: Sessions,
}

impl fmt::Debug for Engine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut s = f.debug_struct("Engine");
        s.field("config", &self.config);
        #[cfg(feature = "legacy")]
        s.field("legacy", &self.legacy.is_some());
        s.field("sessions", &self.sessions.len())
            .finish_non_exhaustive()
    }
}

impl Engine {
    /// Makes an engine from a checked configuration.
    ///
    /// # Errors
    ///
    /// `CONFIG_INVALID` in operation [`CONFIG_OP`] when a limit is outside its
    /// safe range or does not fit this target (the cause is a
    /// [`ConfigError`], see [`ConfigError::of`]), or when an origin entry is
    /// not its own serialized origin (the cause is an [`OriginError`], see
    /// [`OriginError::of`]).
    #[expect(
        clippy::result_large_err,
        reason = "core API section 1 returns RivqenError; one call per engine"
    )]
    pub fn new(config: EngineConfig) -> Result<Self, RivqenError> {
        config.check().map_err(config_error)?;
        check_origins(&config.protocols).map_err(config_error)?;
        let rqp = RqpEngine::new(rqp_config(&config).map_err(config_error)?);
        #[cfg(feature = "legacy")]
        let legacy = legacy_engine(&config).map_err(config_error)?;
        Ok(Self {
            config,
            rqp,
            #[cfg(feature = "legacy")]
            legacy,
            sessions: Sessions::new(),
        })
    }

    /// The configuration of this engine.
    #[must_use]
    pub const fn config(&self) -> &EngineConfig {
        &self.config
    }
}
