//! What address a machine gets: the validation of a requested network, static addresses held per
//! bridge, user-mode NAT and its loopback forward.

use std::{
    collections::BTreeSet,
    io,
    net::Ipv4Addr,
    sync::{Arc, Mutex},
};

use nestlet_protocol::v3::{
    ConfigureLanRequest, DhcpLan, StaticLan, configure_lan_request as lan_request,
};
use tonic::{Code, Status};

use super::{Inner, network, status_of, wire};
use crate::NetworkConfig;
use crate::host_grpc::reason::{self, ErrorReason};

/// A static IPv4 address held by one machine on one bridge; dropping it frees the address.
pub(super) struct Reservation {
    held: Arc<Mutex<BTreeSet<(String, Ipv4Addr)>>>,
    key: (String, Ipv4Addr),
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.held.lock().unwrap().remove(&self.key);
    }
}

/// A request's network once validated, before anything is attached.
pub(super) struct Planned {
    pub(super) config: Option<NetworkConfig>,
    pub(super) address: Option<(String, Ipv4Addr)>,
    /// What the guest is told about the NIC.
    pub(super) lan: Option<network::Plan>,
}

/// The address QEMU's user-mode network gives a guest, which a forward targets.
pub(super) const NAT_GUEST: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 15);

/// A free loopback port. The socket is closed on return, so the port is not reserved.
pub(super) fn loopback_port() -> io::Result<u16> {
    std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?
        .local_addr()
        .map(|address| address.port())
}

fn invalid_network(reason: impl std::fmt::Display) -> Status {
    reason::invalid_argument(format!("invalid network: {reason}"))
}

/// The usable host address of a static configuration, after checking all of it.
fn static_ipv4(config: &wire::StaticIpv4) -> Result<Ipv4Addr, Status> {
    let (text, prefix) = config
        .address
        .split_once('/')
        .ok_or_else(|| invalid_network("address must be an IPv4 CIDR such as 192.168.50.10/24"))?;
    let address: Ipv4Addr = text
        .parse()
        .map_err(|_| invalid_network(format!("invalid IPv4 address {text:?}")))?;
    let prefix: u32 = Some(prefix)
        .filter(|prefix| prefix.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|prefix| prefix.parse().ok())
        .filter(|prefix| (1..=30).contains(prefix))
        .ok_or_else(|| invalid_network("prefix must be 1 to 30"))?;
    let mask = u32::MAX << (32 - prefix);
    let network = u32::from(address) & mask;
    let broadcast = network | !mask;
    if address.is_unspecified()
        || address.is_loopback()
        || address.is_multicast()
        || u32::from(address) >= 0xf000_0000
    {
        return Err(invalid_network("address is not a unicast address"));
    }
    if u32::from(address) == network {
        return Err(invalid_network("address is the network address"));
    }
    if u32::from(address) == broadcast {
        return Err(invalid_network("address is the broadcast address"));
    }
    let gateway: Ipv4Addr = config
        .gateway
        .parse()
        .map_err(|_| invalid_network(format!("invalid gateway {:?}", config.gateway)))?;
    if gateway == address {
        return Err(invalid_network("gateway equals the address"));
    }
    let gateway = u32::from(gateway);
    if gateway & mask != network || gateway == network || gateway == broadcast {
        return Err(invalid_network("gateway is not an on-link host address"));
    }
    if config.dns.len() > 3 {
        return Err(invalid_network("at most 3 DNS servers"));
    }
    for (index, server) in config.dns.iter().enumerate() {
        if config.dns[..index].contains(server) {
            return Err(invalid_network("DNS servers must be distinct"));
        }
        let server: Ipv4Addr = server
            .parse()
            .map_err(|_| invalid_network(format!("invalid DNS server {server:?}")))?;
        if server.is_unspecified()
            || server.is_loopback()
            || server.is_multicast()
            || server.is_broadcast()
        {
            return Err(invalid_network(format!("unusable DNS server {server}")));
        }
    }
    Ok(address)
}

/// Whether the host offers user-mode NAT, and why not when it does not.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::host_grpc) enum Nat {
    Available,
    /// `"nat": false` in the host configuration.
    Forbidden,
    /// Allowed, but the `passt` that serves it is not installed.
    NoPasst,
}

impl Nat {
    fn refusal(self) -> &'static str {
        match self {
            Nat::Available => unreachable!("an available NAT refuses nothing"),
            Nat::Forbidden => {
                "nat network is forbidden by this host: remove \"nat\": false from host.json"
            }
            Nat::NoPasst => {
                "nat network needs passt, which this host does not have: install the passt package"
            }
        }
    }
}

impl Inner {
    /// A NIC on `bridge` with a fresh MAC and this host's TAP source.
    pub(super) fn attach(&self, bridge: &str) -> Result<NetworkConfig, Status> {
        let attachment = crate::BridgeAttachment::new(bridge).map_err(status_of)?;
        Ok(NetworkConfig {
            bridge: Some(crate::BridgeAttachment {
                #[cfg(target_os = "linux")]
                tap_source: self.tap_source,
                ..attachment
            }),
            ..NetworkConfig::default()
        })
    }

