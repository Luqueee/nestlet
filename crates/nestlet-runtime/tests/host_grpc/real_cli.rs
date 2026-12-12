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
    io::unix::AsyncFd,
    time::{sleep, timeout},
};

use super::{POLL, WAIT, channel, launch};

const CLI: &str = env!("CARGO_BIN_EXE_nestlet");

fn command(config: &Path) -> Command {
    let mut command = Command::new(CLI);
    command.env("NESTLET_CONFIG", config);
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
    fn start(config: &Path, args: &[&str]) -> Self {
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
        let mut command = command(config);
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

async fn capture(config: &Path, args: &[&str], input: Option<&[u8]>) -> Output {
    let config = config.to_owned();
    let args: Vec<_> = args.iter().map(|arg| (*arg).to_owned()).collect();
    let input = input.map(<[u8]>::to_vec);
    timeout(
        WAIT,
        tokio::task::spawn_blocking(move || {
            let mut command = command(&config);
            command.args(args).stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            });
            command.stdout(Stdio::piped()).stderr(Stdio::piped());
            let mut child = command.spawn().unwrap();
            if let Some(input) = input {
                child.stdin.take().unwrap().write_all(&input).unwrap();
            }
            child.wait_with_output().unwrap()
        }),
    )
    .await
    .expect("CLI output timed out")
    .unwrap()
}

fn success(output: &Output, code: i32) {
    assert_eq!(
        output.status.code(),
        Some(code),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

async fn two_terminals(config: &Path) {
    let mut shell = Terminal::start(config, &["run"]);
    shell.send(b"printf 'nestlet-shell-%s\\n' ready\n").await;
    shell.read_until(b"nestlet-shell-ready").await;

    let mut observer = Terminal::start(config, &["ps"]);
    let rows = observer.read_until(b"running").await;
    assert!(String::from_utf8_lossy(&rows).contains("fixture"));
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

    let empty = capture(config, &["list"], None).await;
    success(&empty, 0);
    assert_eq!(empty.stdout, b"WORKSPACE ID\tIMAGE\tSTATE\n");

    let mut cancelled = Terminal::start(config, &["run"]);
    cancelled.send(b"printf 'nestlet-%s\\n' cancelled\n").await;
    cancelled.read_until(b"nestlet-cancelled").await;
    let pid = i32::try_from(cancelled.child.id()).unwrap();
    assert_eq!(unsafe { libc::kill(pid, libc::SIGTERM) }, 0);
    cancelled.finished(1).await;
    let empty = capture(config, &["ps"], None).await;
    success(&empty, 0);
    assert_eq!(empty.stdout, b"WORKSPACE ID\tIMAGE\tSTATE\n");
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
    let host = launch(root.path(), Some(&agent), Some(&shell));
    fs::write(&host.gate, b"").unwrap();
    let socket = root.path().join("host.sock");
    let _ready = timeout(WAIT, channel(socket)).await.unwrap();
    let config = root.path().join("host.json");
    two_terminals(&config).await;

    let defaults = capture(&config, &["run", "fixture"], None).await;
    success(&defaults, 17);
    assert_eq!(defaults.stdout, b"oci-default-argv\n");
    let explicit = capture(
        &config,
        &["run", "-i", "fixture", "/workload", "stdio-probe"],
        Some(b"b"),
    )
    .await;
    success(&explicit, 24);
    assert_eq!(explicit.stdout, b"stdout:b\n");
    assert_eq!(explicit.stderr, b"stderr\n");
    let tty_only = capture(&config, &["run", "-t", "fixture"], None).await;
    success(&tty_only, 17);
    assert_eq!(tty_only.stdout, b"oci-default-argv\r\n");
    let not_tty = capture(&config, &["run", "-it", "fixture"], None).await;
    assert!(!not_tty.status.success());
    assert!(String::from_utf8_lossy(&not_tty.stderr).contains("requires a terminal"));

    let mut settings: serde_json::Value =
        serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
    let missing = root.path().join("missing.sock");
    settings["socket"] = serde_json::json!(missing);
    let unavailable = root.path().join("unavailable.json");
    fs::write(&unavailable, serde_json::to_vec(&settings).unwrap()).unwrap();
    let result = capture(&unavailable, &["ps"], None).await;
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    assert!(String::from_utf8_lossy(&result.stderr).contains("host"));
    assert!(!missing.exists());
    assert!(fs::read_dir(&host.runtime).unwrap().next().is_none());
}
