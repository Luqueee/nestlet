//! Opt-in real-QEMU tests of user-mode NAT: a NAT machine reaches the outside but not the
//! loopback of the host, serves a forwarded port, and leaves no network program behind. passt
//! serves it, or the nestlet-net that `NESTLET_TEST_NETWORK_HELPER` names.

use std::{
    env, fs,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream, UdpSocket},
    time::{sleep, timeout},
};
use tonic::{Request, client::Grpc, codec::ProstCodec, transport::Channel};

use super::wire;
use super::{Launcher, POLL, WAIT, channel, launch_configured, load_fixtures};

struct Fx {
    host: Launcher,
    channel: Channel,
    root: tempfile::TempDir,
}

impl Fx {
    async fn new() -> Self {
        let agent = PathBuf::from(
            env::var_os("NESTLET_FOREGROUND_AGENT").expect("rebuilt static guest agent required"),
        );
        let shell = PathBuf::from(
            env::var_os("NESTLET_CLI_SMOKE_SHELL").expect("static BusyBox shell required"),
        );
        let root = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        // The default lease would end the machine before the test does.
        let host = launch_configured(
            root.path(),
            Some(&agent),
            Some(&shell),
            false,
            Some(json!({ "lease_ms": 300_000 })),
        );
        fs::write(&host.gate, b"").unwrap();
        let channel = timeout(WAIT, channel(root.path().join("host.sock")))
            .await
            .unwrap();
        load_fixtures(&channel, root.path()).await;
        Self {
            host,
            channel,
            root,
        }
    }

    async fn call<I, O>(&self, path: &'static str, message: I) -> O
    where
        I: prost::Message + Send + 'static,
        O: prost::Message + Default + Send + 'static,
    {
        let mut client = Grpc::new(self.channel.clone());
        client.ready().await.unwrap();
        let mut request = Request::new(message);
        request.set_timeout(WAIT);
        client
            .unary(
                request,
                tonic::codegen::http::uri::PathAndQuery::from_static(path),
                ProstCodec::default(),
            )
            .await
            .unwrap_or_else(|error| panic!("{path}: {error}"))
            .into_inner()
    }

    /// A NAT machine of the `fixture` image, forwarding `guest_port` when it is not 0.
    async fn nat_machine(&self, guest_port: u32) -> wire::Machine {
        let machine: wire::Machine = self
            .call(
                "/nestlet.machines.v1.MachinesService/CreateMachine",
                wire::CreateMachineRequest {
                    request_id: "00000000-0000-4000-8000-0000000000d1".into(),
                    name: "nat".into(),
                    image: Some(wire::ImageRef {
                        host_id: String::new(),
                        reference: "fixture".into(),
                    }),
                    ownership_mode: wire::OwnershipMode::Lease as i32,
                    nat: Some(wire::NatNetwork {}),
                    guest_tcp_port: guest_port,
                    ..Default::default()
                },
            )
            .await;
        assert_eq!(machine.state(), wire::MachineState::Running, "{machine:?}");
        machine
    }

    /// The exit status of `argv` in the machine and what it printed.
    async fn exec(&self, id: &str, argv: &[&str]) -> (i32, String) {
        let response: wire::ExecMachineCommandResponse = self
            .call(
                "/nestlet.machines.v1.MachinesService/ExecMachineCommand",
                wire::ExecMachineCommandRequest {
                    machine_id: id.into(),
                    argv: argv.iter().map(|arg| (*arg).to_owned()).collect(),
                    timeout_ms: 30_000,
                    ..Default::default()
                },
            )
            .await;
        let code = match response.outcome {
            Some(wire::exec_machine_command_response::Outcome::Code(code)) => code,
            other => panic!("{argv:?} did not exit: {other:?}"),
        };
        (code, String::from_utf8_lossy(&response.stdout).into_owned())
    }

    async fn delete(&self, id: &str) {
        let _: wire::Machine = self
            .call(
                "/nestlet.machines.v1.MachinesService/DeleteMachine",
                wire::DeleteMachineRequest {
                    machine_id: id.into(),
                },
            )
            .await;
    }

    /// The processes of this test that run the network program it uses.
    fn network_programs(&self) -> Vec<u32> {
        network_programs_of(self.root.path())
    }
}

/// The command line of passt names the directory of its test; nestlet-net has no arguments, but
/// the environment of its host.
fn network_programs_of(root: &Path) -> Vec<u32> {
    let root = root.to_string_lossy().into_owned();
    let (program, names_it) = match env::var_os("NESTLET_TEST_NETWORK_HELPER") {
        Some(_) => ("nestlet-net", "environ"),
        None => ("passt", "cmdline"),
    };
    fs::read_dir("/proc")
        .unwrap()
        .filter_map(|entry| {
            let pid: u32 = entry.ok()?.file_name().to_str()?.parse().ok()?;
            let comm = fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
            let content = fs::read(format!("/proc/{pid}/{names_it}")).ok()?;
            (comm.starts_with(program) && String::from_utf8_lossy(&content).contains(&root))
                .then_some(pid)
        })
        .collect()
}

async fn no_network_program_within(root: &Path, what: &str) {
    timeout(Duration::from_secs(10), async {
        while !network_programs_of(root).is_empty() {
            sleep(POLL).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("a network program outlived {what}"));
}

/// The host's own IPv4 address on its route to the outside (not loopback).
pub(super) fn host_address() -> Ipv4Addr {
    let probe = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
    probe
        .connect("192.0.2.1:9")
        .expect("the host has no route out");
    match probe.local_addr().unwrap().ip() {
        IpAddr::V4(address) if !address.is_loopback() => address,
        other => panic!("no outside address for the host: {other}"),
    }
}

/// Answers every connection of `listener` with a short HTTP response and counts them.
fn serve(listener: TcpListener, body: &'static str) -> Arc<AtomicUsize> {
    let connections = Arc::new(AtomicUsize::new(0));
    let count = connections.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            count.fetch_add(1, Ordering::SeqCst);
            let mut request = [0; 512];
            let _ = stream.read(&mut request).await;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes()).await;
        }
    });
    connections
}

