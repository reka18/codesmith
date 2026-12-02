//! The direct addresses a pairing link carries and the full list a claim's
//! answer gives (D80): a table of interface sets, the junk left out, a
//! bounded property test, and the link they make.

use super::addrs::{
    direct_addrs, is_junk, is_private_v4, is_tailnet, is_tailscale, is_virtual_iface, link_addrs,
    Candidate, LINK_ADDRS,
};
use super::link::Link;
use std::net::{IpAddr, SocketAddr};

fn c(addr: &str, iface: Option<&str>) -> Candidate {
    Candidate::new(addr.parse().unwrap(), iface)
}

/// Each row: an interface set, and the link's `a=` it gives.
#[test]
fn the_link_takes_a_lan_then_a_tailnet_then_a_second_lan_address() {
    let table: Vec<(&str, Vec<Candidate>, Vec<&str>)> = vec![
        ("nothing", vec![], vec![]),
        (
            "a LAN only",
            vec![c("192.168.1.20:5000", Some("en0"))],
            vec!["192.168.1.20:5000"],
        ),
        (
            "Tailscale only",
            vec![c("100.64.0.7:5000", Some("utun4"))],
            vec!["100.64.0.7:5000"],
        ),
        (
            "Tailscale over IPv6 only",
            vec![c("[fd7a:115c:a1e0::7]:5000", Some("tailscale0"))],
            vec!["[fd7a:115c:a1e0::7]:5000"],
        ),
        (
            "both, LAN first whatever the order given",
            vec![
                c("100.64.0.7:5000", Some("utun4")),
                c("192.168.1.20:5000", Some("en0")),
            ],
            vec!["192.168.1.20:5000", "100.64.0.7:5000"],
        ),
        (
            "two LANs (wired and Wi-Fi)",
            vec![
                c("10.0.0.5:5000", Some("en1")),
                c("192.168.1.20:5000", Some("en0")),
                c("100.64.0.7:5000", Some("utun4")),
            ],
            vec!["192.168.1.20:5000", "100.64.0.7:5000", "10.0.0.5:5000"],
        ),
        (
            "two LANs, no tailnet",
            vec![
                c("192.168.1.20:5000", Some("en0")),
                c("10.0.0.5:5000", Some("eth1")),
            ],
            vec!["192.168.1.20:5000", "10.0.0.5:5000"],
        ),
        (
            "three LANs: only two are taken",
            vec![
                c("192.168.1.20:5000", Some("en0")),
                c("192.168.2.20:5000", Some("en1")),
                c("10.0.0.5:5000", Some("en2")),
                c("100.64.0.7:5000", Some("utun4")),
            ],
            vec!["192.168.1.20:5000", "100.64.0.7:5000", "192.168.2.20:5000"],
        ),
        (
            "two addresses on one interface are one LAN",
            vec![
                c("192.168.1.20:5000", Some("en0")),
                c("192.168.1.21:5000", Some("en0")),
            ],
            vec!["192.168.1.20:5000"],
        ),
        (
            "Tailscale over IPv4 and IPv6: one, the IPv4",
            vec![
                c("[fd7a:115c:a1e0::7]:5000", Some("utun4")),
                c("100.64.0.7:5000", Some("utun4")),
                c("100.100.1.2:5000", Some("utun4")),
            ],
            vec!["100.64.0.7:5000"],
        ),
        (
            "docker, bridges, tunnels, link-local and loopback are left out",
            vec![
                c("172.17.0.1:5000", Some("docker0")),
                c("172.18.0.1:5000", Some("br-1a2b3c")),
                c("10.88.0.1:5000", Some("veth12ab")),
                c("192.168.64.1:5000", Some("bridge100")),
                c("10.8.0.2:5000", Some("utun3")),
                c("10.9.0.2:5000", Some("wg0")),
                c("169.254.10.20:5000", Some("en0")),
                c("[fe80::1]:5000", Some("en0")),
                c("127.0.0.1:5000", Some("lo0")),
                c("[::1]:5000", Some("lo0")),
                c("192.168.1.20:5000", Some("en0")),
            ],
            vec!["192.168.1.20:5000"],
        ),
        (
            "Docker's default network is left out even on an unknown interface",
            vec![c("172.17.0.1:5000", None)],
            vec![],
        ),
        (
            "IPv6 LAN and public addresses are left out with a LAN (no duplicates)",
            vec![
                c("192.168.1.20:5000", Some("en0")),
                c("[fd00::20]:5000", Some("en0")),
                c("[2001:db8::20]:5000", Some("en0")),
                c("203.0.113.9:5000", None),
            ],
            vec!["192.168.1.20:5000"],
        ),
        (
            "no LAN or tailnet: one fallback, a global IPv6 before a public IPv4",
            vec![
                c("203.0.113.9:5000", None),
                c("[2001:db8::20]:5000", Some("en0")),
                c("[2001:db8::21]:5000", Some("en0")),
                c("172.17.0.1:5000", Some("docker0")),
                c("127.0.0.1:5000", Some("lo0")),
                c("169.254.1.1:5000", Some("en0")),
            ],
            vec!["[2001:db8::20]:5000"],
        ),
        (
            "no LAN, tailnet or global IPv6: one public IPv4",
            vec![
                c("203.0.113.9:5000", Some("en0")),
                c("198.51.100.4:5000", None),
                c("[fd00::20]:5000", Some("en0")),
                c("[fe80::1]:5000", Some("en0")),
            ],
            vec!["198.51.100.4:5000"],
        ),
        (
            "a ULA, a tunnel's or a container's address is no fallback",
            vec![
                c("[fd00::20]:5000", Some("en0")),
                c("[2001:db8::30]:5000", Some("utun3")),
                c("203.0.113.9:5000", Some("docker0")),
                c("198.51.100.4:5000", Some("wg0")),
            ],
            vec![],
        ),
        (
            "nothing usable gives an empty a=",
            vec![
                c("172.17.0.1:5000", Some("docker0")),
                c("127.0.0.1:5000", Some("lo0")),
                c("169.254.1.1:5000", Some("en0")),
                c("[::1]:5000", Some("lo0")),
            ],
            vec![],
        ),
        (
            "100.64/10 on tailscale0, utun or an unknown interface is the tailnet",
            vec![c("100.70.1.2:5000", None)],
            vec!["100.70.1.2:5000"],
        ),
        (
            "100.64/10 on another interface (a carrier's CGNAT) is not the tailnet",
            vec![
                c("100.70.1.2:5000", Some("en0")),
                c("192.168.1.20:5000", Some("en0")),
            ],
            vec!["192.168.1.20:5000"],
        ),
        (
            "100.64/10 on another VPN is not the tailnet, nor a fallback",
            vec![
                c("100.70.1.2:5000", Some("wg0")),
                c("[fd7a:115c:a1e0::7]:5000", Some("eth0")),
            ],
            vec![],
        ),
        (
            "CGNAT alone falls back to a public address, never to itself",
            vec![
                c("100.70.1.2:5000", Some("eth0")),
                c("203.0.113.9:5000", Some("eth0")),
            ],
            vec!["203.0.113.9:5000"],
        ),
        (
            "the tailnet on tailscale0 beats CGNAT on eth0",
            vec![
                c("100.70.1.2:5000", Some("eth0")),
                c("100.101.2.3:5000", Some("tailscale0")),
            ],
            vec!["100.101.2.3:5000"],
        ),
        (
            "a wired or Wi-Fi interface beats an unknown one",
            vec![
                c("192.168.50.2:5000", None),
                c("10.0.0.5:5000", Some("en0")),
            ],
            vec!["10.0.0.5:5000", "192.168.50.2:5000"],
        ),
        (
            "192.168/16 beats 10/8 beats 172.16/12",
            vec![
                c("172.20.0.5:5000", Some("en2")),
                c("10.0.0.5:5000", Some("en1")),
                c("192.168.1.20:5000", Some("en0")),
            ],
            vec!["192.168.1.20:5000", "10.0.0.5:5000"],
        ),
        (
            "unknown interfaces: another address counts as another LAN",
            vec![c("192.168.1.20:5000", None), c("10.0.0.5:5000", None)],
            vec!["192.168.1.20:5000", "10.0.0.5:5000"],
        ),
        (
            "repeats are one",
            vec![
                c("192.168.1.20:5000", Some("en0")),
                c("192.168.1.20:5000", Some("en0")),
            ],
            vec!["192.168.1.20:5000"],
        ),
    ];
    for (name, cands, want) in table {
        assert_eq!(link_addrs(&cands), want, "{name}");
    }
}

