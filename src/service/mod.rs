//! A collection of utilities for working with `Service` types and Servers.

mod error;
#[cfg(feature = "client")]
mod host;
mod http;
#[cfg(feature = "incoming")]
mod incoming;
#[cfg(feature = "metrics")]
mod metrics;
mod option;
mod timeout;

pub use self::error::{MaybeErrorFuture, PreprocessLayer, PreprocessService};
#[cfg(feature = "client")]
pub use self::host::{SetHostHeader, SetHostHeaderLayer};
#[cfg(feature = "client")]
pub use self::http::http1::{Http1ChecksLayer, Http1ChecksService};
#[cfg(feature = "client")]
pub use self::http::http2::{Http2ChecksLayer, Http2ChecksService};
pub use self::http::{HttpConnectionInfo, HttpService};
#[cfg(feature = "incoming")]
pub use self::incoming::{
    IncomingRequestLayer, IncomingRequestService, IncomingResponseLayer, IncomingResponseService,
};
#[cfg(feature = "metrics")]
pub use self::metrics::{MetricsLayer, MetricsService};
pub use self::option::{OptionLayer, OptionLayerExt, OptionService};
pub use self::timeout::{Timeout, TimeoutLayer};
pub use chateau::services::SharedService;
pub use tower::{Service, ServiceBuilder, ServiceExt, service_fn};
