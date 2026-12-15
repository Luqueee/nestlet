use super::*;
use nestlet_protocol::v3::{DhcpLan, StaticLan};

const MAC: [u8; 6] = [0x02, 0xaa, 0xbb, 0xcc, 0xdd, 0xee];

fn request(addressing: Addressing) -> ConfigureLanRequest {
    ConfigureLanRequest {
        mac: "02:aa:bb:cc:dd:ee".into(),
        addressing: Some(addressing),
    }
}

fn static_request(address: &str, gateway: &str, dns: &[&str]) -> ConfigureLanRequest {
    request(Addressing::StaticIpv4(StaticLan {
        address: address.into(),
        gateway: gateway.into(),
        dns: dns.iter().map(|s| (*s).into()).collect(),
    }))
}

fn wanted_static() -> Wanted {
    parse(&static_request(
        "192.168.77.10/24",
        "192.168.77.1",
        &["192.168.77.1"],
    ))
    .unwrap()
    .1
}

fn link(addresses: &[(&str, u8)]) -> Link {
    Link {
        name: "enp0s1".into(),
        index: 2,
        mac: "02:aa:bb:cc:dd:ee".into(),
        carrier: true,
        addresses: addresses
            .iter()
            .map(|(a, p)| (a.parse().unwrap(), *p))
            .collect(),
        gateway: Some("192.168.77.1".parse().unwrap()),
        dns: vec!["192.168.77.1".parse().unwrap()],
    }
}

fn state(observation: &LanObservation) -> State {
    State::try_from(observation.state).unwrap()
}

#[test]
fn request_parsing_rejects_what_the_host_would() {
    assert_eq!(
        parse(&request(Addressing::Dhcp(DhcpLan {}))).unwrap(),
        (Some(MAC), Wanted::Dhcp)
    );
    for bad in [
        "192.168.77.10",
        "192.168.77.10/0",
        "192.168.77.10/31",
        "x/24",
    ] {
        assert!(
            parse(&static_request(bad, "192.168.77.1", &[])).is_err(),
            "{bad}"
        );
    }
    assert!(parse(&static_request("192.168.77.10/24", "nope", &[])).is_err());
    assert!(
        parse(&static_request(
            "192.168.77.10/24",
            "192.168.77.1",
            &["1.1.1.1"; 4]
        ))
        .is_err()
    );
    assert!(
        parse(&ConfigureLanRequest {
            mac: "02:aa".into(),
            addressing: Some(Addressing::Dhcp(DhcpLan {}))
        })
        .is_err()
    );
    assert!(parse(&ConfigureLanRequest::default()).is_err());
}

#[test]
fn unit_is_matched_by_mac_and_static_never_starts_dhcp() {
    let unit = render_unit(MAC, &wanted_static());
    assert!(unit.contains("MACAddress=02:aa:bb:cc:dd:ee"));
    assert!(unit.contains("DHCP=no") && !unit.contains("DHCP=ipv4"));
    assert!(unit.contains("Address=192.168.77.10/24") && unit.contains("Gateway=192.168.77.1"));
    assert!(unit.contains("DNS=192.168.77.1"));
    let dhcp = render_unit(MAC, &Wanted::Dhcp);
    assert!(dhcp.contains("DHCP=ipv4") && dhcp.contains("ClientIdentifier=mac"));
}

#[test]
fn gateway_comes_from_the_default_route_of_the_interface() {
    let routes = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\tWindow\tIRTT\n\
        other\t00000000\t0100000A\t0003\t0\t0\t0\t00000000\t0\t0\t0\n\
        enp0s1\t004DA8C0\t00000000\t0001\t0\t0\t0\t00FFFFFF\t0\t0\t0\n\
        enp0s1\t00000000\t014DA8C0\t0003\t0\t0\t100\t00000000\t0\t0\t0\n";
    assert_eq!(
        default_gateway(routes, "enp0s1"),
        Some("192.168.77.1".parse().unwrap())
    );
    assert_eq!(default_gateway(routes, "missing"), None);
    // A default route without the gateway flag is not a gateway.
    let on_link = "Iface\tDestination\tGateway\tFlags\nenp0s1\t00000000\t014DA8C0\t0001\n";
    assert_eq!(default_gateway(on_link, "enp0s1"), None);
}

