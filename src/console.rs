//! Embedded, same-origin administrator dashboard with no writable static directory.
use crate::server::{Reply, response};
use hyper::{HeaderMap, StatusCode, Uri, header};
use std::net::IpAddr;

pub(crate) fn local_request(headers: &HeaderMap) -> bool {
    let Some(host) = headers.get(header::HOST).and_then(|h| h.to_str().ok()) else {
        return false;
    };
    if host.contains('@') || headers.get_all(header::HOST).iter().count() != 1 {
        return false;
    }
    let Ok(uri) = Uri::builder()
        .scheme("http")
        .authority(host)
        .path_and_query("/")
        .build()
    else {
        return false;
    };
    let Some(name) = uri.host() else {
        return false;
    };
    let local = name.eq_ignore_ascii_case("localhost")
        || name
            .trim_matches(['[', ']'])
            .parse::<IpAddr>()
            .is_ok_and(|addr| addr.is_loopback());
    local
        && headers.get_all(header::ORIGIN).iter().all(|origin| {
            origin
                .to_str()
                .ok()
                .and_then(|s| s.strip_prefix("http://"))
                .is_some_and(|value| value.eq_ignore_ascii_case(host))
        })
}

pub(crate) fn serve(path: &str) -> Reply {
    let (mime, body) = match path {
        "/console/" | "/console/index.html" => (
            "text/html; charset=utf-8",
            include_str!("../console/index.html"),
        ),
        "/console/style.css" => (
            "text/css; charset=utf-8",
            include_str!("../console/style.css"),
        ),
        "/console/app.js" => (
            "text/javascript; charset=utf-8",
            include_str!("../console/app.js"),
        ),
        _ => return response(StatusCode::NOT_FOUND, "not_found"),
    };
    let mut reply = response(StatusCode::OK, body);
    let headers = reply.headers_mut();
    headers.insert(header::CONTENT_TYPE, header::HeaderValue::from_static(mime));
    headers.insert(header::CONTENT_SECURITY_POLICY, header::HeaderValue::from_static(
        "default-src 'none'; style-src 'self'; script-src 'self'; connect-src 'self'; img-src 'self' data:; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"
    ));
    headers.insert(
        header::REFERRER_POLICY,
        header::HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::X_FRAME_OPTIONS,
        header::HeaderValue::from_static("DENY"),
    );
    reply
}
