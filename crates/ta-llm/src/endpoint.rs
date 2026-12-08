//! Endpoint policy (ADR-012): the LLM must never be a remote service.
//!
//! By default only loopback endpoints are accepted (`127.0.0.0/8`, `::1`,
//! `localhost`). The user may explicitly opt in to an endpoint on their own
//! local network (e.g. an Ollama on a home server); public addresses are
//! always refused.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, ToSocketAddrs};

use ta_core::{Error, Result};
use ureq::http::Uri;

/// Which endpoints an [`crate::OpenAiCompatClient`] may talk to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum EndpointPolicy {
    /// Loopback only: the bundled llama-server or a local Ollama.
    #[default]
    LoopbackOnly,
    /// "User endpoint" option: also accepts private-network addresses
    /// (RFC 1918, link-local, IPv6 ULA), e.g. an Ollama on the LAN. Must only
    /// be set from an explicit user setting. Host names are resolved once and
    /// every resolved address must be private.
    UserLocalNetwork,
}

/// A parsed and accepted endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    /// Base URL without trailing slash, e.g. `http://127.0.0.1:8080/v1`.
    pub base_url: String,
    /// `scheme://host:port`, used for `/health`.
    pub origin: String,
    pub host: String,
}

/// Validates `url` against `policy`. Only `http` is supported (ta-llm is
/// built without TLS: local traffic does not need it).
pub fn check_endpoint(url: &str, policy: EndpointPolicy) -> Result<Endpoint> {
    let uri: Uri = url
        .parse()
        .map_err(|e| Error::Unsupported(format!("invalid LLM endpoint URL {url:?}: {e}")))?;
    match uri.scheme_str() {
        Some("http") => {}
        Some(other) => {
            return Err(Error::Unsupported(format!(
                "LLM endpoint scheme {other:?} is not supported, use http:// (local endpoints only)"
            )));
        }
        None => {
            return Err(Error::Unsupported(format!(
                "LLM endpoint {url:?} has no scheme, expected http://host:port/v1"
            )));
        }
    }
    if uri.authority().is_some_and(|a| a.as_str().contains('@')) {
        return Err(Error::Unsupported(
            "credentials in the LLM endpoint URL are not supported".into(),
        ));
    }
    let raw_host = uri
        .host()
        .ok_or_else(|| Error::Unsupported(format!("LLM endpoint {url:?} has no host")))?;
    let host = raw_host.trim_start_matches('[').trim_end_matches(']');
    let port = uri.port_u16().unwrap_or(80);

    let accepted = match policy {
        EndpointPolicy::LoopbackOnly => is_loopback_host(host),
        EndpointPolicy::UserLocalNetwork => {
            is_loopback_host(host) || host_resolves_to_private(host, port)
        }
    };
    if !accepted {
        let hint = match policy {
            EndpointPolicy::LoopbackOnly => {
                "only 127.0.0.1, ::1 and localhost are allowed; a LAN endpoint requires the explicit \"user endpoint\" option"
            }
            EndpointPolicy::UserLocalNetwork => {
                "only loopback and private local-network addresses are allowed"
            }
        };
        return Err(Error::Unsupported(format!(
            "LLM endpoint {url:?} refused (ADR-012, no remote LLM): {hint}"
        )));
    }

    let origin = format!("http://{raw_host}:{port}");
    let path = uri.path().trim_end_matches('/');
    Ok(Endpoint {
        base_url: format!("{origin}{path}"),
        origin,
        host: host.to_string(),
    })
}

fn is_loopback_host(host: &str) -> bool {
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Whether `ip` is loopback or belongs to a private / link-local range.
pub fn is_local_network_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_local_v4(v4),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_local_v4(v4);
            }
            is_local_v6(v6)
        }
    }
}

fn is_local_v4(ip: Ipv4Addr) -> bool {
    ip.is_loopback() || ip.is_private() || ip.is_link_local()
}

fn is_local_v6(ip: Ipv6Addr) -> bool {
    let first = ip.segments()[0];
    ip.is_loopback()
        // fc00::/7 unique local addresses.
        || (first & 0xfe00) == 0xfc00
        // fe80::/10 link-local addresses.
        || (first & 0xffc0) == 0xfe80
}

fn host_resolves_to_private(host: &str, port: u16) -> bool {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return is_local_network_ip(ip);
    }
    // A user-configured LAN name (e.g. "nas.local"): resolve it once. This
    // only happens when the user explicitly opted in to a LAN endpoint.
    match (host, port).to_socket_addrs() {
        Ok(addrs) => {
            let addrs: Vec<_> = addrs.collect();
            !addrs.is_empty() && addrs.iter().all(|a| is_local_network_ip(a.ip()))
        }
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_endpoints_are_accepted() {
        for url in [
            "http://127.0.0.1:8080/v1",
            "http://127.0.0.1:8080/v1/",
            "http://localhost:11434/v1",
            "http://[::1]:8080/v1",
            "http://127.0.0.2:9000",
        ] {
            let ep = check_endpoint(url, EndpointPolicy::LoopbackOnly).unwrap();
            assert!(!ep.base_url.ends_with('/'), "{url}");
        }
        let ep = check_endpoint("http://127.0.0.1:8080/v1/", EndpointPolicy::LoopbackOnly).unwrap();
        assert_eq!(ep.base_url, "http://127.0.0.1:8080/v1");
        assert_eq!(ep.origin, "http://127.0.0.1:8080");
        let ep = check_endpoint("http://[::1]:8080/v1", EndpointPolicy::LoopbackOnly).unwrap();
        assert_eq!(ep.origin, "http://[::1]:8080");
    }

    #[test]
    fn remote_and_lan_endpoints_are_refused_by_default() {
        for url in [
            "http://192.168.1.20:11434/v1",
            "http://10.0.0.5:8080/v1",
            "http://8.8.8.8/v1",
            "http://api.openai.com/v1",
            "http://localhost.example.com/v1",
            "http://127.0.0.1.nip.io/v1",
        ] {
            let err = check_endpoint(url, EndpointPolicy::LoopbackOnly).unwrap_err();
            assert!(err.to_string().contains("ADR-012"), "{url}: {err}");
        }
    }

    #[test]
    fn user_endpoint_option_allows_lan_but_never_public_addresses() {
        for url in [
            "http://192.168.1.20:11434/v1",
            "http://10.0.0.5:8080/v1",
            "http://172.16.3.4:8080/v1",
            "http://[fd00::1]:11434/v1",
            "http://169.254.10.10:8080/v1",
            "http://127.0.0.1:8080/v1",
        ] {
            assert!(
                check_endpoint(url, EndpointPolicy::UserLocalNetwork).is_ok(),
                "{url}"
            );
        }
        for url in [
            "http://8.8.8.8/v1",
            "http://[2001:4860:4860::8888]/v1",
            "http://172.32.0.1/v1",
        ] {
            assert!(
                check_endpoint(url, EndpointPolicy::UserLocalNetwork).is_err(),
                "{url}"
            );
        }
    }

    #[test]
    fn unsupported_urls_are_refused() {
        for url in [
            "https://127.0.0.1:8080/v1",
            "127.0.0.1:8080",
            "ftp://127.0.0.1/",
            "http://user:pass@127.0.0.1:8080/v1",
            "not a url",
        ] {
            assert!(
                check_endpoint(url, EndpointPolicy::LoopbackOnly).is_err(),
                "{url}"
            );
        }
    }
}
