//! LAN NIC configuration and observation.
//!
//! Configuration is a systemd-networkd unit matched by the NIC's MAC address; networkd owns
//! the DHCP client and its renewals. Everything reported comes from the kernel and from
//! networkd's per-link state, never from what was requested, so a changed or lost lease shows
//! on the next observation.

use std::ffi::CStr;
use std::fs;
use std::io;
use std::net::Ipv4Addr;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use nestlet_protocol::v3::{
    ConfigureLanRequest, LanObservation, configure_lan_request::Addressing, lan_observation::State,
};

const UNIT: &str = "/run/systemd/network/05-nestlet-lan.network";
const NETWORKCTL: &str = "/usr/bin/networkctl";
/// How long the NIC may take to appear after boot.
const NIC_WAIT: Duration = Duration::from_secs(5);
const PROBES: u32 = 3;
const PROBE_SPACING: Duration = Duration::from_millis(250);
const PROBE_LISTEN: Duration = Duration::from_millis(500);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Wanted {
    Dhcp,
    Static {
        address: Ipv4Addr,
        prefix: u8,
        gateway: Ipv4Addr,
        dns: Vec<Ipv4Addr>,
    },
}

/// What the kernel and networkd show for one NIC.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Link {
    pub name: String,
    pub index: u32,
    pub mac: String,
    pub carrier: bool,
    pub addresses: Vec<(Ipv4Addr, u8)>,
    pub gateway: Option<Ipv4Addr>,
    pub dns: Vec<Ipv4Addr>,
}

#[derive(Default)]
struct Inner {
    wanted: Option<Wanted>,
    /// The NIC was CONFIGURED once since the last configuration: a later gap is a loss.
    had: bool,
    failed: Option<String>,
}

/// The guest's single LAN configuration, shared by every control session.
#[derive(Default)]
pub(crate) struct Lan(Mutex<Inner>);

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

pub(crate) fn parse_mac(text: &str) -> Option<[u8; 6]> {
    let mut mac = [0u8; 6];
    let mut parts = text.split(':');
    for byte in &mut mac {
        let part = parts.next()?;
        if part.len() != 2 {
            return None;
        }
        *byte = u8::from_str_radix(part, 16).ok()?;
    }
    parts.next().is_none().then_some(mac)
}

fn mac_text(mac: [u8; 6]) -> String {
    format!(
        "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
        mac[0], mac[1], mac[2], mac[3], mac[4], mac[5]
    )
}

/// The request's NIC (`None`: the only one) and addressing.
pub(crate) fn parse(request: &ConfigureLanRequest) -> io::Result<(Option<[u8; 6]>, Wanted)> {
    let mac = match request.mac.as_str() {
        "" => None,
        text => Some(parse_mac(text).ok_or_else(|| invalid("invalid MAC address"))?),
    };
    let wanted = match &request.addressing {
        Some(Addressing::Dhcp(_)) => Wanted::Dhcp,
        Some(Addressing::StaticIpv4(config)) => {
            let (address, prefix) = config
                .address
                .split_once('/')
                .ok_or_else(|| invalid("address must be an IPv4 CIDR"))?;
            let address: Ipv4Addr = address.parse().map_err(|_| invalid("invalid address"))?;
            let prefix: u8 = prefix.parse().map_err(|_| invalid("invalid prefix"))?;
            if !(1..=30).contains(&prefix) {
                return Err(invalid("prefix must be 1 to 30"));
            }
            let gateway = config
                .gateway
                .parse()
                .map_err(|_| invalid("invalid gateway"))?;
            let dns = config
                .dns
                .iter()
                .map(|server| server.parse().map_err(|_| invalid("invalid DNS server")))
                .collect::<io::Result<Vec<Ipv4Addr>>>()?;
            if dns.len() > 3 {
                return Err(invalid("at most 3 DNS servers"));
            }
            Wanted::Static {
                address,
                prefix,
                gateway,
                dns,
            }
        }
        None => return Err(invalid("choose dhcp or static_ipv4")),
    };
    Ok((mac, wanted))
}

/// The networkd unit for `wanted`; DHCP identifies by MAC so that disks cloned from one
/// image, which share a machine ID, still get distinct leases.
pub(crate) fn render_unit(mac: [u8; 6], wanted: &Wanted) -> String {
    let mut unit = format!(
        "[Match]\nMACAddress={}\n\n[Network]\nLinkLocalAddressing=no\nIPv6AcceptRA=no\n",
        mac_text(mac)
    );
    match wanted {
        Wanted::Dhcp => unit.push_str("DHCP=ipv4\n\n[DHCPv4]\nClientIdentifier=mac\nUseDNS=yes\n"),
        Wanted::Static {
            address,
            prefix,
            gateway,
            dns,
        } => {
            unit.push_str(&format!(
                "DHCP=no\nAddress={address}/{prefix}\nGateway={gateway}\n"
            ));
            for server in dns {
                unit.push_str(&format!("DNS={server}\n"));
            }
        }
    }
    unit
}