    /// Validate a request's network without attaching or reserving anything: exclusivity,
    /// bridge resolution, approval, addressing, then NAT.
    pub(super) fn network(
        &self,
        bridge: Option<&wire::BridgeNetwork>,
        nat: Option<&wire::NatNetwork>,
    ) -> Result<Planned, Status> {
        let (name, addressing) = match (bridge, nat) {
            (None, None) => {
                return Ok(Planned {
                    config: None,
                    address: None,
                    lan: None,
                });
            }
            (Some(_), Some(_)) => {
                return Err(reason::invalid_argument(
                    "network and nat are mutually exclusive",
                ));
            }
            (None, Some(_)) if self.nat == Nat::Available => {
                return Ok(Planned {
                    config: Some(NetworkConfig::default()),
                    address: None,
                    lan: Some(network::Plan {
                        mode: network::Mode::Nat,
                        mac: nestlet_vmm::USER_NETWORK_MAC.to_owned(),
                        request: ConfigureLanRequest {
                            mac: nestlet_vmm::USER_NETWORK_MAC.to_owned(),
                            addressing: Some(lan_request::Addressing::Dhcp(DhcpLan {})),
                        },
                    }),
                });
            }
            (None, Some(_)) => {
                return Err(reason::status(
                    Code::FailedPrecondition,
                    ErrorReason::NetworkUnavailable,
                    self.nat.refusal(),
                    &[],
                ));
            }
            (Some(bridge), None) => (&bridge.bridge, bridge.addressing.as_ref()),
        };
        let name = match (name.as_str(), &self.default_bridge) {
            ("", Some(default)) => default,
            ("", None) => {
                return Err(reason::status(
                    Code::FailedPrecondition,
                    ErrorReason::NetworkUnavailable,
                    "no default bridge is configured",
                    &[],
                ));
            }
            _ => name,
        };
        if !self.bridges.contains(name) {
            return Err(reason::status(
                Code::InvalidArgument,
                ErrorReason::BridgeNotApproved,
                format!("bridge is not approved: {name}"),
                &[("bridge", name)],
            ));
        }
        let (address, mode, addressing) = match addressing {
            Some(wire::bridge_network::Addressing::Dhcp(_)) => (
                None,
                network::Mode::Dhcp,
                lan_request::Addressing::Dhcp(DhcpLan {}),
            ),
            Some(wire::bridge_network::Addressing::StaticIpv4(config)) => (
                Some((name.clone(), static_ipv4(config)?)),
                network::Mode::Static,
                lan_request::Addressing::StaticIpv4(StaticLan {
                    address: config.address.clone(),
                    gateway: config.gateway.clone(),
                    dns: config.dns.clone(),
                }),
            ),
            None => {
                return Err(invalid_network(
                    "choose exactly one of dhcp and static_ipv4",
                ));
            }
        };
        let config = self.attach(name)?;
        let mac = config
            .bridge
            .as_ref()
            .map(crate::BridgeAttachment::mac_string)
            .unwrap_or_default();
        Ok(Planned {
            config: Some(config),
            address,
            lan: Some(network::Plan {
                mode,
                request: ConfigureLanRequest {
                    mac: mac.clone(),
                    addressing: Some(addressing),
                },
                mac,
            }),
        })
    }

    /// Hold `address` for a machine, or FAILED_PRECONDITION when another machine has it.
    pub(super) fn reserve(
        &self,
        address: Option<(String, Ipv4Addr)>,
    ) -> Result<Option<Reservation>, Status> {
        let Some(key) = address else {
            return Ok(None);
        };
        if !self.addresses.lock().unwrap().insert(key.clone()) {
            return Err(reason::status(
                Code::FailedPrecondition,
                ErrorReason::AddressInUse,
                format!("address already in use: {} on {}", key.1, key.0),
                &[("address", &key.1.to_string()), ("bridge", &key.0)],
            ));
        }
        Ok(Some(Reservation {
            held: self.addresses.clone(),
            key,
        }))
    }

    /// The guest port of a valid forward request, checked before anything is reserved.
    pub(super) fn forward_request(
        &self,
        request: &wire::CreateMachineRequest,
    ) -> Result<Option<u16>, Status> {
        if request.guest_tcp_port == 0 {
            return Ok(None);
        }
        if request.network.is_some() {
            return Err(reason::invalid_argument(
                "guest_tcp_port cannot be combined with a bridge network; it needs nat",
            ));
        }
        if request.nat.is_none() {
            return Err(reason::invalid_argument("guest_tcp_port requires nat"));
        }
        let port = u16::try_from(request.guest_tcp_port)
            .map_err(|_| reason::invalid_argument("guest_tcp_port must be 1-65535"))?;
        if !self.tcp_forward {
            return Err(reason::status(
                Code::FailedPrecondition,
                ErrorReason::UnsupportedCapability,
                "unsupported capability: tcp_forward",
                &[("capability", "tcp_forward")],
            ));
        }
        Ok(Some(port))
    }
}