#[test]
fn resolvers_are_the_links_own() {
    let state = "OPER_STATE=routable\nDNS=192.168.77.1 10.0.0.2 fe80::1\nNTP=\n";
    assert_eq!(
        link_dns(state),
        ["192.168.77.1", "10.0.0.2"].map(|s| s.parse::<Ipv4Addr>().unwrap())
    );
    assert!(link_dns("OPER_STATE=routable\n").is_empty());
}

#[test]
fn dhcp_goes_configuring_configured_changed_lost() {
    let mut had = false;
    let wait = assess(Some(&Wanted::Dhcp), Some(&link(&[])), &mut had, None);
    assert_eq!(
        (state(&wait), wait.detail.as_str()),
        (State::Configuring, "no lease")
    );
    assert!(wait.address.is_empty());
    let first = assess(
        Some(&Wanted::Dhcp),
        Some(&link(&[("192.168.77.20", 24)])),
        &mut had,
        None,
    );
    assert_eq!(state(&first), State::Configured);
    assert_eq!(
        (first.address.as_str(), first.prefix),
        ("192.168.77.20", 24)
    );
    assert_eq!(
        (first.gateway.as_str(), first.dns.len()),
        ("192.168.77.1", 1)
    );
    let renewed = assess(
        Some(&Wanted::Dhcp),
        Some(&link(&[("192.168.77.30", 24)])),
        &mut had,
        None,
    );
    assert_eq!(renewed.address, "192.168.77.30");
    let gone = assess(Some(&Wanted::Dhcp), Some(&link(&[])), &mut had, None);
    assert_eq!((state(&gone), gone.address.as_str()), (State::Lost, ""));
    let mut down = link(&[]);
    down.carrier = false;
    assert_eq!(
        assess(Some(&Wanted::Dhcp), Some(&down), &mut had, None).detail,
        "link down"
    );
}

#[test]
fn static_is_configured_only_when_everything_is_in_effect() {
    let wanted = wanted_static();
    let mut had = false;
    let mut check = |link: &Link| assess(Some(&wanted), Some(link), &mut had, None);
    let missing = check(&link(&[("192.168.77.99", 24)]));
    assert_eq!(
        (state(&missing), missing.detail.as_str()),
        (State::Configuring, "address not applied")
    );
    let mut no_route = link(&[("192.168.77.10", 24)]);
    no_route.gateway = None;
    assert_eq!(check(&no_route).detail, "gateway not applied");
    let mut other_dns = link(&[("192.168.77.10", 24)]);
    other_dns.dns = vec!["9.9.9.9".parse().unwrap()];
    assert_eq!(check(&other_dns).detail, "resolvers not applied");
    let done = check(&link(&[("192.168.77.10", 24)]));
    assert_eq!(state(&done), State::Configured);
    assert_eq!(done.address, "192.168.77.10");
    assert_eq!(state(&check(&link(&[]))), State::Lost);
}

#[test]
fn failure_and_unconfigured_nic_are_reported_as_such() {
    let mut had = false;
    let failed = assess(
        Some(&wanted_static()),
        Some(&link(&[])),
        &mut had,
        Some("duplicate address"),
    );
    assert_eq!(
        (state(&failed), failed.detail.as_str()),
        (State::Failed, "duplicate address")
    );
    assert_eq!(
        state(&assess(None, Some(&link(&[])), &mut had, None)),
        State::Configuring
    );
    assert_eq!(
        assess(Some(&Wanted::Dhcp), None, &mut had, None).detail,
        "no network interface"
    );
}

#[test]
fn arp_probe_and_conflict_detection() {
    let target: Ipv4Addr = "192.168.77.10".parse().unwrap();
    let probe = arp_probe(MAC, target);
    assert_eq!(&probe[38..42], &target.octets());
    // Our own probe is not a conflict; another host's probe or reply for the address is.
    assert!(!claims(&probe, MAC, target));
    let other = [0x02, 1, 2, 3, 4, 5];
    assert!(claims(&arp_probe(other, target), MAC, target));
    let mut reply = arp_probe(other, "192.168.77.11".parse().unwrap());
    reply[28..32].copy_from_slice(&target.octets());
    assert!(claims(&reply, MAC, target));
    assert!(!claims(
        &arp_probe(other, "192.168.77.11".parse().unwrap()),
        MAC,
        target
    ));
    assert!(!claims(&probe[..20], MAC, target));
}