/// The default gateway of `interface` from /proc/net/route.
pub(crate) fn default_gateway(routes: &str, interface: &str) -> Option<Ipv4Addr> {
    routes.lines().skip(1).find_map(|line| {
        let mut fields = line.split_whitespace();
        let (name, destination, gateway, flags) = (
            fields.next()?,
            fields.next()?,
            fields.next()?,
            fields.next()?,
        );
        let up_gateway = u32::from_str_radix(flags, 16).ok()? & 0x3 == 0x3;
        let destination = u32::from_str_radix(destination, 16).ok()?;
        (name == interface && destination == 0 && up_gateway)
            .then(|| u32::from_str_radix(gateway, 16).ok())
            .flatten()
            .map(|raw| Ipv4Addr::from(u32::from_be(raw)))
    })
}

/// The resolvers networkd applies to a link, from `/run/systemd/netif/links/<index>`: those
/// configured and those learned from DHCP, never the fallback or the stub.
pub(crate) fn link_dns(state: &str) -> Vec<Ipv4Addr> {
    state
        .lines()
        .find_map(|line| line.strip_prefix("DNS="))
        .map(|servers| {
            servers
                .split_whitespace()
                .filter_map(|server| server.parse().ok())
                .collect()
        })
        .unwrap_or_default()
}

fn read_link(name: &str) -> io::Result<Link> {
    let sys = format!("/sys/class/net/{name}");
    let read =
        |file: &str| fs::read_to_string(format!("{sys}/{file}")).map(|v| v.trim().to_owned());
    let index: u32 = read("ifindex")?.parse().map_err(io::Error::other)?;
    let mut link = Link {
        name: name.to_owned(),
        index,
        mac: read("address")?,
        // carrier is unreadable while the interface is down, which is "no carrier" too.
        carrier: read("carrier").is_ok_and(|carrier| carrier == "1"),
        ..Link::default()
    };
    link.addresses = addresses(name)?;
    link.gateway = fs::read_to_string("/proc/net/route")
        .ok()
        .and_then(|routes| default_gateway(&routes, name));
    link.dns = fs::read_to_string(format!("/run/systemd/netif/links/{index}"))
        .map(|state| link_dns(&state))
        .unwrap_or_default();
    Ok(link)
}

/// The IPv4 addresses on `name`, link-local ones excluded.
fn addresses(name: &str) -> io::Result<Vec<(Ipv4Addr, u8)>> {
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: `list` is a valid out pointer; the list is freed below.
    if unsafe { libc::getifaddrs(&mut list) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let mut found = Vec::new();
    let mut entry = list;
    while !entry.is_null() {
        // SAFETY: entries of a getifaddrs list are valid until freeifaddrs.
        let item = unsafe { &*entry };
        entry = item.ifa_next;
        // SAFETY: ifa_name is a NUL-terminated string.
        let same = unsafe { CStr::from_ptr(item.ifa_name) }.to_bytes() == name.as_bytes();
        if !same || item.ifa_addr.is_null() || item.ifa_netmask.is_null() {
            continue;
        }
        // SAFETY: the family is checked before the address is read as an IPv4 one.
        unsafe {
            if i32::from((*item.ifa_addr).sa_family) != libc::AF_INET {
                continue;
            }
            let address = *(item.ifa_addr as *const libc::sockaddr_in);
            let mask = *(item.ifa_netmask as *const libc::sockaddr_in);
            let address = Ipv4Addr::from(u32::from_be(address.sin_addr.s_addr));
            if !address.is_link_local() {
                found.push((
                    address,
                    u32::from_be(mask.sin_addr.s_addr).count_ones() as u8,
                ));
            }
        }
    }
    // SAFETY: `list` came from getifaddrs and is not used afterwards.
    unsafe { libc::freeifaddrs(list) };
    Ok(found)
}

/// Ethernet interfaces, as (name, MAC).
fn ethernet() -> Vec<(String, String)> {
    let Ok(entries) = fs::read_dir("/sys/class/net") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let kind = fs::read_to_string(path.join("type")).ok()?;
            (kind.trim() == "1").then_some(())?;
            let mac = fs::read_to_string(path.join("address")).ok()?;
            Some((entry.file_name().into_string().ok()?, mac.trim().to_owned()))
        })
        .collect()
}