#[tokio::test]
#[ignore = "requires real QEMU/KVM, passt, pinned control fixture, static OCI helper, rebuilt static agent and static BusyBox shell"]
async fn real_qemu_nat_reaches_the_outside_not_the_host_loopback_and_serves_a_forward() {
    let fx = Fx::new().await;
    let machine = fx.nat_machine(8080).await;
    let id = machine.machine_id.as_str();
    assert_eq!(fx.network_programs().len(), 1, "one per NAT machine");

    // (a) An address on the host's own interface is "outside": it answers.
    let outside = TcpListener::bind(SocketAddr::new(host_address().into(), 0))
        .await
        .unwrap();
    let url = format!("http://{}/", outside.local_addr().unwrap());
    let served = serve(outside, "outside-ok\n");
    let (code, output) = fx
        .exec(id, &["/bin/busybox", "wget", "-T", "10", "-qO-", &url])
        .await;
    assert_eq!((code, output.as_str()), (0, "outside-ok\n"));
    assert_eq!(served.load(Ordering::SeqCst), 1);
    // The guest resolves what the host resolves, through the resolver it was configured with.
    if std::net::ToSocketAddrs::to_socket_addrs(&("example.com", 80)).is_ok() {
        let (code, output) = fx
            .exec(id, &["/bin/busybox", "nslookup", "example.com"])
            .await;
        assert_eq!(code, 0, "{output}");
    } else {
        println!("skipped: the host cannot resolve names, so neither can its guests");
    }

    // (b) A listener only on the host's 127.0.0.1 is out of reach, through the gateway the old
    // user network mapped to it, through the host's own address, or by any other way.
    let private = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = private.local_addr().unwrap().port();
    let seen = serve(private, "private\n");
    for host in ["10.0.2.2".to_owned(), host_address().to_string()] {
        let url = format!("http://{host}:{port}/");
        let (code, output) = fx
            .exec(id, &["/bin/busybox", "wget", "-T", "3", "-qO-", &url])
            .await;
        assert_ne!(code, 0, "{host} reached the host loopback: {output}");
        assert!(!output.contains("private"), "{host}: {output}");
    }
    sleep(Duration::from_millis(500)).await;
    assert_eq!(
        seen.load(Ordering::SeqCst),
        0,
        "the host loopback was reached"
    );

    // (c) The forward serves the guest's port on the host's loopback.
    let background = {
        let (channel, id) = (fx.channel.clone(), id.to_owned());
        tokio::spawn(async move {
            let mut client = Grpc::new(channel);
            client.ready().await.unwrap();
            let mut request = Request::new(wire::ExecMachineCommandRequest {
                machine_id: id,
                argv: vec!["/workload".into(), "serve-http".into()],
                timeout_ms: 20_000,
                ..Default::default()
            });
            request.set_timeout(WAIT);
            let _: Result<tonic::Response<wire::ExecMachineCommandResponse>, _> = client
                .unary(
                    request,
                    "/nestlet.machines.v1.MachinesService/ExecMachineCommand"
                        .parse()
                        .unwrap(),
                    ProstCodec::default(),
                )
                .await;
        })
    };
    let forward = machine.forward.as_ref().expect("the machine's forward");
    let endpoint = format!("{}:{}", forward.address, forward.port);
    let reply = timeout(Duration::from_secs(15), async {
        loop {
            if let Ok(mut stream) = TcpStream::connect(&endpoint).await
                && stream.write_all(b"GET / HTTP/1.0\r\n\r\n").await.is_ok()
            {
                let mut reply = String::new();
                if stream.read_to_string(&mut reply).await.is_ok() && reply.starts_with("HTTP/") {
                    return reply;
                }
            }
            sleep(Duration::from_millis(200)).await;
        }
    })
    .await
    .expect("the forwarded port did not answer");
    assert!(reply.contains("200"), "{reply}");
    background.abort();

    // (d) Destroying the machine takes its network program with it, and frees the forward.
    fx.delete(id).await;
    no_network_program_within(fx.root.path(), "its machine").await;
    assert!(
        TcpListener::bind(&endpoint).await.is_ok(),
        "the forward was not released"
    );
}

