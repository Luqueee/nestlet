use std::{
    env, fs,
    fs::File,
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{fs::PermissionsExt, process::CommandExt},
    },
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    time::Duration,
};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, unix::AsyncFd},
    net::{TcpListener, UdpSocket},
    time::{sleep, timeout},
};

use super::nat::host_address;
use super::wire;
use super::{POLL, WAIT, channel, launch_with, load_fixtures, load_layout, rpc};

const CLI: &str = env!("CARGO_BIN_EXE_nestlet");

fn command(socket: &Path) -> Command {
    let mut command = Command::new(CLI);
    command.env("NESTLET_HOST", socket);
    command.env_remove("NESTLET_CONFIG");
    command.env("TERM", "nestlet-test-term");
    command
}

fn mode(file: &File) -> libc::termios {
    let mut mode = std::mem::MaybeUninit::uninit();
    assert_eq!(
        unsafe { libc::tcgetattr(file.as_raw_fd(), mode.as_mut_ptr()) },
        0
    );
    unsafe { mode.assume_init() }
}

struct Terminal {
    child: Child,
    io: AsyncFd<File>,
    control: File,
    original: libc::termios,
}

impl Terminal {
    fn start(socket: &Path, args: &[&str]) -> Self {
        let (mut master, mut slave) = (-1, -1);
        assert_eq!(
            unsafe {
                libc::openpty(
                    &mut master,
                    &mut slave,
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    std::ptr::null(),
                )
            },
            0
        );
        let master = unsafe { File::from_raw_fd(master) };
        let slave = unsafe { File::from_raw_fd(slave) };
        assert_eq!(
            unsafe { libc::fcntl(master.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) },
            0
        );
        assert_eq!(
            unsafe { libc::fcntl(slave.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) },
            0
        );
        let original = mode(&slave);
        resize(&master, 24, 80);
        assert_eq!(
            unsafe { libc::fcntl(master.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) },
            0
        );
        let mut command = command(socket);
        command
            .args(args)
            .stdin(slave.try_clone().unwrap())
            .stdout(slave.try_clone().unwrap())
            .stderr(slave.try_clone().unwrap());
        // Make the child's stdin its controlling terminal so resize sends SIGWINCH.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        Self {
            child: command.spawn().unwrap(),
            io: unsafe { AsyncFd::register(master) }.unwrap(),
            control: slave,
            original,
        }
    }

    async fn read_until(&self, needle: &[u8]) -> Vec<u8> {
        let mut output = Vec::new();
        timeout(WAIT, async {
            let mut chunk = [0; 1024];
            loop {
                let size = self
                    .io
                    .async_io(tokio::io::Interest::READABLE, |mut io| io.read(&mut chunk))
                    .await
                    .unwrap();
                assert_ne!(size, 0, "terminal closed early");
                output.extend_from_slice(&chunk[..size]);
                assert!(output.len() < 16384, "unexpected CLI output length");
                if output.windows(needle.len()).any(|window| window == needle) {
                    return;
                }
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!(
                "missing {} in {}",
                String::from_utf8_lossy(needle),
                String::from_utf8_lossy(&output)
            )
        });
        output
    }

    async fn send(&self, mut bytes: &[u8]) {
        while !bytes.is_empty() {
            let size = self
                .io
                .async_io(tokio::io::Interest::WRITABLE, |mut io| io.write(bytes))
                .await
                .unwrap();
            assert_ne!(size, 0);
            bytes = &bytes[size..];
        }
    }

    async fn finished(&mut self, code: i32) {
        let exit = timeout(WAIT, async {
            loop {
                if let Some(exit) = self.child.try_wait().unwrap() {
                    break exit;
                }
                sleep(POLL).await;
            }
        })
        .await
        .expect("CLI did not exit");
        assert_eq!(exit.code(), Some(code));
        let mode = mode(&self.control);
        assert_eq!(
            mode.c_iflag, self.original.c_iflag,
            "stdin flags not restored"
        );
        assert_eq!(
            mode.c_oflag, self.original.c_oflag,
            "stdout flags not restored"
        );
        assert_eq!(
            mode.c_cflag, self.original.c_cflag,
            "control flags not restored"
        );
        assert_eq!(
            mode.c_lflag, self.original.c_lflag,
            "local flags not restored"
        );
        assert_eq!(
            mode.c_cc, self.original.c_cc,
            "control characters not restored"
        );
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        if self.child.try_wait().is_ok_and(|value| value.is_none()) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn resize(file: &File, rows: u16, cols: u16) {
    let size = libc::winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    assert_eq!(
        unsafe { libc::ioctl(file.as_raw_fd(), libc::TIOCSWINSZ, &size) },
        0
    );
}

pub(super) async fn capture(socket: &Path, args: &[&str], input: Option<&[u8]>) -> Output {
    let socket = socket.to_owned();
    let args: Vec<_> = args.iter().map(|arg| (*arg).to_owned()).collect();
    let input = input.map(<[u8]>::to_vec);
    timeout(
        WAIT,
        tokio::task::spawn_blocking(move || {
            let mut command = command(&socket);
            command.args(args).stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            });
            command.stdout(Stdio::piped()).stderr(Stdio::piped());
            let mut child = command.spawn().unwrap();
            if let Some(input) = input {
                match child.stdin.take().unwrap().write_all(&input) {
                    // The CLI may end before it reads all of its input.
                    Err(why) if why.kind() == io::ErrorKind::BrokenPipe => {}
                    written => written.unwrap(),
                }
            }
            child.wait_with_output().unwrap()
        }),
    )
    .await
    .expect("CLI output timed out")
    .unwrap()
}