/// The NIC with `mac`, or the only Ethernet NIC when `mac` is `None`.
fn find(mac: Option<[u8; 6]>) -> Option<String> {
    let nics = ethernet();
    match mac {
        Some(mac) => {
            let mac = mac_text(mac);
            nics.into_iter().find(|nic| nic.1 == mac).map(|nic| nic.0)
        }
        None if nics.len() == 1 => nics.into_iter().next().map(|nic| nic.0),
        None => None,
    }
}

/// The observation for what was `wanted` and what the NIC shows. `had` records a past
/// CONFIGURED so that a later gap reads as a loss.
pub(crate) fn assess(
    wanted: Option<&Wanted>,
    link: Option<&Link>,
    had: &mut bool,
    failed: Option<&str>,
) -> LanObservation {
    let observation = |state: State, detail: &str| LanObservation {
        state: state as i32,
        detail: detail.to_owned(),
        mac: link.map(|link| link.mac.clone()).unwrap_or_default(),
        ..LanObservation::default()
    };
    if let Some(reason) = failed {
        return observation(State::Failed, reason);
    }
    let Some(wanted) = wanted else {
        return observation(State::Configuring, "not configured");
    };
    let Some(link) = link else {
        return observation(
            if *had {
                State::Lost
            } else {
                State::Configuring
            },
            "no network interface",
        );
    };
    let missing = match wanted {
        Wanted::Dhcp if !link.addresses.is_empty() => None,
        Wanted::Dhcp => Some("no lease"),
        Wanted::Static {
            address,
            prefix,
            gateway,
            dns,
        } => {
            let mut have: Vec<_> = link.dns.clone();
            let mut want = dns.clone();
            have.sort();
            want.sort();
            if !link.addresses.contains(&(*address, *prefix)) {
                Some("address not applied")
            } else if link.gateway != Some(*gateway) {
                Some("gateway not applied")
            } else if have != want {
                Some("resolvers not applied")
            } else {
                None
            }
        }
    };
    let (state, detail) = match missing {
        None => (State::Configured, ""),
        Some(_) if !link.carrier => (loss(*had), "link down"),
        Some(reason) => (loss(*had), reason),
    };
    *had |= state == State::Configured;
    let mut out = observation(state, detail);
    if state == State::Configured {
        let (address, prefix) = link.addresses[0];
        let (address, prefix) = match wanted {
            Wanted::Static {
                address, prefix, ..
            } => (*address, *prefix),
            Wanted::Dhcp => (address, prefix),
        };
        out.address = address.to_string();
        out.prefix = u32::from(prefix);
        out.gateway = link.gateway.map(|g| g.to_string()).unwrap_or_default();
        out.dns = link.dns.iter().map(ToString::to_string).collect();
    }
    out
}

fn loss(had: bool) -> State {
    if had { State::Lost } else { State::Configuring }
}

/// An ARP frame announcing the probe for `target` from `mac` (RFC 5227: sender address 0).
pub(crate) fn arp_probe(mac: [u8; 6], target: Ipv4Addr) -> [u8; 42] {
    let mut frame = [0u8; 42];
    frame[..6].fill(0xff);
    frame[6..12].copy_from_slice(&mac);
    frame[12..14].copy_from_slice(&0x0806u16.to_be_bytes());
    frame[14..16].copy_from_slice(&1u16.to_be_bytes());
    frame[16..18].copy_from_slice(&0x0800u16.to_be_bytes());
    frame[18] = 6;
    frame[19] = 4;
    frame[20..22].copy_from_slice(&1u16.to_be_bytes());
    frame[22..28].copy_from_slice(&mac);
    frame[38..42].copy_from_slice(&target.octets());
    frame
}

/// Whether `frame` shows another host using `address`: it answers or announces it, or it
/// probes for it itself.
pub(crate) fn claims(frame: &[u8], mac: [u8; 6], address: Ipv4Addr) -> bool {
    if frame.len() < 42 || frame[12..14] != 0x0806u16.to_be_bytes() || frame[22..28] == mac {
        return false;
    }
    let sender = Ipv4Addr::new(frame[28], frame[29], frame[30], frame[31]);
    let target = Ipv4Addr::new(frame[38], frame[39], frame[40], frame[41]);
    sender == address || (sender.is_unspecified() && target == address)
}

