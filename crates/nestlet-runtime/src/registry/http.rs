//! One-shot HTTP/1.1 GETs with explicit trust decisions per hop: where credentials may go,
//! which roots apply, and whether the destination address must be public.

use crate::host_grpc::reason::{self, ErrorReason};
use std::{
    io,
    net::{IpAddr, SocketAddr},
    time::Duration,
};

use http_body_util::{BodyExt, Empty};
use hyper::{
    Request, Response, Uri,
    body::{Bytes, Incoming},
    header,
};
use hyper_util::rt::TokioIo;
use rustls_pki_types::ServerName;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpStream,
    time::timeout,
};
use tokio_rustls::TlsConnector;

use super::policy::{Registries, Registry};

const CONNECT: Duration = Duration::from_secs(10);
const HEADERS: Duration = Duration::from_secs(30);
const IDLE: Duration = Duration::from_secs(30);
const MAX_REDIRECTS: usize = 5;

pub(super) fn unavailable(text: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::ConnectionAborted, text.into())
}

fn denied(text: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, text.into())
}

pub(super) fn origin(uri: &Uri) -> Option<(bool, String, u16)> {
    let https = match uri.scheme_str()? {
        "https" => true,
        "http" => false,
        _ => return None,
    };
    let host = uri.host()?.to_ascii_lowercase();
    Some((
        https,
        host,
        uri.port_u16().unwrap_or(if https { 443 } else { 80 }),
    ))
}

/// Whether `ip` is a public unicast address. Used for destinations the policy did not name.
fn is_global(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => {
            let o = a.octets();
            !(a.is_private()
                || a.is_loopback()
                || a.is_link_local()
                || a.is_unspecified()
                || a.is_broadcast()
                || a.is_documentation()
                || a.is_multicast()
                || o[0] == 0
                || (o[0] == 100 && o[1] & 0xc0 == 64)
                || o[0] >= 240)
        }
        IpAddr::V6(a) => {
            let first = a.segments()[0];
            !(a.is_loopback()
                || a.is_unspecified()
                || a.is_multicast()
                || first & 0xfe00 == 0xfc00
                || first & 0xffc0 == 0xfe80
                || a.to_ipv4_mapped()
                    .is_some_and(|v4| !is_global(IpAddr::V4(v4))))
        }
    }
}

async fn exchange<S>(stream: S, request: Request<Empty<Bytes>>) -> io::Result<Response<Incoming>>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|_| unavailable("registry handshake failed"))?;
    tokio::spawn(async move {
        let _ = connection.await;
    });
    timeout(HEADERS, sender.send_request(request))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "registry did not answer in time"))?
        .map_err(|_| unavailable("registry request failed"))
}

/// One request, without redirects.
async fn request(
    uri: &Uri,
    headers: &[(&str, &str)],
    tls: &std::sync::Arc<rustls::ClientConfig>,
    vet_address: bool,
) -> io::Result<Response<Incoming>> {
    let (https, host, port) = origin(uri).ok_or_else(|| denied("the URL is not http(s)"))?;
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let addresses: Vec<SocketAddr> = timeout(CONNECT, tokio::net::lookup_host((bare, port)))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "name resolution timed out"))?
        .map_err(|_| unavailable("the registry host does not resolve"))?
        .collect();
    let mut stream = None;
    for address in addresses
        .iter()
        .filter(|a| !vet_address || is_global(a.ip()))
    {
        if let Ok(Ok(connected)) = timeout(CONNECT, TcpStream::connect(address)).await {
            stream = Some(connected);
            break;
        }
    }
    let Some(stream) = stream else {
        return Err(
            if vet_address && !addresses.is_empty() && addresses.iter().all(|a| !is_global(a.ip()))
            {
                denied("a redirect pointed at a non-public address")
            } else {
                unavailable("could not connect to the registry")
            },
        );
    };
    let mut builder = Request::get(uri.path_and_query().map_or("/", |p| p.as_str()))
        .header(
            header::HOST,
            uri.authority().map_or(host.clone(), |a| a.to_string()),
        )
        .header(header::USER_AGENT, "nestlet")
        .header(header::ACCEPT_ENCODING, "identity");
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = builder.body(Empty::new()).map_err(io::Error::other)?;
    if https {
        let name = ServerName::try_from(bare.to_owned())
            .map_err(|_| denied("the registry host is not a valid TLS name"))?;
        let secured = timeout(
            CONNECT,
            TlsConnector::from(tls.clone()).connect(name, stream),
        )
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "TLS handshake timed out"))?
        .map_err(|_| unavailable("the registry's certificate was not accepted"))?;
        exchange(secured, request).await
    } else {
        exchange(stream, request).await
    }
}

