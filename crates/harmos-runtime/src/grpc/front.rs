/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Listener Entry: CORS Outermost, Then Content-Type Dispatch To gRPC-Web, Native gRPC Or Plain HTTP Routes.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::{
    convert::Infallible,
    future::Future,
    pin::Pin,
    task::{Context, Poll},
    time::Duration,
};

// Third Party Imports
use tokio::sync::watch;
use tonic::transport::server::TlsConnectInfo;
use tonic::{
    body::Body,
    codegen::{Service, http},
};
use tower::{Layer, ServiceExt, util::BoxCloneSyncService};
use tower_http::cors::{AllowOrigin, CorsLayer};

// Local Imports
use super::connection::Info;
use super::inbound::Inbound;
use crate::config::GrpcWebSettings;
use crate::supervision::executor::InContext;
use crate::{Error, Result};

/* === Constants === */

// Request Headers Every gRPC-Web Client Sends, Plus Bearer Credentials.
const REQUEST_HEADERS: [&str; 5] = ["authorization", "content-type", "grpc-timeout", "x-grpc-web", "x-user-agent"];
// Status Headers A Browser Must Read To Settle A Call.
const RESPONSE_HEADERS: [&str; 3] = ["grpc-status", "grpc-message", "grpc-status-details-bin"];

/* === Macros === */

/* === Type Aliases === */

pub(super) type Http = BoxCloneSyncService<http::Request<Body>, http::Response<Body>, Infallible>;
type Pending = Pin<Box<dyn Future<Output = std::result::Result<http::Response<Body>, Infallible>> + Send>>;

/* === Structs === */

#[derive(Clone)]
pub(super) struct Front {
    pub(super) inbound: Inbound,
    pub(super) web: Option<tonic_web::GrpcWebService<Inbound>>,
    pub(super) http: Option<Http>,
    pub(super) clock: crate::clock::Clock,
    pub(super) timeout: Duration,
    pub(super) stopping: watch::Receiver<bool>,
}

// Listener Entry Shared By Every Connection: Plain Routes And The CORS Policy.
#[derive(Clone)]
pub(super) struct Entry {
    pub(super) http: Option<Http>,
    pub(super) cors: Option<CorsLayer>,
}

/* === Enums === */

enum Kind {
    Web,
    Grpc,
    Other,
}

/* === Traits === */

/* === Implementations === */

impl Front {
    pub(super) fn new(inbound: Inbound, web: bool, http: Option<Http>) -> Self {
        Self {
            clock: inbound.operations.clock().clone(),
            timeout: inbound.timeout,
            stopping: inbound.stopping.clone(),
            web: web.then(|| tonic_web::GrpcWebLayer::new().layer(inbound.clone())),
            inbound,
            http,
        }
    }

    // CORS Answers Preflights Before Dispatch, So Credentials Are Never Demanded Of Them.
    pub(super) fn serve(self, cors: Option<CorsLayer>) -> Http {
        match cors {
            Some(cors) => BoxCloneSyncService::new(cors.layer(self)),
            None => BoxCloneSyncService::new(self),
        }
    }
}