pub(super) fn success(output: &Output, code: i32) {
    assert_eq!(
        output.status.code(),
        Some(code),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

async fn two_terminals(socket: &Path) {
    let mut shell = Terminal::start(socket, &["run", "--rm"]);
    shell.send(b"printf 'nestlet-shell-%s\\n' ready\n").await;
    shell.read_until(b"nestlet-shell-ready").await;

    let mut observer = Terminal::start(socket, &["ps"]);
    // A machine reports the reference it was started from: bare `run` opens `alpine`.
    let rows = observer.read_until(b"alpine").await;
    assert!(
        String::from_utf8_lossy(&rows).contains("running"),
        "{}",
        String::from_utf8_lossy(&rows)
    );
    observer.finished(0).await;

    shell.send(b"/workload pty-probe\n").await;
    shell.read_until(b"pty-ready").await;
    shell.send(b"size\n").await;
    shell.read_until(b"pty-size 24 80").await;
    resize(shell.io.get_ref(), 40, 100);
    // Input and SIGWINCH can arrive in either order; wait for the guest to see the size.
    timeout(Duration::from_secs(5), async {
        loop {
            shell.send(b"size\n").await;
            let result = shell.read_until(b"pty-size ").await;
            if result
                .windows(b"pty-size 40 100".len())
                .any(|bytes| bytes == b"pty-size 40 100")
            {
                break;
            }
        }
    })
    .await
    .expect("resize was not forwarded");
    shell.send(&[3]).await;
    shell.read_until(b"pty-interrupted").await;
    shell.send(b"exit\nexit 19\n").await;
    shell.finished(19).await;

    let empty = capture(socket, &["list"], None).await;
    success(&empty, 0);
    assert_eq!(empty.stdout, b"NAME\tSTATUS\tIMAGE\tUPTIME\tRESOURCES\n");

    let mut cancelled = Terminal::start(socket, &["run", "--rm"]);
    cancelled.send(b"printf 'nestlet-%s\\n' cancelled\n").await;
    cancelled.read_until(b"nestlet-cancelled").await;
    let pid = i32::try_from(cancelled.child.id()).unwrap();
    assert_eq!(unsafe { libc::kill(pid, libc::SIGTERM) }, 0);
    cancelled.finished(1).await;
    let empty = capture(socket, &["ps"], None).await;
    success(&empty, 0);
    assert_eq!(empty.stdout, b"NAME\tSTATUS\tIMAGE\tUPTIME\tRESOURCES\n");
}

async fn controlled_dns(socket: &Path) {
    // The host's loopback is not reachable from a NAT guest: the resolver listens on the host's
    // own address.
    let dns = UdpSocket::bind((host_address(), 0)).await.unwrap();
    let resolver = dns.local_addr().unwrap().to_string();
    let socket = socket.to_owned();
    let request = tokio::spawn(async move {
        capture(
            &socket,
            &[
                "run",
                "--rm",
                "--network",
                "fixture",
                "/bin/busybox",
                "nslookup",
                "-type=A",
                "nestlet.invalid",
                &resolver,
            ],
            None,
        )
        .await
    });
    let question = b"\x07nestlet\x07invalid\x00\x00\x01\x00\x01";
    let mut buffer = [0; 512];
    let (n, client) = timeout(WAIT, dns.recv_from(&mut buffer))
        .await
        .unwrap()
        .unwrap();
    let query = &buffer[..n];
    assert!(
        query
            .get(12..)
            .is_some_and(|body| body.starts_with(question)),
        "{query:?}"
    );
    let mut answer = query[..12 + question.len()].to_vec();
    answer[2..12].copy_from_slice(&[0x81, 0x80, 0, 1, 0, 1, 0, 0, 0, 0]);
    answer.extend_from_slice(&[0xc0, 0x0c, 0, 1, 0, 1, 0, 0, 0, 1, 0, 4, 192, 0, 2, 55]);
    dns.send_to(&answer, client).await.unwrap();
    let output = request.await.unwrap();
    success(&output, 0);
    assert!(String::from_utf8_lossy(&output.stdout).contains("192.0.2.55"));
}

#[tokio::test]
#[ignore = "requires QEMU/KVM, pinned control fixture, rebuilt static guest agent and static BusyBox shell"]
async fn real_qemu_native_cli() {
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
    // The CLI runs on the machines API, over the `fixture` image loaded into the catalog.
    let host = launch_with(root.path(), Some(&agent), Some(&shell), false);
    fs::write(&host.gate, b"").unwrap();
    let socket = root.path().join("host.sock");
    let observer = timeout(WAIT, channel(socket.clone())).await.unwrap();
    load_fixtures(&observer, root.path()).await;
    // Bare `nestlet run` opens `alpine`: the fixture stands in for it (no registry here).
    load_layout(&observer, root.path(), "oci", "alpine").await;
    two_terminals(&socket).await;
    let shared_view = capture(
        &socket,
        &[
            "run",
            "--rm",
            "fixture",
            "/bin/sh",
            "-ec",
            "test -r /proc/self/stat; test -r /proc/meminfo",
        ],
        None,
    )
    .await;
    success(&shared_view, 0);

    // A process that joins the workspace mount namespace (`docker exec` does) sees the image.
    let joined = capture(
        &socket,
        &[
            "run",
            "--rm",
            "fixture",
            "/bin/sh",
            "-ec",
            "/bin/busybox nsenter -t $$ -m /bin/busybox cat /preserved.txt",
        ],
        None,
    )
    .await;
    success(&joined, 0);
    assert_eq!(joined.stdout, b"preserved lower file\n");

    let term_probe = "printf 'guest-term=<%s>\\n' \"${TERM-unset}\"";
    let mut tty = Terminal::start(
        &socket,
        &[
            "run",
            "--rm",
            "-it",
            "fixture",
            "/bin/busybox",
            "sh",
            "-c",
            term_probe,
        ],
    );
    tty.read_until(b"guest-term=<nestlet-test-term>").await;
    tty.finished(0).await;

    let piped = capture(
        &socket,
        &[
            "run",
            "--rm",
            "fixture",
            "/bin/busybox",
            "sh",
            "-c",
            term_probe,
        ],
        None,
    )
    .await;
    success(&piped, 0);
    assert_eq!(piped.stdout, b"guest-term=<unset>\n");

    controlled_dns(&socket).await;
    let listener = TcpListener::bind((host_address(), 0)).await.unwrap();
    let url = format!("http://{}/nestlet-network", listener.local_addr().unwrap());
    let run_socket = socket.clone();
    let run_url = url.clone();
    let networked = tokio::spawn(async move {
        capture(
            &run_socket,
            &[
                "run",
                "--rm",
                "--network",
                "fixture",
                "/bin/busybox",
                "wget",
                "-qO-",
                &run_url,
            ],
            None,
        )
        .await
    });
    let (mut connection, _) = timeout(WAIT, listener.accept())
        .await
        .expect("networked guest did not connect")
        .unwrap();
    let inventory: wire::ListMachinesResponse = rpc(
        &observer,
        "/nestlet.machines.v1.MachinesService/ListMachines",
        wire::ListMachinesRequest::default(),
    )
    .await;
    // Destroyed machines stay listed for a while; `nestlet ps` omits them.
    let live: Vec<_> = inventory
        .machines
        .iter()
        .filter(|machine| machine.state() != wire::MachineState::Destroyed)
        .collect();
    assert_eq!(live.len(), 1, "{inventory:?}");
    let status = live[0];
    assert_eq!(status.state(), wire::MachineState::Running);
    assert!(
        status.forward.is_none(),
        "networked run advertised a forward"
    );
    let mut request = [0; b"GET /nestlet-network ".len()];
    timeout(WAIT, connection.read_exact(&mut request))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&request, b"GET /nestlet-network ");
    connection.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 22\r\nConnection: close\r\n\r\ncontrolled-network-ok\n").await.unwrap();
    drop(connection);
    let output = networked.await.unwrap();
    success(&output, 0);
    assert_eq!(output.stdout, b"controlled-network-ok\n");
    assert!(output.stderr.is_empty());

    let offline = capture(
        &socket,
        &[
            "run",
            "--rm",
            "fixture",
            "/bin/busybox",
            "wget",
            "-qO-",
            &url,
        ],
        None,
    )
    .await;
    success(&offline, 1);
    assert!(offline.stdout.is_empty());
    assert!(
        timeout(Duration::from_millis(300), listener.accept())
            .await
            .is_err(),
        "subsequent offline run reached host listener"
    );

    let defaults = capture(&socket, &["run", "--rm", "fixture"], None).await;
    success(&defaults, 17);
    assert_eq!(defaults.stdout, b"oci-default-argv\n");
    let explicit = capture(
        &socket,
        &["run", "--rm", "-i", "fixture", "/workload", "stdio-probe"],
        Some(b"b"),
    )
    .await;
    success(&explicit, 24);
    assert_eq!(explicit.stdout, b"stdout:b\n");
    assert_eq!(explicit.stderr, b"stderr\n");
    let tty_only = capture(&socket, &["run", "--rm", "-t", "fixture"], None).await;
    success(&tty_only, 17);
    assert_eq!(tty_only.stdout, b"oci-default-argv\r\n");
    let not_tty = capture(&socket, &["run", "--rm", "-it", "fixture"], None).await;
    assert!(!not_tty.status.success());
    assert!(String::from_utf8_lossy(&not_tty.stderr).contains("requires a terminal"));

    // No host at the socket: nothing is spawned or created, and the message says how to get one.
    let missing = root.path().join("missing.sock");
    let result = capture(&missing, &["ps"], None).await;
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    let message = String::from_utf8_lossy(&result.stderr);
    assert!(
        message.contains("nestlet daemon install") && message.contains("nestletd"),
        "{message}"
    );
    assert!(!missing.exists());
    // `--host` beats NESTLET_HOST.
    let flag = Command::new(CLI)
        .arg("--host")
        .arg(&socket)
        .arg("ps")
        .env("NESTLET_HOST", &missing)
        .output()
        .unwrap();
    success(&flag, 0);
    assert!(!host.has_instance_files());
}

#[tokio::test]
#[ignore = "requires QEMU/KVM, pinned control fixture, rebuilt static guest agent and static BusyBox shell"]
async fn real_qemu_guest_statistics() {
    let agent = PathBuf::from(env::var_os("NESTLET_FOREGROUND_AGENT").unwrap());
    let shell = PathBuf::from(env::var_os("NESTLET_CLI_SMOKE_SHELL").unwrap());
    let root = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let host = launch_with(root.path(), Some(&agent), Some(&shell), true);
    fs::write(&host.gate, b"").unwrap();
    let observer = timeout(WAIT, channel(root.path().join("host.sock")))
        .await
        .unwrap();
    load_fixtures(&observer, root.path()).await;
    load_layout(&observer, root.path(), "oci", "alpine").await;
    let socket = root.path().join("host.sock");
    let probe = "test \"$$\" -eq 2 || { echo \"unexpected namespace PID: $$\" >&2; exit 1; }; \
                 test -r /proc/stat && test -r /proc/meminfo || { echo 'missing proc metrics' >&2; exit 1; }; \
                 if /bin/busybox readlink /proc/1/root; then echo 'PID 1 root visible' >&2; exit 1; fi; \
                 echo guest-statistics-ok";
    let output = capture(
        &socket,
        &["run", "--rm", "fixture", "/bin/sh", "-ec", probe],
        None,
    )
    .await;
    success(&output, 0);
    assert_eq!(output.stdout, b"guest-statistics-ok\n");

    let mut attached = Terminal::start(&socket, &["run", "--rm"]);
    attached.send(b"printf 'stats-%s\\n' attached\n").await;
    attached.read_until(b"stats-attached").await;
    let pid = i32::try_from(attached.child.id()).unwrap();
    assert_eq!(unsafe { libc::kill(pid, libc::SIGTERM) }, 0);
    attached.finished(1).await;

    let empty = capture(&socket, &["ps"], None).await;
    success(&empty, 0);
    assert_eq!(empty.stdout, b"NAME\tSTATUS\tIMAGE\tUPTIME\tRESOURCES\n");
    assert!(!host.has_instance_files());
}

/// The machine id a detached `run` names on stderr.
pub(super) fn kept_machine(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    let id = text
        .strip_prefix("machine ")
        .and_then(|rest| rest.split_once(" keeps running: nestlet exec -it "))
        .unwrap_or_else(|| panic!("no keeps-running message: {text}"))
        .0;
    assert!(
        text.contains(&format!("nestlet rm -f {id} to remove")),
        "{text}"
    );
    id.to_owned()
}

#[tokio::test]
#[ignore = "requires QEMU/KVM, pinned control fixture, rebuilt static guest agent and static BusyBox shell"]
async fn real_qemu_detached_cli() {
    let agent = PathBuf::from(env::var_os("NESTLET_FOREGROUND_AGENT").unwrap());
    let shell = PathBuf::from(env::var_os("NESTLET_CLI_SMOKE_SHELL").unwrap());
    let root = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let host = launch_with(root.path(), Some(&agent), Some(&shell), false);
    fs::write(&host.gate, b"").unwrap();
    let socket = root.path().join("host.sock");
    let observer = timeout(WAIT, channel(socket.clone())).await.unwrap();
    load_fixtures(&observer, root.path()).await;
    let table = |output: &Output| String::from_utf8_lossy(&output.stdout).into_owned();

    // `run` leaves the machine running, and its exit code is the command's.
    let first = capture(
        &socket,
        &[
            "run",
            "--name",
            "box",
            "fixture",
            "/bin/sh",
            "-c",
            "echo detached > /marker; exit 5",
        ],
        None,
    )
    .await;
    success(&first, 5);
    let id = kept_machine(&first.stderr);
    let ps = capture(&socket, &["ps"], None).await;
    success(&ps, 0);
    assert!(
        table(&ps).contains("box\trunning\tfixture\t"),
        "{}",
        table(&ps)
    );

    // `exec` enters the same machine, by id and by name.
    for reference in [id.as_str(), "box"] {
        let seen = capture(
            &socket,
            &["exec", reference, "/bin/busybox", "cat", "/marker"],
            None,
        )
        .await;
        success(&seen, 0);
        assert_eq!(seen.stdout, b"detached\n");
    }
    let unknown = capture(&socket, &["exec", "nope", "/bin/busybox", "true"], None).await;
    assert!(!unknown.status.success());
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("nope"));

    // `rm` refuses a running machine; `stop` and `start` change its state.
    let refused = capture(&socket, &["rm", "box"], None).await;
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("is running: stop it first or use rm -f")
    );
    let stopped = capture(&socket, &["stop", "box"], None).await;
    success(&stopped, 0);
    assert_eq!(table(&stopped), format!("{id}\n"));
    let ps = capture(&socket, &["ps"], None).await;
    assert!(table(&ps).contains("box\tstopped\tfixture\t"));
    let started = capture(&socket, &["start", id.as_str()], None).await;
    success(&started, 0);
    assert_eq!(table(&started), format!("{id}\n"));
    let ps = capture(&socket, &["ps"], None).await;
    assert!(table(&ps).contains("box\trunning\tfixture\t"));
    let again = capture(&socket, &["start", "box"], None).await;
    assert!(!again.status.success(), "start of a running machine");

    let removed = capture(&socket, &["rm", "-f", "box"], None).await;
    success(&removed, 0);
    assert_eq!(table(&removed), format!("{id}\n"));
    let ps = capture(&socket, &["ps"], None).await;
    assert_eq!(ps.stdout, b"NAME\tSTATUS\tIMAGE\tUPTIME\tRESOURCES\n");

    // `--rm` keeps the machine only as long as the command runs.
    let temporary = capture(
        &socket,
        &["run", "--rm", "fixture", "/bin/busybox", "true"],
        None,
    )
    .await;
    success(&temporary, 0);
    assert!(temporary.stderr.is_empty());
    let ps = capture(&socket, &["ps"], None).await;
    assert_eq!(ps.stdout, b"NAME\tSTATUS\tIMAGE\tUPTIME\tRESOURCES\n");
    assert!(!host.has_instance_files());
}

