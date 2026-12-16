//! The parts of a URL the brain looks at (Python's `urlsplit`), and whether
//! its host is this computer.

use std::net::{Ipv4Addr, Ipv6Addr};

#[derive(Debug, Clone, PartialEq)]
pub struct Url {
    pub scheme: String,
    pub credentials: bool,
    /// Lower case, without brackets.
    pub host: String,
    pub port: Option<u16>,
    /// Path, query or fragment beyond a bare `/`.
    pub has_path: bool,
}

/// None when it has no scheme or its host or port is malformed.
pub fn split(url: &str) -> Option<Url> {
    let (scheme, rest) = url.split_once("://")?;
    let word = |c: char| c.is_ascii_alphanumeric() || "+-.".contains(c);
    if !scheme.starts_with(|c: char| c.is_ascii_alphabetic()) || !scheme.chars().all(word) {
        return None;
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (netloc, tail) = rest.split_at(end);
    let (user, hostport) = match netloc.rsplit_once('@') {
        Some((u, h)) => (Some(u), h),
        None => (None, netloc),
    };
    let (host, port) = if let Some(v6) = hostport.strip_prefix('[') {
        let (h, p) = v6.split_once(']')?;
        h.parse::<Ipv6Addr>().ok()?;
        (h, p.strip_prefix(':').or(p.is_empty().then_some(""))?)
    } else if hostport.contains(['[', ']']) {
        return None;
    } else {
        hostport.split_once(':').unwrap_or((hostport, ""))
    };
    let port = match port {
        "" => None,
        p if p.bytes().all(|b| b.is_ascii_digit()) => Some(p.parse().ok()?),
        _ => return None,
    };
    Some(Url {
        scheme: scheme.to_ascii_lowercase(),
        credentials: user.is_some(),
        host: host.to_lowercase(),
        port,
        has_path: !tail.trim_matches('/').is_empty(),
    })
}

/// The host is this computer: `localhost`, 127.0.0.0/8 or ::1. Any other
/// name may resolve elsewhere.
pub fn is_loopback(host: &str) -> bool {
    let name = host.trim_matches(['[', ']']).to_lowercase();
    let name = name.trim_end_matches('.');
    if name == "localhost" {
        return true;
    }
    if let Ok(ip) = name.parse::<Ipv4Addr>() {
        return ip.is_loopback();
    }
    name.parse::<Ipv6Addr>()
        .is_ok_and(|ip| ip.to_ipv4_mapped().map_or(ip.is_loopback(), |v4| v4.is_loopback()))
}

/// The host of a URL that was checked before; "the server" otherwise.
pub fn host_of(url: &str) -> String {
    split(url).map_or_else(|| "the server".into(), |u| u.host)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts() {
        let u = split("HTTPS://user:pw@Example.com:8443/v1?x=1").unwrap();
        assert_eq!(
            (u.scheme.as_str(), u.host.as_str(), u.port),
            ("https", "example.com", Some(8443))
        );
        assert!(u.credentials && u.has_path);
        assert_eq!(split("http://[::1]:80").unwrap().host, "::1");
        for bad in ["nope", "http://h:99999", "http://h:a", "http://[x]/", "1x://h"] {
            assert_eq!(split(bad), None, "{bad}");
        }
        for (host, yes) in [
            ("localhost.", true),
            ("127.9.0.1", true),
            ("[::1]", true),
            ("::ffff:127.0.0.1", true),
            ("localhost.evil.com", false),
            ("10.0.0.1", false),
            ("", false),
        ] {
            assert_eq!(is_loopback(host), yes, "{host}");
        }
    }
}
