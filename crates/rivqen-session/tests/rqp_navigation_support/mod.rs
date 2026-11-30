// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Inputs of the tests of the RQP navigation (WP-08 S3 T-01): the
//! configuration of the client fixtures, snapshots and bodies of the RQP
//! client fixtures, and a response view with neutral facts.
//!
//! Each test binary uses a part of these helpers.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use rivqen_cache::header::CacheControl;
use rivqen_cache::key::Partition;
use rivqen_cache::partition::Credentials;
use rivqen_cache::txn::EntryVersion;
use rivqen_diff::rqp::PatchLimits;
use rivqen_integrity::b64u_encode;
use rivqen_model::http::FieldLine;
use rivqen_model::ids::PartitionId;
use rivqen_model::limits::ResourceLimits;
use rivqen_proto::types::{Nonce, SnapshotMeta};
use rivqen_session::rqp::navigation::plan_request;
use rivqen_session::rqp::types::{Build, RequestPlan, ResponseView, RqpConfig, StoredRqp};
use rivqen_template::rqp::split_rqp;
use rivqen_testkit::fixtures::Fixture;
use rivqen_testkit::rqp_client;
use rivqen_url::ParsedUrl;
use sha2::{Digest, Sha256};

/// The request URL of the fixtures.
pub const URL: &str = "https://shop.example.com/catalog";
/// The public origin of the fixtures.
pub const ORIGIN: &str = "https://shop.example.com";
/// The partition of the request.
pub const P: PartitionId = PartitionId::from_bytes([1; 32]);
/// Another partition.
pub const Q: PartitionId = PartitionId::from_bytes([2; 32]);
/// The default nonce of the fixtures (the bytes 00 to 0F).
pub const NONCE_TEXT: &str = "AAECAwQFBgcICQoLDA0ODw";

/// The configuration of the client fixtures: the allowlist is the public
/// origin, a release build, the `public` partition off, no authenticated
/// cache, the default client limits.
pub fn config() -> RqpConfig {
    RqpConfig {
        allowlist: vec![ORIGIN.to_owned()],
        build: Build::Release,
        allow_http: false,
        public_enabled: false,
        public_origins: Vec::new(),
        authenticated_cache: false,
        limits: PatchLimits::try_from(&ResourceLimits::default()).unwrap(),
    }
}

/// The configuration with the `public` partition on and the public origin
/// declared public.
pub fn public_config() -> RqpConfig {
    RqpConfig {
        public_enabled: true,
        public_origins: vec![ORIGIN.to_owned()],
        ..config()
    }
}

/// A URL that `rivqen_url::parse` accepts.
pub fn url(text: &str) -> ParsedUrl {
    rivqen_url::parse(text).unwrap_or_else(|e| panic!("{text}: {e}"))
}

/// A client fixture of the ledger.
pub fn fixture(id: &str) -> &'static Fixture {
    rqp_client::client_fixture(id).unwrap_or_else(|e| panic!("{id}: {e}"))
}

/// The response body of a client fixture.
pub fn body(id: &str) -> Vec<u8> {
    fixture(id)
        .response_body
        .clone()
        .unwrap_or_else(|| panic!("{id}: no response body"))
}

/// The response field lines of a client fixture.
pub fn fields(id: &str) -> Vec<FieldLine> {
    fixture(id).client_response().unwrap().headers
}

/// The status of the response of a client fixture.
pub fn status(id: &str) -> u16 {
    fixture(id).client_response().unwrap().status
}

/// The request field lines of a client fixture.
pub fn request_lines(id: &str) -> Vec<FieldLine> {
    fixture(id).expected_request().unwrap().headers
}

/// The nonce of the context of a client fixture.
pub fn nonce_of(id: &str) -> Nonce {
    let text = fixture(id).client_context_data().unwrap().nonce.unwrap();
    rqp_client::nonce(&text).unwrap()
}

/// The default nonce of the fixtures.
pub fn nonce() -> Nonce {
    rqp_client::nonce(NONCE_TEXT).unwrap()
}

/// The snapshot S of the context of a client fixture in `partition`, with
/// U of the request URL. The values come from the markup analysis of the
/// page; the test checks them against the values of the fixture.
pub fn snapshot(id: &str, partition: Partition) -> StoredRqp {
    let fixture = fixture(id);
    let data = fixture.client_context_data().unwrap().snapshot.unwrap();
    let page = fixture
        .page
        .clone()
        .unwrap_or_else(|| panic!("{id}: no client page"));
    let (policy, limits) = rqp_client::members(&data.members).unwrap();
    let analysis = split_rqp(&page, config().limits.template()).unwrap();
    let meta = SnapshotMeta {
        template_revision: analysis.template_revision,
        page_revision: analysis.page_revision(policy.as_ref(), limits.as_ref()),
        blocks: analysis
            .blocks
            .iter()
            .map(|b| b.descriptor.clone())
            .collect(),
        policy,
        limits,
    };
    assert_eq!(meta, rqp_client::snapshot_meta(&data).unwrap(), "{id}");
    StoredRqp {
        partition,
        url: URL.to_owned(),
        original: page,
        analysis,
        meta,
        version: EntryVersion(7),
        stored_cache_control: CacheControl::default(),
    }
}

/// The plan of a request to [`URL`] in [`P`] with the configuration of the
/// fixtures.
pub fn plan(snapshot: Option<&StoredRqp>, nonce: Option<Nonce>, fallback: bool) -> RequestPlan {
    plan_request(&config(), &url(URL), P, snapshot, nonce, fallback)
}

/// A response to [`URL`] with neutral facts: no redirect, every field seen,
/// no credentials, no partition change.
pub fn view<'a>(status: u16, fields: &'a [FieldLine], body: &'a [u8]) -> ResponseView<'a> {
    ResponseView {
        final_url: URL,
        redirected: false,
        status,
        fields,
        body,
        fields_visible: true,
        credentials: Credentials::Absent,
        partition_changed: false,
    }
}

/// Field lines from name and value pairs.
pub fn lines(pairs: &[(&str, &str)]) -> Vec<FieldLine> {
    pairs.iter().map(|(n, v)| FieldLine::new(*n, *v)).collect()
}

/// The text `B64U(SHA-256(bytes))` of a fixture result.
pub fn sha256_b64u(bytes: &[u8]) -> String {
    b64u_encode(&Sha256::digest(bytes))
}

/// A string member of the `result.snapshot` of a client fixture.
pub fn expected_snapshot_member(id: &str, member: &str) -> String {
    let result = fixture(id).client_result().unwrap();
    result
        .snapshot
        .and_then(|s| s.get(member).and_then(|v| v.as_str().map(str::to_owned)))
        .unwrap_or_else(|| panic!("{id}: result.snapshot.{member}"))
}