#[test]
fn the_ranges_are_the_ones_named() {
    let ip = |s: &str| s.parse::<IpAddr>().unwrap();
    let v4 = |s: &str| s.parse::<std::net::Ipv4Addr>().unwrap();
    for yes in [
        "10.0.0.1",
        "10.255.255.255",
        "172.16.0.1",
        "172.31.255.255",
        "192.168.0.1",
    ] {
        assert!(is_private_v4(v4(yes)), "{yes}");
    }
    for no in [
        "11.0.0.1",
        "172.15.0.1",
        "172.32.0.1",
        "192.169.0.1",
        "100.64.0.1",
        "192.0.2.1",
    ] {
        assert!(!is_private_v4(v4(no)), "{no}");
    }
    for yes in [
        "100.64.0.0",
        "100.127.255.255",
        "fd7a:115c:a1e0::1",
        "fd7a:115c:a1e0:ffff::1",
    ] {
        assert!(is_tailscale(ip(yes)), "{yes}");
    }
    for no in [
        "100.63.255.255",
        "100.128.0.0",
        "fd7a:115c:a1e1::1",
        "fd00::1",
        "10.0.0.1",
    ] {
        assert!(!is_tailscale(ip(no)), "{no}");
    }
    for (addr, iface, want) in [
        ("100.64.0.1:1", Some("tailscale0"), true),
        ("100.64.0.1:1", Some("utun4"), true),
        ("100.64.0.1:1", Some("UTUN4"), true),
        ("100.64.0.1:1", None, true),
        ("[fd7a:115c:a1e0::1]:1", Some("utun4"), true),
        ("100.64.0.1:1", Some("en0"), false),
        ("100.64.0.1:1", Some("eth0"), false),
        ("100.64.0.1:1", Some("wg0"), false),
        ("100.64.0.1:1", Some("ppp0"), false),
        ("[fd7a:115c:a1e0::1]:1", Some("en0"), false),
        ("192.168.1.1:1", Some("tailscale0"), false),
    ] {
        assert_eq!(is_tailnet(&c(addr, iface)), want, "{addr} {iface:?}");
    }
    for junk in [
        "0.0.0.0",
        "127.0.0.1",
        "169.254.1.1",
        "224.0.0.1",
        "255.255.255.255",
        "::",
        "::1",
        "fe80::1",
        "febf::1",
        "ff02::1",
    ] {
        assert!(is_junk(ip(junk)), "{junk}");
    }
    for ok in [
        "192.168.1.1",
        "100.64.0.1",
        "203.0.113.1",
        "fd00::1",
        "2001:db8::1",
        "fec0::1",
    ] {
        assert!(!is_junk(ip(ok)), "{ok}");
    }
    for v in [
        "docker0", "br-0f1e", "bridge0", "veth9", "virbr0", "vmnet8", "vboxnet0", "utun2", "tun0",
        "tap0", "wg0", "cni0", "lxcbr0", "podman1", "zt0", "awdl0", "llw0", "Docker0",
    ] {
        assert!(is_virtual_iface(v), "{v}");
    }
    for p in [
        "en0",
        "eth0",
        "wlan0",
        "wlp2s0",
        "enp3s0",
        "tailscale0",
        "lo0",
    ] {
        assert!(!is_virtual_iface(p), "{p}");
    }
}

