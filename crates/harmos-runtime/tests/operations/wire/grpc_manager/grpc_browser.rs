/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Browser gRPC-Web, CORS Preflights, Plain HTTP Routes And Native gRPC On One Authenticated Listener.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::net::SocketAddr;

// Third Party Imports
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

// Local Imports
use super::*;
use harmos_runtime::config::GrpcWebSettings;
use harmos_runtime::grpc::authentication::bearer;
use harmos_runtime::operations::CallContext;

/* === Constants === */

const ORIGIN: &str = "https://app.example";
const WHOAMI: &str = "/fixture.web.v1.Echo/Whoami";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

// A Host-Owned tonic Service That Reads The Principal The Authenticator Resolved.
#[derive(Clone)]
struct Echo;

struct Whoami;

// Resolves One Opaque Device Token Per Caller.
struct Devices;

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl NamedService for Echo {
    const NAME: &'static str = "fixture.web.v1.Echo";
}

impl Service<http::Request<Body>> for Echo {
    type Response = http::Response<Body>;
    type Error = Infallible;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Infallible>> + Send>>;
    fn poll_ready(&mut self, _: &mut task::Context<'_>) -> Poll<Result<(), Infallible>> {
        Poll::Ready(Ok(()))
    }
    fn call(&mut self, request: http::Request<Body>) -> Self::Future {
        Box::pin(async move {
            let mut grpc = tonic::server::Grpc::new(tonic_prost::ProstCodec::<String, ()>::default());
            Ok(grpc.unary(Whoami, request).await)
        })
    }
}

impl tonic::server::UnaryService<()> for Whoami {
    type Response = String;
    type Future = Pin<Box<dyn Future<Output = Result<tonic::Response<String>, tonic::Status>> + Send>>;
    fn call(&mut self, request: tonic::Request<()>) -> Self::Future {
        let principal = harmos_runtime::grpc::middleware::context(&request)
            .and_then(CallContext::get::<Principal>)
            .map(|principal| principal.0.clone());
        Box::pin(async move { principal.map(tonic::Response::new).ok_or_else(|| tonic::Status::internal("no principal")) })
    }
}

impl Authenticator for Devices {
    type Principal = Principal;
    fn authenticate<'a>(&'a self, call: &'a Invocation) -> Authentication<'a, Principal> {
        Box::pin(async move {
            match bearer(call.metadata()) {
                Some(token @ ("alice" | "bob")) => Ok(Principal(token.into())),
                _ => Err(Error::Unauthenticated),
            }
        })
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn web_settings(origins: &[&str]) -> harmos_runtime::grpc::Settings {
    let mut settings = settings();
    settings.web = Some(GrpcWebSettings {
        origins: origins.iter().map(|origin| (*origin).to_owned()).collect(),
        request_headers: vec!["x-device".into()],
        response_headers: Vec::new(),
        preflight_max_age: Duration::from_secs(600),
    });
    settings
}

async fn health(request: http::Request<Body>) -> Result<http::Response<String>, Infallible> {
    let mut response = http::Response::new(String::new());
    match request.uri().path() {
        "/healthz" => *response.body_mut() = "ok".into(),
        _ => *response.status_mut() = http::StatusCode::NOT_FOUND,
    }
    Ok(response)
}

// Sends One HTTP/1.1 Request And Returns The Lowercased Head And The De-Chunked Body.
async fn exchange(address: SocketAddr, head: &str, body: &[u8]) -> (String, Vec<u8>) {
    send(tokio::net::TcpStream::connect(address).await.unwrap(), address, head, body).await
}

async fn send(mut stream: impl AsyncRead + AsyncWrite + Unpin, address: SocketAddr, head: &str, body: &[u8]) -> (String, Vec<u8>) {
    let request = format!("{head}Host: {address}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    stream.write_all(request.as_bytes()).await.unwrap();
    stream.write_all(body).await.unwrap();
    let mut response = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut response)).await.unwrap().unwrap();
    let split = response.windows(4).position(|window| window == b"\r\n\r\n").expect("complete HTTP head");
    let head = String::from_utf8(response[..split].to_vec()).unwrap().to_ascii_lowercase();
    let mut body = response[split + 4..].to_vec();
    if head.contains("transfer-encoding: chunked") {
        let mut chunks = Vec::new();
        let mut rest = body.as_slice();
        loop {
            let line = rest.windows(2).position(|window| window == b"\r\n").unwrap();
            let size = usize::from_str_radix(std::str::from_utf8(&rest[..line]).unwrap().trim(), 16).unwrap();
            if size == 0 {
                break;
            }
            chunks.extend_from_slice(&rest[line + 2..line + 2 + size]);
            rest = &rest[line + 4 + size..];
        }
        body = chunks;
    }
    (head, body)
}

// The gRPC Status A gRPC-Web Response Carries In Its Headers Or Its Trailer Frame.
fn grpc_status(head: &str, body: &[u8]) -> Option<u32> {
    let text = format!("{head}\n{}", String::from_utf8_lossy(body).to_ascii_lowercase());
    let start = text.find("grpc-status:")? + "grpc-status:".len();
    text[start..].trim_start().chars().take_while(char::is_ascii_digit).collect::<String>().parse().ok()
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix(':')).map(str::trim)
}