#[tokio::test]
#[ignore = "requires real QEMU/KVM, passt, pinned control fixture, static OCI helper, rebuilt static agent and static BusyBox shell"]
async fn real_qemu_sigkill_of_the_host_leaves_no_passt() {
    let mut fx = Fx::new().await;
    fx.nat_machine(0).await;
    assert_eq!(fx.network_programs().len(), 1);
    // SAFETY: SIGKILL to the host this test started.
    unsafe { libc::kill(fx.host.child.id() as i32, libc::SIGKILL) };
    fx.host.child.wait().unwrap();
    no_network_program_within(fx.root.path(), "its killed host").await;
}

#[tokio::test]
#[ignore = "requires NESTLET_TEST_NETWORK_HELPER, real QEMU/KVM, pinned control fixture, static OCI helper, rebuilt static agent and static BusyBox shell"]
async fn real_qemu_nestlet_net_stops_a_root_guest_that_forges_packets() {
    assert!(
        env::var_os("NESTLET_TEST_NETWORK_HELPER").is_some(),
        "this test is about nestlet-net"
    );
    let fx = Fx::new().await;
    let id = fx.nat_machine(0).await.machine_id;
    let forge = async |address: &str, protocol: &str, first: u16, last: u16| {
        let (first, last) = (first.to_string(), last.to_string());
        let (code, open) = fx
            .exec(
                &id,
                &["/workload", "forge", address, protocol, &first, &last],
            )
            .await;
        assert_eq!(code, 0, "forging {protocol} for {address} failed: {open}");
        open
    };
    let bind = async |address: Ipv4Addr| {
        let tcp = TcpListener::bind((address, 0)).await.unwrap();
        let udp = UdpSocket::bind((address, 0)).await.unwrap();
        let ports = (
            tcp.local_addr().unwrap().port(),
            udp.local_addr().unwrap().port(),
        );
        (serve(tcp, "reached\n"), udp, ports)
    };

    // Packets forged like the ones below do arrive at the host's outside address.
    let outside = host_address();
    let (connections, datagrams, (tcp, udp)) = bind(outside).await;
    assert_eq!(
        forge(&outside.to_string(), "tcp", tcp, tcp).await,
        format!("open {tcp}\n")
    );
    assert_eq!(connections.load(Ordering::SeqCst), 1);
    forge(&outside.to_string(), "udp", udp, udp).await;
    timeout(WAIT, datagrams.recv_from(&mut [0; 8]))
        .await
        .expect("no forged datagram reached the outside address")
        .unwrap();

    // At no address do they arrive at a service of the host's loopback.
    let (connections, datagrams, (tcp, udp)) = bind(Ipv4Addr::LOCALHOST).await;
    for address in ["127.0.0.1", "0.0.0.0", "10.0.2.2"] {
        assert_eq!(forge(address, "tcp", tcp, tcp).await, "", "{address}");
        forge(address, "udp", udp, udp).await;
        sleep(Duration::from_millis(500)).await;
        assert_eq!(connections.load(Ordering::SeqCst), 0, "TCP to {address}");
        assert!(
            datagrams.try_recv_from(&mut [0; 8]).is_err(),
            "UDP to {address}"
        );
    }

    // The gateway serves names and nothing else: no port of it could open a forward.
    assert_eq!(forge("10.0.2.2", "tcp", 1, u16::MAX).await, "open 53\n");

    // A flow for every port fills its memory limit: the guest loses its network, and only that.
    assert_eq!(fx.network_programs().len(), 1);
    // Sending blocks once nothing takes the packets, hence the timeout.
    let flood = "/bin/busybox timeout -s KILL 10 /workload forge 0.0.0.0 udp 1 65535; true";
    fx.exec(&id, &["/bin/busybox", "sh", "-c", flood]).await;
    no_network_program_within(fx.root.path(), "a flood").await;
    let (code, output) = fx.exec(&id, &["/workload", "explicit", "argument"]).await;
    assert_eq!(code, 0, "{output}");
}