/// The full list: everything dialable (public and IPv6 too, but no junk,
/// containers, bridges or tunnels other than the tailnet), the link's
/// addresses first, no repeats, no cap.
#[test]
fn the_full_list_keeps_every_dialable_address_uncapped() {
    let mut cands = vec![
        c("127.0.0.1:5000", Some("lo0")),
        c("[::1]:5000", Some("lo0")),
        c("[fe80::1]:5000", Some("en0")),
        c("169.254.3.4:5000", Some("en0")),
        c("0.0.0.0:5000", None),
        c("172.17.0.1:5000", Some("docker0")),
        c("172.18.0.1:5000", Some("br-1a2b")),
        c("10.8.0.2:5000", Some("utun3")),
        c("203.0.113.9:5000", None),
        c("[2001:db8::20]:5000", Some("en0")),
        c("100.64.0.7:5000", Some("utun4")),
        c("[fd7a:115c:a1e0::7]:5000", Some("utun4")),
        c("192.168.1.20:5000", Some("en0")),
        c("192.168.1.20:5000", Some("en0")),
    ];
    for i in 0..20 {
        cands.push(c(&format!("[fd00::{}]:5000", i + 1), Some("en0")));
    }
    let all = direct_addrs(&cands);
    assert_eq!(&all[..2], ["192.168.1.20:5000", "100.64.0.7:5000"]);
    assert!(all.contains(&"203.0.113.9:5000".to_string()), "{all:?}");
    assert!(all.contains(&"[2001:db8::20]:5000".to_string()), "{all:?}");
    for junk in [
        "127.0.0.1:5000",
        "[::1]:5000",
        "[fe80::1]:5000",
        "169.254.3.4:5000",
        "0.0.0.0:5000",
        // Containers, bridges and tunnels aren't dialable either.
        "172.17.0.1:5000",
        "172.18.0.1:5000",
        "10.8.0.2:5000",
    ] {
        assert!(!all.contains(&junk.to_string()), "{junk}: {all:?}");
    }
    // The tailnet's tunnel interface is still in it.
    assert!(
        all.contains(&"[fd7a:115c:a1e0::7]:5000".to_string()),
        "{all:?}"
    );
    // 2 from the link, a public IPv4, a public IPv6, the tailnet's IPv6
    // and 20 ULAs: not capped.
    assert_eq!(all.len(), 2 + 3 + 20, "{all:?}");
    let mut seen = std::collections::HashSet::new();
    assert!(all.iter().all(|a| seen.insert(a.clone())), "no repeats");
    // IPv4 before IPv6 after the link's.
    let first_v6 = all.iter().position(|a| a.starts_with('[')).unwrap();
    assert!(
        all[first_v6..].iter().all(|a| a.starts_with('[')),
        "{all:?}"
    );
    assert!(direct_addrs(&[]).is_empty());
}