// Opens A TLS Session Offering Only HTTP/1.1, As Many Health Probes Do.
async fn http1_tls(
    address: SocketAddr, certificate: &rcgen::CertifiedKey<rcgen::KeyPair>,
) -> std::io::Result<tokio_rustls::client::TlsStream<tokio::net::TcpStream>> {
    let mut roots = rustls::RootCertStore::empty();
    roots.add(certificate.cert.der().clone()).unwrap();
    let mut config = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    let socket = tokio::net::TcpStream::connect(address).await?;
    let name = rustls::pki_types::ServerName::try_from("localhost").unwrap();
    tokio_rustls::TlsConnector::from(Arc::new(config)).connect(name, socket).await
}

async fn whoami(channel: tonic::transport::Channel, token: Option<&str>) -> Result<String, tonic::Status> {
    let mut client = tonic::client::Grpc::new(channel);
    client.ready().await.map_err(|_| tonic::Status::unavailable("channel"))?;
    let mut request = tonic::Request::new(());
    if let Some(token) = token {
        request.metadata_mut().insert("authorization", format!("Bearer {token}").parse().unwrap());
    }
    let path = http::uri::PathAndQuery::from_static(WHOAMI);
    Ok(client.unary(request, path, tonic_prost::ProstCodec::<(), String>::default()).await?.into_inner())
}

/* === Tests === */

