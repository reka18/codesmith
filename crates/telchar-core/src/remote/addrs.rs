//! The machine's direct addresses: the few a pairing link carries, and the
//! full list a claim's answer gives the phone (D80).
//!
//! The link's `a=` is capped so its QR code stays small: at most one private
//! LAN IPv4 address (RFC 1918), then one Tailscale address (`100.64.0.0/10`,
//! or `fd7a:115c:a1e0::/48`), then, optionally, a private LAN address on a
//! second interface (wired and Wi-Fi, say). A `100.64.0.0/10` or
//! `fd7a:115c:a1e0::/48` address counts as Tailscale only on a
//! `tailscale…` or `utun…` interface, or one whose name isn't known
//! ([`is_tailnet`]): elsewhere (a carrier's CGNAT, another VPN) it's
//! neither LAN nor tailnet. Nothing else, normally: no public, loopback,
//! link-local or IPv6 LAN address, and none on a container, bridge or
//! tunnel interface (`docker0`, `br-…`, `veth…`, `utun…` and the like) or
//! in Docker's default `172.17.0.0/16`. When there's no LAN or tailnet
//! address at all, `a=` carries one fallback instead: a global IPv6
//! address, else a public IPv4 one ([`fallback`]). A phone that has the
//! link still pairs over the LAN or the tailnet without the internet, and
//! the claim's answer then gives it [`direct_addrs`], the whole list (less
//! what nobody can dial, and container, bridge and tunnel addresses).

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

/// The most addresses a link carries.
pub const LINK_ADDRS: usize = 3;

/// A direct address, with the name of the interface it's on when known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub addr: SocketAddr,
    pub iface: Option<String>,
}

impl Candidate {
    pub fn new(addr: SocketAddr, iface: Option<&str>) -> Candidate {
        Candidate {
            addr,
            iface: iface.map(String::from),
        }
    }
}

/// Whether `ip` is in a private range of RFC 1918.
pub fn is_private_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    o[0] == 10 || (o[0] == 172 && (16..32).contains(&o[1])) || (o[0] == 192 && o[1] == 168)
}

/// Docker's default bridge network, `172.17.0.0/16`.
fn is_docker_default(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    o[0] == 172 && o[1] == 17
}

/// Whether `ip` is a Tailscale address: `100.64.0.0/10` or
/// `fd7a:115c:a1e0::/48`.
pub fn is_tailscale(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            o[0] == 100 && (64..128).contains(&o[1])
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            s[0] == 0xfd7a && s[1] == 0x115c && s[2] == 0xa1e0
        }
    }
}

/// Whether `c` is a tailnet address: in Tailscale's ranges
/// ([`is_tailscale`]) and on an interface Tailscale uses (`tailscale…`,
/// or `utun…` on macOS), or one whose name isn't known. The same range on
/// another interface is a carrier's CGNAT or another VPN.
pub fn is_tailnet(c: &Candidate) -> bool {
    is_tailscale(c.addr.ip())
        && match c.iface.as_deref() {
            None => true,
            Some(n) => {
                let n = n.to_ascii_lowercase();
                n.starts_with("tailscale") || n.starts_with("utun")
            }
        }
}

fn is_link_local_v6(ip: Ipv6Addr) -> bool {
    (ip.segments()[0] & 0xffc0) == 0xfe80
}

/// Addresses nobody can dial: unspecified, loopback, multicast, broadcast
/// and link-local (whose scope a phone doesn't share).
pub fn is_junk(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_unspecified()
                || v4.is_loopback()
                || v4.is_multicast()
                || v4.is_broadcast()
                || v4.is_link_local()
        }
        IpAddr::V6(v6) => {
            v6.is_unspecified() || v6.is_loopback() || v6.is_multicast() || is_link_local_v6(v6)
        }
    }
}

/// Interface name prefixes of containers, VM bridges and tunnels, whose
/// private addresses aren't the LAN a phone is on.
const VIRTUAL_IFACES: &[&str] = &[
    "docker", "br-", "bridge", "veth", "virbr", "vnet", "vmnet", "vboxnet", "utun", "tun", "tap",
    "wg", "cni", "flannel", "cali", "cilium", "weave", "lxc", "lxd", "podman", "kube", "zt",
    "awdl", "llw", "anpi", "gif", "stf", "ipsec", "ppp",
];

/// Whether `name` is a container, bridge or tunnel interface.
pub fn is_virtual_iface(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    VIRTUAL_IFACES.iter().any(|p| n.starts_with(p))
}

/// Interface name prefixes of ordinary wired and Wi-Fi interfaces.
fn is_physical_iface(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    ["en", "eth", "wl", "wlan"].iter().any(|p| n.starts_with(p))
}

/// Whether a candidate is a LAN address a phone on the same network can
/// dial: private IPv4, not Docker's default network, not on a virtual
/// interface.
fn is_lan(c: &Candidate) -> bool {
    match c.addr.ip() {
        IpAddr::V4(v4) => {
            is_private_v4(v4)
                && !is_docker_default(v4)
                && !c.iface.as_deref().is_some_and(is_virtual_iface)
        }
        IpAddr::V6(_) => false,
    }
}

/// How good a LAN address is, best lowest: a known wired or Wi-Fi
/// interface first, then `192.168/16`, `10/8`, `172.16/12` (most often a
/// VM's or container's).
fn lan_rank(c: &Candidate) -> (u8, u8, SocketAddr) {
    let iface = match c.iface.as_deref() {
        Some(n) if is_physical_iface(n) => 0,
        _ => 1,
    };
    let range = match c.addr.ip() {
        IpAddr::V4(v4) if v4.octets()[0] == 192 => 0,
        IpAddr::V4(v4) if v4.octets()[0] == 10 => 1,
        _ => 2,
    };
    (iface, range, c.addr)
}