#[tokio::test]
#[ignore = "requires QEMU/KVM, pinned control fixture, rebuilt static guest agent and static BusyBox shell"]
async fn real_qemu_copy_cli() {
    let agent = PathBuf::from(env::var_os("NESTLET_FOREGROUND_AGENT").unwrap());
    let shell = PathBuf::from(env::var_os("NESTLET_CLI_SMOKE_SHELL").unwrap());
    let root = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let host = launch_with(root.path(), Some(&agent), Some(&shell), false);
    fs::write(&host.gate, b"").unwrap();
    let socket = root.path().join("host.sock");
    let observer = timeout(WAIT, channel(socket.clone())).await.unwrap();
    load_fixtures(&observer, root.path()).await;

    let local = tempfile::tempdir().unwrap();
    let path = |name: &str| local.path().join(name).to_str().unwrap().to_owned();
    fs::create_dir_all(path("src/a/node_modules")).unwrap();
    fs::create_dir_all(path("src/node_modules")).unwrap();
    fs::write(path("src/a/file"), "data").unwrap();
    fs::write(path("src/node_modules/x"), "no").unwrap();
    std::os::unix::fs::symlink("a/file", path("src/link")).unwrap();
    // The fixture disk is small: the 200 MiB trial needs a catalog image on a real host.
    let big: Vec<u8> = (0..8u32 << 20).map(|i| (i ^ (i >> 13)) as u8).collect();
    fs::write(path("big"), &big).unwrap();

    let started = capture(
        &socket,
        &["run", "--name", "box", "fixture", "/bin/busybox", "true"],
        None,
    )
    .await;
    success(&started, 0);
    let fails = async |args: &[&str], reason: &str| {
        let output = capture(&socket, args, None).await;
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{args:?}");
        assert!(error.contains(reason), "{args:?}: {error}");
    };
    let ok = async |args: &[&str]| success(&capture(&socket, args, None).await, 0);

    // The fixture image has no `tar` until BusyBox links its applets.
    fails(&["cp", &path("src"), "box:/app"], "no `tar`").await;
    ok(&["exec", "box", "/bin/busybox", "--install", "-s", "/bin"]).await;

    // A new name takes the contents; an existing directory takes the source under its name.
    ok(&["cp", "--exclude", "node_modules", &path("src"), "box:/app"]).await;
    ok(&["exec", "box", "/bin/sh", "-c", "[ -f /app/a/file ] && [ -L /app/link ] && [ ! -e /app/node_modules ] && [ ! -e /app/a/node_modules ]"]).await;
    ok(&["cp", "box:/app", &path("out")]).await;
    assert_eq!(fs::read(path("out/a/file")).unwrap(), b"data");
    assert_eq!(
        fs::read_link(path("out/link")).unwrap(),
        Path::new("a/file")
    );
    ok(&["cp", "box:/app", &path("out")]).await;
    assert_eq!(fs::read(path("out/app/a/file")).unwrap(), b"data");

    ok(&["cp", &path("big"), "box:/var/new/big"]).await;
    ok(&["cp", "box:/var/new/big", &path("back")]).await;
    assert!(fs::read(path("back")).unwrap() == big, "large round trip");

    // A command that ends with input left keeps its exit code; the order of the two ends varies.
    for script in ["exit 3", "exec <&-; sleep 0.1; exit 3"] {
        for _ in 0..20 {
            let args = ["exec", "-i", "box", "/bin/sh", "-c", script];
            success(&capture(&socket, &args, Some(&big)).await, 3);
        }
    }

    fails(&["cp", "box:/nothing", &path("none")], "/nothing").await;
    fails(&["cp", &path("nothing"), "box:/app"], "nothing").await;
    assert!(!Path::new(&path("none")).exists());
    ok(&["stop", "box"]).await;
    fails(&["cp", "box:/app", &path("none")], "is not running").await;
    ok(&["rm", "-f", "box"]).await;
}
