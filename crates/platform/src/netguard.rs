//! Port of Go `netguard.go` (`IsLocalRequest`).

use axum::extract::ConnectInfo;
use std::net::SocketAddr;

pub fn is_local_remote(remote_addr: &str) -> bool {
    match split_host_port(remote_addr) {
        Some(host) => {
            host == "127.0.0.1" || host == "::1" || host == "localhost" || host.starts_with("127.")
        }
        None => false,
    }
}

pub fn is_local_axum(connect: Option<&ConnectInfo<SocketAddr>>) -> bool {
    match connect {
        Some(ci) => is_local_remote(&ci.0.to_string()),
        None => false,
    }
}

/// Exact port of Go `net.SplitHostPort` (`net/ipsock.go`), returning the host only
/// when Go would return `err == nil`.
fn split_host_port(hostport: &str) -> Option<&str> {
    let i = hostport.rfind(':')?;
    let (host, j, k) = if hostport.as_bytes().first() == Some(&b'[') {
        let end = hostport.find(']')?;
        if end + 1 == hostport.len() || end + 1 != i {
            return None;
        }
        (&hostport[1..end], 1, end + 1)
    } else {
        let host = &hostport[..i];
        if host.contains(':') {
            return None;
        }
        (host, 0, 0)
    };
    if hostport[j..].contains('[') || hostport[k..].contains(']') {
        return None;
    }
    Some(host)
}