/// Bounded property test: from any mix of interfaces, the link's `a=` has
/// at most three addresses, each from the candidates, none junk, IPv6 LAN
/// or Docker's, LAN before tailnet, a public or global address only alone
/// (the fallback), and the link parses back.
#[test]
fn any_interface_set_gives_a_small_link_that_parses() {
    use rand::{Rng, SeedableRng};
    let mut rng = rand::rngs::StdRng::seed_from_u64(79);
    let ifaces = [
        Some("en0"),
        Some("en1"),
        Some("eth0"),
        Some("wlan0"),
        Some("docker0"),
        Some("br-1"),
        Some("veth3"),
        Some("utun4"),
        Some("tailscale0"),
        Some("wg0"),
        Some("lo0"),
        None,
    ];
    for _ in 0..2000 {
        let n = rng.gen_range(0..24);
        let cands: Vec<Candidate> = (0..n)
            .map(|_| {
                let port = rng.gen_range(1..65535u16);
                let ip: IpAddr = match rng.gen_range(0..10) {
                    0 => [192, 168, rng.gen(), rng.gen()].into(),
                    1 => [10, rng.gen(), rng.gen(), rng.gen()].into(),
                    2 => [172, rng.gen_range(16..32), rng.gen(), rng.gen()].into(),
                    3 => [100, rng.gen_range(64..128), rng.gen(), rng.gen()].into(),
                    4 => [127, 0, 0, rng.gen()].into(),
                    5 => [169, 254, rng.gen(), rng.gen()].into(),
                    6 => [203, 0, 113, rng.gen()].into(),
                    7 => std::net::Ipv6Addr::new(0xfd7a, 0x115c, 0xa1e0, 0, 0, 0, 0, rng.gen())
                        .into(),
                    8 => std::net::Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, rng.gen()).into(),
                    _ => std::net::Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, rng.gen()).into(),
                };
                let iface = ifaces[rng.gen_range(0..ifaces.len())];
                Candidate::new(SocketAddr::new(ip, port), iface)
            })
            .collect();
        let a = link_addrs(&cands);
        assert!(a.len() <= LINK_ADDRS, "{a:?}");
        let parsed: Vec<SocketAddr> = a.iter().map(|s| s.parse().unwrap()).collect();
        let mut lan = 0;
        for (i, p) in parsed.iter().enumerate() {
            let from = cands.iter().find(|c| c.addr == *p).expect("a candidate");
            assert!(!is_junk(p.ip()), "{p}");
            let public = match p.ip() {
                IpAddr::V4(v4) => !is_private_v4(v4) && !is_tailscale(p.ip()),
                IpAddr::V6(_) => !is_tailscale(p.ip()),
            };
            if public {
                assert_eq!(a.len(), 1, "a fallback comes alone: {a:?}");
                assert!(
                    !from.iface.as_deref().is_some_and(is_virtual_iface),
                    "{p} {from:?}"
                );
                assert!(
                    cands
                        .iter()
                        .all(|c| !is_tailnet(c) && !(c.addr.is_ipv4() && is_lan_like(c))),
                    "a fallback only without a LAN or tailnet: {cands:?}"
                );
                continue;
            }
            if is_tailscale(p.ip()) {
                assert!(is_tailnet(from), "{from:?}");
                // After the first LAN address, if there is one.
                assert_eq!(i, usize::from(lan > 0), "{a:?}");
            } else {
                let IpAddr::V4(v4) = p.ip() else {
                    panic!("an IPv6 LAN address: {p}")
                };
                assert!(is_private_v4(v4) && v4.octets()[..2] != [172, 17], "{p}");
                assert!(
                    !from.iface.as_deref().is_some_and(is_virtual_iface),
                    "{p} {from:?}"
                );
                lan += 1;
            }
        }
        assert!(lan <= 2, "{a:?}");
        assert!(
            parsed.iter().filter(|p| is_tailscale(p.ip())).count() <= 1,
            "{a:?}"
        );
        // Every address in the link is in the full list, which starts
        // with them.
        let all = direct_addrs(&cands);
        assert_eq!(&all[..a.len()], &a[..]);
        let l = Link {
            node_id: "aa980150be84faa3788d7d170f02984f084bcaeb6871fe1fe7805ff2505a375c".into(),
            relay: rng
                .gen_bool(0.5)
                .then(|| "https://relay.example.com/".to_string()),
            addrs: a,
            machine: "mini".into(),
            session: None,
            code: super::link::new_code(),
        };
        let url = l.url();
        let back = Link::parse(&url).unwrap();
        assert_eq!(back, l, "{url}");
        assert!(back.addrs.len() <= LINK_ADDRS);
    }
}