impl Service<http::Request<Body>> for Front {
    type Response = http::Response<Body>;
    type Error = Infallible;
    type Future = Pending;

    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<std::result::Result<(), Infallible>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, request: http::Request<Body>) -> Pending {
        match (kind(request.headers()), &self.web, &self.http) {
            (Kind::Web, Some(web), _) => Box::pin(web.clone().oneshot(request)),
            (Kind::Other, _, Some(http)) => serve_http(http.clone(), request, self.clock.clone(), self.timeout, self.stopping.clone()),
            _ => Box::pin(self.inbound.clone().oneshot(request)),
        }
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn kind(headers: &http::HeaderMap) -> Kind {
    let Some(content_type) = headers.get(http::header::CONTENT_TYPE).and_then(|value| value.to_str().ok()) else {
        return Kind::Other;
    };
    if content_type.starts_with("application/grpc-web") {
        Kind::Web
    } else if content_type.starts_with("application/grpc") {
        Kind::Grpc
    } else {
        Kind::Other
    }
}

// Plain Routes Bypass gRPC Middleware; The Listener Still Bounds Them By Its Request Timeout And Shutdown.
fn serve_http(
    http: Http, mut request: http::Request<Body>, clock: crate::clock::Clock, timeout: Duration, stopping: watch::Receiver<bool>,
) -> Pending {
    let connection = request
        .extensions()
        .get::<Info>()
        .cloned()
        .or_else(|| request.extensions().get::<TlsConnectInfo<Info>>().map(|info| info.get_ref().clone()));
    if let Some(info) = connection {
        request.extensions_mut().insert(info.tcp.clone());
    }
    let mut stopping = stopping;
    Box::pin(
        {
            let clock = clock.clone();
            async move {
                if *stopping.borrow() {
                    return Ok(status(http::StatusCode::SERVICE_UNAVAILABLE));
                }
                tokio::select! {
                    biased;
                    _ = stopping.wait_for(|stopping| *stopping) => Ok(status(http::StatusCode::SERVICE_UNAVAILABLE)),
                    _ = clock.sleep(timeout) => Ok(status(http::StatusCode::GATEWAY_TIMEOUT)),
                    response = http.oneshot(request) => response,
                }
            }
        }
        .in_clock(clock),
    )
}

fn status(code: http::StatusCode) -> http::Response<Body> {
    let mut response = http::Response::new(Body::empty());
    *response.status_mut() = code;
    response
}

pub(super) fn cors(settings: &GrpcWebSettings) -> Result<CorsLayer> {
    let invalid = |field, reason| Error::InvalidInput { field, reason };
    let origins = settings
        .origins
        .iter()
        .map(|origin| {
            let parsed = origin.parse::<http::Uri>().ok().filter(|uri| {
                matches!(uri.scheme_str(), Some("http" | "https"))
                    && uri.authority().is_some()
                    && uri.path_and_query().is_none_or(|path| path.as_str().is_empty() || path.as_str() == "/")
            });
            match parsed {
                Some(_) if !origin.ends_with('/') => http::HeaderValue::from_str(origin).ok(),
                _ => None,
            }
            .ok_or(invalid("GrpcWebSettings.origins", "each origin must be an exact scheme://host[:port] with no path"))
        })
        .collect::<Result<Vec<_>>>()?;
    let names = |defaults: &[&str], extra: &[String], field| {
        defaults
            .iter()
            .copied()
            .chain(extra.iter().map(String::as_str))
            .map(|name| http::HeaderName::from_bytes(name.as_bytes()).map_err(|_| invalid(field, "each entry must be a valid header name")))
            .collect::<Result<Vec<_>>>()
    };
    let request = names(&REQUEST_HEADERS, &settings.request_headers, "GrpcWebSettings.request_headers")?;
    let response = names(&RESPONSE_HEADERS, &settings.response_headers, "GrpcWebSettings.response_headers")?;
    Ok(CorsLayer::new()
        .allow_origin(AllowOrigin::list(origins))
        .allow_methods([http::Method::GET, http::Method::POST])
        .allow_headers(request)
        .expose_headers(response)
        .max_age(settings.preflight_max_age))
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(origins: &[&str]) -> GrpcWebSettings {
        GrpcWebSettings {
            origins: origins.iter().map(|origin| (*origin).to_owned()).collect(),
            request_headers: vec!["x-device".into()],
            response_headers: Vec::new(),
            preflight_max_age: Duration::from_secs(600),
        }
    }

    #[test]
    fn cors_accepts_only_exact_origins() {
        assert!(cors(&settings(&["https://app.example.com", "http://localhost:8080"])).is_ok());
        for origin in ["*", "null", "app.example.com", "https://app.example.com/", "https://app.example.com/path", "ftp://host"] {
            assert!(cors(&settings(&[origin])).is_err(), "{origin} must be refused");
        }
        let mut headers = settings(&["https://app.example.com"]);
        headers.request_headers = vec!["bad header".into()];
        assert!(cors(&headers).is_err());
    }

    #[test]
    fn content_type_selects_the_protocol() {
        let classify = |value: Option<&str>| {
            let mut headers = http::HeaderMap::new();
            if let Some(value) = value {
                headers.insert(http::header::CONTENT_TYPE, value.parse().unwrap());
            }
            kind(&headers)
        };
        assert!(matches!(classify(Some("application/grpc-web+proto")), Kind::Web));
        assert!(matches!(classify(Some("application/grpc-web-text")), Kind::Web));
        assert!(matches!(classify(Some("application/grpc")), Kind::Grpc));
        assert!(matches!(classify(Some("application/grpc+proto")), Kind::Grpc));
        assert!(matches!(classify(Some("application/json")), Kind::Other));
        assert!(matches!(classify(None), Kind::Other));
    }
}