/// RFC 5227 probing on a raw packet socket: true when another host on the link uses `address`.
fn address_in_use(index: u32, mac: [u8; 6], address: Ipv4Addr) -> io::Result<bool> {
    let protocol = (libc::ETH_P_ARP as u16).to_be();
    // SAFETY: plain socket(2); the result is checked before it is owned.
    let raw = unsafe {
        libc::socket(
            libc::AF_PACKET,
            libc::SOCK_RAW | libc::SOCK_CLOEXEC,
            i32::from(protocol),
        )
    };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `raw` is a fresh descriptor nobody else owns.
    let socket = unsafe { OwnedFd::from_raw_fd(raw) };
    // SAFETY: an all-zero sockaddr_ll is valid.
    let mut to: libc::sockaddr_ll = unsafe { std::mem::zeroed() };
    to.sll_family = libc::AF_PACKET as u16;
    to.sll_protocol = protocol;
    to.sll_ifindex = index as i32;
    to.sll_halen = 6;
    to.sll_addr[..6].fill(0xff);
    // SAFETY: `to` is a valid sockaddr_ll for the call.
    if unsafe {
        libc::bind(
            socket.as_raw_fd(),
            &to as *const _ as *const libc::sockaddr,
            std::mem::size_of::<libc::sockaddr_ll>() as u32,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    let frame = arp_probe(mac, address);
    let mut buffer = [0u8; 128];
    for probe in 0..PROBES {
        // SAFETY: `frame` and `to` are valid for the call.
        let sent = unsafe {
            libc::sendto(
                socket.as_raw_fd(),
                frame.as_ptr().cast(),
                frame.len(),
                0,
                &to as *const _ as *const libc::sockaddr,
                std::mem::size_of::<libc::sockaddr_ll>() as u32,
            )
        };
        if sent < 0 {
            return Err(io::Error::last_os_error());
        }
        let end = Instant::now()
            + if probe + 1 == PROBES {
                PROBE_LISTEN
            } else {
                PROBE_SPACING
            };
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            let mut poll = libc::pollfd {
                fd: socket.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: one valid pollfd.
            if unsafe { libc::poll(&mut poll, 1, left.as_millis().max(1) as i32) } <= 0 {
                continue;
            }
            // SAFETY: `buffer` is valid for its length.
            let got = unsafe {
                libc::recv(
                    socket.as_raw_fd(),
                    buffer.as_mut_ptr().cast(),
                    buffer.len(),
                    0,
                )
            };
            if got > 0 && claims(&buffer[..got as usize], mac, address) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn networkctl(arguments: &[&str]) -> io::Result<()> {
    let output = Command::new(NETWORKCTL).args(arguments).output()?;
    if output.status.success() {
        return Ok(());
    }
    Err(io::Error::other(format!(
        "networkctl {}: {}",
        arguments.join(" "),
        String::from_utf8_lossy(&output.stderr).trim()
    )))
}

impl Lan {
    /// Wait for the NIC, check a static address for a duplicate, write the unit and let
    /// networkd apply it. Returns the first observation.
    pub(crate) fn configure(&self, request: &ConfigureLanRequest) -> io::Result<LanObservation> {
        let (mac, wanted) = parse(request)?;
        let deadline = Instant::now() + NIC_WAIT;
        let name = loop {
            if let Some(name) = find(mac) {
                break name;
            }
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "no matching network interface",
                ));
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        let link = read_link(&name)?;
        let nic = parse_mac(&link.mac).ok_or_else(|| io::Error::other("unreadable MAC"))?;
        if let Wanted::Static { address, .. } = &wanted
            && address_in_use(link.index, nic, *address)?
        {
            let mut inner = self.0.lock().unwrap();
            *inner = Inner {
                wanted: Some(wanted),
                had: false,
                failed: Some("duplicate address".to_owned()),
            };
            drop(inner);
            return self.observe(mac);
        }
        let temporary = format!("{UNIT}.tmp");
        fs::write(&temporary, render_unit(nic, &wanted))?;
        fs::rename(&temporary, UNIT)?;
        *self.0.lock().unwrap() = Inner {
            wanted: Some(wanted),
            had: false,
            failed: None,
        };
        networkctl(&["reload"])?;
        networkctl(&["reconfigure", &name])?;
        self.observe(mac)
    }

    /// What the NIC shows now; never configures anything.
    pub(crate) fn observe(&self, mac: Option<[u8; 6]>) -> io::Result<LanObservation> {
        let link = find(mac).map(|name| read_link(&name)).transpose()?;
        let mut inner = self.0.lock().unwrap();
        let Inner {
            wanted,
            had,
            failed,
        } = &mut *inner;
        Ok(assess(
            wanted.as_ref(),
            link.as_ref(),
            had,
            failed.as_deref(),
        ))
    }
}

#[cfg(test)]
#[path = "../../../tests/unit/network.rs"]
mod tests;
