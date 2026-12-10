//! Addresses for phone access (docs/BEHAVIOR.md, B.7): the board's own listen address must
//! be loopback with a fixed port, and the LAN listener takes this Mac's home-network IPv4
//! address on that port.

use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::sync::Arc;

use crate::api::host_name;

/// Finds this machine's home-network IPv4 address; faked in tests.
pub type LanIp = Arc<dyn Fn() -> Result<Ipv4Addr, String> + Send + Sync>;

/// The message when no address is found.
pub const NO_LAN: &str = "no home-network (IPv4) address found: is this computer on Wi-Fi?";

/// The host and port of a `host:port` or `[v6]:port` listen address.
pub fn split_listen(addr: &str) -> (String, Option<u16>) {
    let port = addr.rsplit_once(':').and_then(|(_, p)| p.parse().ok());
    (host_name(addr), port)
}

/// The port the LAN listener uses (the board's own), or why phone access cannot run with
/// the board listening on `addr`.
pub fn lan_port(addr: &str) -> Result<u16, String> {
    let (host, port) = split_listen(addr);
    if !matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1") {
        return Err(format!(
            "phone access needs the board on a loopback address (127.0.0.1, localhost or ::1), \
             but it listens on {addr}: unset KANBAN_HOST or --host"
        ));
    }
    match port {
        Some(0) | None => Err(format!(
            "phone access needs a fixed port, but the board listens on {addr}"
        )),
        Some(p) => Ok(p),
    }
}

/// `ip` when it can be the LAN listener's address: IPv4, not loopback, link-local,
/// unspecified, broadcast or multicast.
pub fn usable(ip: IpAddr) -> Option<Ipv4Addr> {
    match ip {
        IpAddr::V4(v4)
            if !(v4.is_loopback()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()) =>
        {
            Some(v4)
        }
        _ => None,
    }
}

/// Where the address search points a UDP socket: the internet first (the default-route
/// interface), then the private ranges (a home network without internet).
const PROBES: [&str; 4] = [
    "1.1.1.1:80",
    "192.168.0.1:80",
    "10.0.0.1:80",
    "172.16.0.1:80",
];

/// This machine's home-network address: the source address the OS picks for the first
/// probe it has a route to. Connecting a UDP socket sends no packet.
pub fn system_lan_ip() -> Result<Ipv4Addr, String> {
    PROBES
        .iter()
        .find_map(|probe| {
            let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
            socket.connect(probe).ok()?;
            usable(socket.local_addr().ok()?.ip())
        })
        .ok_or_else(|| NO_LAN.to_string())
}

/// The real address search.
pub fn system() -> LanIp {
    Arc::new(system_lan_ip)
}

/// A fixed address, for tests.
pub fn fixed(ip: Ipv4Addr) -> LanIp {
    Arc::new(move || Ok(ip))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_hosts_with_a_port_are_accepted() {
        assert_eq!(lan_port("127.0.0.1:7777"), Ok(7777));
        assert_eq!(lan_port("localhost:9000"), Ok(9000));
        assert_eq!(lan_port("[::1]:7777"), Ok(7777));
    }

    #[test]
    fn other_hosts_are_refused_with_the_reason() {
        for addr in [
            "0.0.0.0:7777",
            "[::]:7777",
            "192.168.1.20:7777",
            "board.lan:7777",
        ] {
            let err = lan_port(addr).unwrap_err();
            assert!(err.contains("loopback"), "{addr}: {err}");
            assert!(err.contains(addr), "{addr}: {err}");
        }
    }

    #[test]
    fn port_zero_is_refused() {
        let err = lan_port("127.0.0.1:0").unwrap_err();
        assert_eq!(
            err,
            "phone access needs a fixed port, but the board listens on 127.0.0.1:0"
        );
    }

    #[test]
    fn only_routable_ipv4_is_usable() {
        let v4 = |s: &str| s.parse::<IpAddr>().unwrap();
        assert_eq!(
            usable(v4("192.168.1.20")),
            Some(Ipv4Addr::new(192, 168, 1, 20))
        );
        assert_eq!(usable(v4("10.0.0.7")), Some(Ipv4Addr::new(10, 0, 0, 7)));
        for bad in [
            "127.0.0.1",
            "169.254.3.4",
            "0.0.0.0",
            "255.255.255.255",
            "224.0.0.1",
            "::1",
            "fe80::1",
            "2001:db8::1",
        ] {
            assert_eq!(usable(v4(bad)), None, "{bad}");
        }
    }

    #[test]
    fn the_system_search_answers_without_panicking() {
        // Depends on the machine's network: any usable address, or the message.
        match system_lan_ip() {
            Ok(ip) => assert!(usable(IpAddr::V4(ip)).is_some()),
            Err(e) => assert_eq!(e, NO_LAN),
        }
    }
}