#[tokio::test]
async fn browsers_and_plain_routes_share_the_authenticated_listener() {
    let runtime = crate::support::app::start::<App>((), (), |_| {}).await.unwrap();
    runtime.grpc().register_middleware(Arc::new(Authenticate::new(Arc::new(Devices)))).unwrap();
    runtime.grpc().register_service(Echo).unwrap();
    runtime.grpc().register_http_service(tower::service_fn(health)).unwrap();
    assert!(matches!(runtime.grpc().register_http_service(tower::service_fn(health)), Err(Error::AlreadyRegistered { .. })));
    assert!(matches!(runtime.grpc().attach(web_settings(&["*"])).await, Err(Error::InvalidInput { .. })));
    let attached = runtime.grpc().attach(web_settings(&[ORIGIN])).await.unwrap();
    let address = attached.local_addr();
    let frame = [0u8; 5];

    // gRPC-Web Calls Reach Host Services With The Resolved Principal And A CORS Grant.
    let call = |credentials: &str| {
        format!("POST {WHOAMI} HTTP/1.1\r\nOrigin: {ORIGIN}\r\nContent-Type: application/grpc-web+proto\r\nX-Grpc-Web: 1\r\n{credentials}")
    };
    let (head, body) = exchange(address, &call("Authorization: Bearer alice\r\n"), &frame).await;
    assert!(head.starts_with("http/1.1 200"), "{head}");
    assert_eq!(header(&head, "access-control-allow-origin"), Some(ORIGIN));
    assert!(header(&head, "content-type").is_some_and(|value| value.starts_with("application/grpc-web")), "{head}");
    assert_eq!(grpc_status(&head, &body), Some(0));
    assert!(body.windows(5).any(|window| window == b"alice"));

    // Missing Credentials Settle As gRPC-Web Unauthenticated Rather Than An HTTP Failure.
    let (head, body) = exchange(address, &call(""), &frame).await;
    assert!(head.starts_with("http/1.1 200"), "{head}");
    assert_eq!(grpc_status(&head, &body), Some(tonic::Code::Unauthenticated as u32));

    // Preflights Are Answered Without Credentials, Only For Listed Origins.
    let preflight = |origin: &str| {
        format!(
            "OPTIONS {WHOAMI} HTTP/1.1\r\nOrigin: {origin}\r\nAccess-Control-Request-Method: POST\r\nAccess-Control-Request-Headers: authorization,content-type,x-grpc-web,x-device\r\n"
        )
    };
    let (head, _) = exchange(address, &preflight(ORIGIN), &[]).await;
    assert!(head.starts_with("http/1.1 200"), "{head}");
    assert_eq!(header(&head, "access-control-allow-origin"), Some(ORIGIN));
    assert!(header(&head, "access-control-allow-headers").is_some_and(|value| value.contains("x-device")), "{head}");
    let (head, _) = exchange(address, &preflight("https://elsewhere.example"), &[]).await;
    assert_eq!(header(&head, "access-control-allow-origin"), None, "{head}");

    // Plain HTTP Routes Bypass gRPC Middleware And Keep Their Own Statuses.
    let (head, body) = exchange(address, "GET /healthz HTTP/1.1\r\n", &[]).await;
    assert!(head.starts_with("http/1.1 200"), "{head}");
    assert_eq!(body, b"ok");
    let (head, _) = exchange(address, "GET /missing HTTP/1.1\r\n", &[]).await;
    assert!(head.starts_with("http/1.1 404"), "{head}");

    // Native HTTP/2 gRPC Shares The Same Authenticator.
    let channel = tonic::transport::Endpoint::from_shared(format!("http://{address}")).unwrap().connect().await.unwrap();
    assert_eq!(whoami(channel.clone(), Some("bob")).await.unwrap(), "bob");
    assert_eq!(whoami(channel.clone(), None).await.unwrap_err().code(), tonic::Code::Unauthenticated);
    assert_eq!(whoami(channel, Some("mallory")).await.unwrap_err().code(), tonic::Code::Unauthenticated);

    attached.detach().await.unwrap();
}

#[tokio::test]
async fn reloadable_tls_offers_http1_only_to_listeners_with_plain_routes() {
    let key = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let certificate = || {
        harmos_runtime::grpc::ServerCertificate::from_pem(key.cert.pem().as_bytes(), key.signing_key.serialize_pem().as_bytes()).unwrap()
    };

    // An axum Router Registers As The Plain HTTP Service And Answers Over TLS HTTP/1.1.
    let routed = crate::support::app::start::<App>((), (), |_| {}).await.unwrap();
    routed.grpc().register_http_service(tonic::service::Routes::default().into_axum_router()).unwrap();
    let attached = routed.grpc().attach_with_certificate(settings(), certificate(), Duration::from_secs(2)).await.unwrap();
    let address = attached.local_addr();
    let stream = http1_tls(address, &key).await.unwrap();
    assert_eq!(stream.get_ref().1.alpn_protocol(), Some(&b"http/1.1"[..]));
    // tonic's Empty Router Falls Back To gRPC Unimplemented, Proving The Request Reached The Registered Router.
    let (head, _) = send(stream, address, "GET /healthz HTTP/1.1\r\n", &[]).await;
    assert!(head.starts_with("http/1.1 200") && head.contains("grpc-status: 12"), "{head}");
    attached.detach().await.unwrap();

    // Native-Only Listeners Keep Negotiating HTTP/2 Alone.
    let native = crate::support::app::start::<App>((), (), |_| {}).await.unwrap();
    let attached = native.grpc().attach_with_certificate(settings(), certificate(), Duration::from_secs(2)).await.unwrap();
    assert!(http1_tls(attached.local_addr(), &key).await.is_err());
    attached.detach().await.unwrap();
}
