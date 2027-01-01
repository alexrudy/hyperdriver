//! Metrics emitted by hyperdriver, through the [`metrics`](https://docs.rs/metrics) facade.
//!
//! Nothing is recorded until the application installs a recorder. Install it before
//! sending or serving requests: anything which happens earlier is not counted.
//!
//! Only what has been given a name is measured, and the name becomes a label:
//!
//! - For a client, call `with_metrics` on its [`Builder`]. This
//!   measures its requests, connections and connection pool.
//! - For a server's requests, add a [`MetricsLayer`](crate::service::MetricsLayer) to its
//!   service.
//! - For a server's connections, call
//!   [`Server::with_metrics`](chateau::server::Server::with_metrics).
//!
//! The metrics for pools and server connections come from chateau, and are listed in
//! [`chateau::metrics`].
//!
//! # Labels
//!
//! No label ever holds a path, host or address. There can be any number of those, and a
//! recorder keeps every label value it has seen. Methods which are not defined by the
//! HTTP or PATCH specifications are labelled `other` for the same reason.
//!
#![cfg_attr(feature = "client", doc = "[`Builder`]: crate::client::Builder")]
#![cfg_attr(
    not(feature = "client"),
    doc = "[`Builder`]: https://docs.rs/hyperdriver/latest/hyperdriver/client/struct.Builder.html"
)]

use ::metrics::{Gauge, Unit, describe_counter, describe_gauge, describe_histogram};

pub use chateau::metrics::{set_unnamed_pools, unnamed_pools};

/// Requests which a client has finished sending.
///
/// The labels are `client`, `method`, `status` and `version`. The status is the
/// response's status code, `error` if there was no response, or `cancelled` if the
/// request was dropped before its response arrived. The version is the response's, or
/// `unknown` without one.
pub const CLIENT_REQUESTS: &str = "hyperdriver_client_requests_total";

/// Time from sending a request until the response's headers arrived, or it failed.
///
/// This is the whole call, including any time spent waiting for a connection and
/// following redirects. It doesn't include reading the response's body. The labels are
/// `client` and `method`.
pub const CLIENT_REQUEST_SECONDS: &str = "hyperdriver_client_request_seconds";

/// Requests which are waiting for the response's headers. The label is `client`.
pub const CLIENT_REQUESTS_IN_FLIGHT: &str = "hyperdriver_client_requests_in_flight";

/// Connections which a client has open, whether or not they are in use.
///
/// The labels are `client` and `version`. An HTTP/1.1 connection stops being counted
/// when it is upgraded to another protocol, such as a WebSocket.
pub const CLIENT_OPEN_CONNECTIONS: &str = "hyperdriver_client_open_connections";

/// Requests which a server has finished handling.
///
/// The labels are `server`, `method`, `status` and `version`. The status is the
/// response's status code, `error` if the service returned an error, or `cancelled` if
/// the request was dropped first, such as when the client disconnects. The version is
/// the request's.
pub const SERVER_REQUESTS: &str = "hyperdriver_server_requests_total";

/// Time from receiving a request's headers until the service returned a response.
///
/// This doesn't include sending the response's body. The labels are `server` and
/// `method`.
pub const SERVER_REQUEST_SECONDS: &str = "hyperdriver_server_request_seconds";

/// Requests for which the service has not returned a response yet. The label is `server`.
pub const SERVER_REQUESTS_IN_FLIGHT: &str = "hyperdriver_server_requests_in_flight";

/// The `version` label for an HTTP version.
pub(crate) fn version_label(version: http::Version) -> &'static str {
    match version {
        http::Version::HTTP_09 => "0.9",
        http::Version::HTTP_10 => "1.0",
        http::Version::HTTP_11 => "1.1",
        http::Version::HTTP_2 => "2",
        http::Version::HTTP_3 => "3",
        _ => "unknown",
    }
}

/// Adds one to a gauge until dropped.
///
/// It keeps the gauge it incremented, so that the same one is decremented even if the
/// recorder changes in the meantime.
#[derive(Debug)]
pub(crate) struct GaugeGuard(Gauge);

impl GaugeGuard {
    pub(crate) fn new(gauge: Gauge) -> Self {
        gauge.increment(1.0);
        Self(gauge)
    }
}

impl Drop for GaugeGuard {
    fn drop(&mut self) {
        self.0.decrement(1.0);
    }
}

/// Register descriptions and units with the current recorder, including for the metrics
/// which come from chateau.
///
/// This is optional. Call it after installing the recorder.
pub fn describe() {
    chateau::metrics::describe();

    describe_counter!(CLIENT_REQUESTS, "Requests sent, by status");
    describe_histogram!(
        CLIENT_REQUEST_SECONDS,
        Unit::Seconds,
        "Time from sending a request until the response's headers arrived"
    );
    describe_gauge!(
        CLIENT_REQUESTS_IN_FLIGHT,
        "Requests waiting for a response's headers"
    );
    describe_gauge!(CLIENT_OPEN_CONNECTIONS, "Connections a client has open");
    describe_counter!(SERVER_REQUESTS, "Requests handled, by status");
    describe_histogram!(
        SERVER_REQUEST_SECONDS,
        Unit::Seconds,
        "Time from receiving a request until the service returned a response"
    );
    describe_gauge!(
        SERVER_REQUESTS_IN_FLIGHT,
        "Requests for which the service has not returned a response yet"
    );
}