/// GET `uri`, following redirects. `authorization` goes only to the origin of `uri` itself,
/// never to a redirect target; targets other than the registry and its token hosts must be
/// HTTPS on public addresses and are verified against the public roots.
pub(super) async fn get(
    registries: &Registries,
    home: &Registry,
    uri: Uri,
    accept: Option<&str>,
    authorization: Option<&str>,
) -> io::Result<Response<Incoming>> {
    let first = origin(&uri).ok_or_else(|| denied("the URL is not http(s)"))?;
    let mut uri = uri;
    for _ in 0..=MAX_REDIRECTS {
        let here = origin(&uri).ok_or_else(|| denied("the URL is not http(s)"))?;
        let named = home.names(&here);
        if !named && !here.0 {
            return Err(denied(
                "a redirect left the approved registries over plain HTTP",
            ));
        }
        let mut headers: Vec<(&str, &str)> = Vec::new();
        if let Some(accept) = accept {
            headers.push(("accept", accept));
        }
        if let Some(value) = authorization.filter(|_| here == first) {
            headers.push(("authorization", value));
        }
        let tls = if named {
            &home.tls
        } else {
            &registries.public_tls
        };
        let response = request(&uri, &headers, tls, !named).await?;
        if !matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
            return Ok(response);
        }
        let location = response
            .headers()
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| unavailable("a redirect without a location"))?;
        let target: Uri = if location.starts_with('/') {
            let mut parts = uri.clone().into_parts();
            parts.path_and_query = Some(location.parse().map_err(|_| unavailable("bad redirect"))?);
            Uri::from_parts(parts).map_err(|_| unavailable("bad redirect"))?
        } else {
            location.parse().map_err(|_| unavailable("bad redirect"))?
        };
        uri = target;
    }
    Err(unavailable("too many redirects"))
}

/// GET `url` and hand every piece of the body to `sink`. The URL's own host is the only one
/// trusted with plain HTTP (when the URL is `http`) and with its own roots; redirects follow
/// the same rules as a registry's (HTTPS on public addresses). `authorization` is not sent to a
/// redirect target. A status other than 200 fails.
pub(crate) async fn download(
    url: &str,
    authorization: Option<&str>,
    mut sink: impl FnMut(&[u8]) -> io::Result<()>,
) -> io::Result<()> {
    let uri: Uri = url.parse().map_err(|_| denied("the URL is not valid"))?;
    let (https, host, port) = origin(&uri).ok_or_else(|| denied("the URL is not http(s)"))?;
    let name = if uri.port().is_some() {
        format!("{host}:{port}")
    } else {
        host
    };
    let registries = Registries::new(&[super::RegistryPolicy {
        name: name.clone(),
        endpoint: None,
        insecure_http: !https,
        ca_file: None,
        username: None,
        password_file: None,
        token_hosts: Vec::new(),
    }])?;
    let home = registries
        .find(&name)
        .ok_or_else(|| denied("the URL host is not a valid name"))?;
    let mut response = get(&registries, home, uri, None, authorization).await?;
    if response.status().as_u16() != 200 {
        return Err(unavailable(format!("HTTP status {}", response.status())));
    }
    while let Some(chunk) = next_chunk(response.body_mut()).await? {
        sink(&chunk)?;
    }
    Ok(())
}

/// The next piece of a body, or `None` at its end.
pub(super) async fn next_chunk(body: &mut Incoming) -> io::Result<Option<Bytes>> {
    loop {
        match timeout(IDLE, body.frame()).await {
            Err(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the registry stalled",
                ));
            }
            Ok(None) => return Ok(None),
            Ok(Some(Err(_))) => return Err(unavailable("the registry connection broke")),
            Ok(Some(Ok(frame))) => {
                if let Ok(data) = frame.into_data() {
                    return Ok(Some(data));
                }
            }
        }
    }
}

/// A whole body of at most `limit` bytes.
pub(super) async fn read_limited(body: &mut Incoming, limit: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    while let Some(chunk) = next_chunk(body).await? {
        if bytes.len() + chunk.len() > limit {
            return Err(reason::io_error(
                io::ErrorKind::InvalidInput,
                ErrorReason::ImageVerificationFailed,
                "image verification failed: a registry document is too large",
                &[],
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}