/// The one address a link carries when there's no LAN or tailnet address:
/// a global IPv6 address (not a ULA), else a public IPv4 address (not
/// RFC 1918 or `100.64.0.0/10`), dialable ([`is_dialable`]) either way.
pub fn fallback(cands: &[Candidate]) -> Option<SocketAddr> {
    let mut ok: Vec<&Candidate> = cands
        .iter()
        .filter(|c| is_dialable(c) && !is_tailscale(c.addr.ip()))
        .filter(|c| match c.addr.ip() {
            IpAddr::V6(v6) => (v6.segments()[0] & 0xfe00) != 0xfc00,
            // `100.64.0.0/10` is left out above.
            IpAddr::V4(v4) => !is_private_v4(v4),
        })
        .collect();
    ok.sort_by_key(|c| (!c.addr.is_ipv6(), c.addr));
    ok.first().map(|c| c.addr)
}

/// The addresses a pairing link carries, best first: a LAN address, a
/// tailnet address ([`is_tailnet`], IPv4 before IPv6), and a LAN address
/// on another interface; at most [`LINK_ADDRS`]. With none of those, the
/// one [`fallback`] address, if any.
pub fn link_addrs(cands: &[Candidate]) -> Vec<String> {
    let mut lan: Vec<&Candidate> = cands.iter().filter(|c| is_lan(c)).collect();
    lan.sort_by_key(|c| lan_rank(c));
    let mut tail: Vec<&Candidate> = cands.iter().filter(|c| is_tailnet(c)).collect();
    tail.sort_by_key(|c| (c.addr.is_ipv6(), c.addr));
    let mut out: Vec<SocketAddr> = vec![];
    let first = lan.first().copied();
    if let Some(c) = first {
        out.push(c.addr);
    }
    if let Some(c) = tail.first() {
        out.push(c.addr);
    }
    if let Some(first) = first {
        // Another interface: by name when known, else another address.
        let second = lan.iter().find(|c| {
            c.addr.ip() != first.addr.ip()
                && match (&c.iface, &first.iface) {
                    (Some(a), Some(b)) => a != b,
                    _ => true,
                }
        });
        if let Some(c) = second {
            out.push(c.addr);
        }
    }
    if out.is_empty() {
        out.extend(fallback(cands));
    }
    out.truncate(LINK_ADDRS);
    out.into_iter().map(|a| a.to_string()).collect()
}

/// Whether a phone could ever dial `c`: not junk ([`is_junk`]), and not a
/// container, bridge or tunnel address (on such an interface, or in
/// Docker's default network), unless it's a tailnet address
/// ([`is_tailnet`]), whose interface is a tunnel.
pub fn is_dialable(c: &Candidate) -> bool {
    let ip = c.addr.ip();
    if is_junk(ip) {
        return false;
    }
    if is_tailnet(c) {
        return true;
    }
    let docker = matches!(ip, IpAddr::V4(v4) if is_docker_default(v4));
    !docker && !c.iface.as_deref().is_some_and(is_virtual_iface)
}

/// The full list a claim's answer gives: every address a phone could dial
/// ([`is_dialable`]), public and IPv6 ones included, without repeats,
/// uncapped; the link's first, then the rest, IPv4 before IPv6.
pub fn direct_addrs(cands: &[Candidate]) -> Vec<String> {
    let mut out = link_addrs(cands);
    let mut rest: Vec<SocketAddr> = cands
        .iter()
        .filter(|c| is_dialable(c))
        .map(|c| c.addr)
        .collect();
    rest.sort_by_key(|a| (a.is_ipv6(), *a));
    rest.dedup();
    for a in rest {
        let s = a.to_string();
        if !out.contains(&s) {
            out.push(s);
        }
    }
    out
}

/// `addrs` with the names of the interfaces they're on, as far as this
/// machine says.
pub fn candidates(addrs: impl IntoIterator<Item = SocketAddr>) -> Vec<Candidate> {
    let names = interface_names();
    addrs
        .into_iter()
        .map(|a| Candidate {
            addr: a,
            iface: names.get(&a.ip()).cloned(),
        })
        .collect()
}

/// Each local address's interface name, from `getifaddrs`.
#[cfg(unix)]
pub fn interface_names() -> HashMap<IpAddr, String> {
    let mut out = HashMap::new();
    // SAFETY: getifaddrs fills a list freed below with freeifaddrs; every
    // pointer read is checked for null first, and each address is read as
    // the type its family names.
    unsafe {
        let mut ifs: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut ifs) != 0 {
            return out;
        }
        let mut p = ifs;
        while !p.is_null() {
            let a = (*p).ifa_addr;
            let name = (*p).ifa_name;
            if !a.is_null() && !name.is_null() {
                let name = std::ffi::CStr::from_ptr(name)
                    .to_string_lossy()
                    .into_owned();
                let ip = match (*a).sa_family as i32 {
                    libc::AF_INET => {
                        let sin = &*(a as *const libc::sockaddr_in);
                        Some(IpAddr::V4(Ipv4Addr::from(u32::from_be(
                            sin.sin_addr.s_addr,
                        ))))
                    }
                    libc::AF_INET6 => {
                        let sin6 = &*(a as *const libc::sockaddr_in6);
                        Some(IpAddr::V6(Ipv6Addr::from(sin6.sin6_addr.s6_addr)))
                    }
                    _ => None,
                };
                if let Some(ip) = ip {
                    out.entry(ip).or_insert(name);
                }
            }
            p = (*p).ifa_next;
        }
        libc::freeifaddrs(ifs);
    }
    out
}

#[cfg(not(unix))]
pub fn interface_names() -> HashMap<IpAddr, String> {
    HashMap::new()
}