/// A LAN address as the link counts one: private IPv4, not Docker's
/// default network, not on a virtual interface.
fn is_lan_like(c: &Candidate) -> bool {
    match c.addr.ip() {
        IpAddr::V4(v4) => {
            is_private_v4(v4)
                && v4.octets()[..2] != [172, 17]
                && !c.iface.as_deref().is_some_and(is_virtual_iface)
        }
        IpAddr::V6(_) => false,
    }
}

/// The QR code stays small: a link with the most addresses it can carry
/// (a LAN, a tailnet IPv6 address and a second LAN) is a few hundred
/// characters, against a long uncapped list.
#[test]
fn a_full_link_stays_short() {
    let cands = vec![
        c("192.168.100.200:65535", Some("en0")),
        c(
            "[fd7a:115c:a1e0:ab12:4843:cd96:6258:b240]:65535",
            Some("utun4"),
        ),
        c("172.31.255.254:65535", Some("en1")),
    ];
    let a = link_addrs(&cands);
    assert_eq!(a.len(), 3, "{a:?}");
    let l = Link {
        node_id: "aa980150be84faa3788d7d170f02984f084bcaeb6871fe1fe7805ff2505a375c".into(),
        relay: Some("https://relay.example.com/".into()),
        addrs: a,
        machine: "a-machine-name".into(),
        session: Some("ses_1a21547aca5e297de".into()),
        code: super::link::new_code(),
    };
    assert!(l.url().len() < 400, "{}", l.url());
}

/// This machine's interfaces are read without failing, and each name maps
/// one of its own addresses.
#[cfg(unix)]
#[test]
fn this_machines_interfaces_have_names() {
    let names = super::addrs::interface_names();
    for (ip, name) in &names {
        assert!(!name.is_empty(), "{ip}");
    }
    let lo: IpAddr = "127.0.0.1".parse().unwrap();
    if let Some(n) = names.get(&lo) {
        assert!(n.starts_with("lo"), "{n}");
    }
}
