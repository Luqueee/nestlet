//! The CLI in a Windows console, against a host that stands in for the guest.
#![cfg(windows)]

use std::{
    convert::Infallible,
    env,
    ffi::c_void,
    fs::{self, File, OpenOptions},
    future::{Ready, ready},
    io::{self, Read, Write},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::{Path, PathBuf},
    pin::Pin,
    process::{Child, Command, Stdio},
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicU32, Ordering},
        mpsc,
    },
    task::{Context, Poll},
    time::{Duration, Instant},
};

use nestlet_vmm::sys::Access;
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use tokio_stream::wrappers::{ReceiverStream, UnboundedReceiverStream};
use tonic::{
    Request, Response, Status, Streaming,
    body::BoxBody,
    codec::ProstCodec,
    codegen::{Service, http},
    server::{Grpc, NamedService, ServerStreamingService, StreamingService, UnaryService},
    transport::Server,
};
use windows_sys::Win32::{
    Foundation::{INVALID_HANDLE_VALUE, WAIT_OBJECT_0},
    System::{
        Console::{
            COORD, ClosePseudoConsole, CreatePseudoConsole, ENABLE_PROCESSED_OUTPUT,
            ENABLE_WRAP_AT_EOL_OUTPUT, GetConsoleMode, GetConsoleOutputCP, HPCON,
            ReadConsoleOutputCharacterW, ResizePseudoConsole, SetConsoleCtrlHandler,
            SetConsoleMode,
        },
        Pipes::CreatePipe,
        Threading::{
            CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
            EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, InitializeProcThreadAttributeList,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION, STARTF_USESTDHANDLES,
            STARTUPINFOEXW, UpdateProcThreadAttribute, WaitForSingleObject,
        },
    },
};

#[allow(dead_code)]
mod wire {
    tonic::include_proto!("nestlet.machines.v1");
}

use wire::run_machine_process_request::Message as Input;
use wire::run_machine_process_response::Message as Event;

const TIMEOUT: Duration = Duration::from_secs(60);
/// The window of every console at the start.
const ROWS: u16 = 30;
const COLS: u16 = 100;

/// The CLI under test: where Cargo built it, or next to this program on another computer.
fn nestlet() -> PathBuf {
    let built = PathBuf::from(env!("CARGO_BIN_EXE_nestlet"));
    if built.exists() {
        built
    } else {
        env::current_exe().unwrap().with_file_name("nestlet.exe")
    }
}

// The host.

/// One process that the CLI asked for: the test is its guest.
struct Guest {
    start: wire::ProcessStart,
    input: mpsc::Receiver<Input>,
    output: tokio::sync::mpsc::UnboundedSender<Result<wire::RunMachineProcessResponse, Status>>,
}

impl Guest {
    fn send(&self, event: Event) {
        let response = wire::RunMachineProcessResponse {
            message: Some(event),
        };
        self.output.send(Ok(response)).unwrap();
    }

    fn started(&self) {
        self.send(Event::Started(true));
    }

    fn exit(&self) {
        self.send(Event::Exit(wire::ProcessExit {
            outcome: Some(wire::process_exit::Outcome::Code(0)),
        }));
    }

    fn input(&self) -> Input {
        self.input.recv_timeout(TIMEOUT).expect("input of the CLI")
    }

    /// The next bytes of standard input are exactly `keys`.
    fn typed(&self, keys: &str) {
        let mut got = Vec::new();
        while got.len() < keys.len() {
            match self.input.recv_timeout(TIMEOUT) {
                Ok(Input::Stdin(bytes)) => got.extend(bytes),
                other => panic!("{other:?} instead of {keys:?}, after {got:?}"),
            }
        }
        assert_eq!(got, keys.as_bytes());
    }
}

#[derive(Clone)]
struct Fake {
    guests: mpsc::Sender<Guest>,
    deleted: mpsc::Sender<String>,
}

fn machine(state: wire::MachineState) -> wire::Machine {
    wire::Machine {
        machine_id: "m".to_owned(),
        name: "m".to_owned(),
        state: state as i32,
        ..Default::default()
    }
}

impl NamedService for Fake {
    const NAME: &'static str = "nestlet.machines.v1.MachinesService";
}

impl Service<http::Request<BoxBody>> for Fake {
    type Response = http::Response<BoxBody>;
    type Error = Infallible;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Infallible>> + Send>>;

    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, request: http::Request<BoxBody>) -> Self::Future {
        let fake = self.clone();
        Box::pin(async move {
            let method = request.uri().path().rsplit('/').next().unwrap().to_owned();
            Ok(match method.as_str() {
                "ListMachines" => {
                    unary(request, |_: wire::ListMachinesRequest| {
                        wire::ListMachinesResponse {
                            machines: vec![machine(wire::MachineState::Running)],
                            ..Default::default()
                        }
                    })
                    .await
                }
                "CreateMachine" => {
                    unary(request, |_: wire::CreateMachineRequest| {
                        machine(wire::MachineState::Running)
                    })
                    .await
                }
                "DeleteMachine" => {
                    unary(request, |delete: wire::DeleteMachineRequest| {
                        fake.deleted.send(delete.machine_id).unwrap();
                        machine(wire::MachineState::Destroyed)
                    })
                    .await
                }
                "OwnMachine" => {
                    Grpc::new(ProstCodec::default())
                        .server_streaming(Own, request)
                        .await
                }
                "RunMachineProcess" => {
                    Grpc::new(ProstCodec::default())
                        .streaming(Run(fake.guests), request)
                        .await
                }
                other => panic!("the fake host has no {other}"),
            })
        })
    }
}

async fn unary<I, O>(
    request: http::Request<BoxBody>,
    reply: impl FnOnce(I) -> O + Send,
) -> http::Response<BoxBody>
where
    I: prost::Message + Default + 'static,
    O: prost::Message + 'static,
{
    struct Once<F>(Option<F>);
    impl<I, O, F: FnOnce(I) -> O> UnaryService<I> for Once<F> {
        type Response = O;
        type Future = Ready<Result<Response<O>, Status>>;

        fn call(&mut self, request: Request<I>) -> Self::Future {
            let reply = self.0.take().unwrap();
            ready(Ok(Response::new(reply(request.into_inner()))))
        }
    }
    Grpc::new(ProstCodec::<O, I>::default())
        .unary(Once(Some(reply)), request)
        .await
}

/// An owner stream that lasts as long as its client.
struct Own;

impl ServerStreamingService<wire::OwnMachineRequest> for Own {
    type Response = wire::Machine;
    type ResponseStream = tokio_stream::Pending<Result<wire::Machine, Status>>;
    type Future = Ready<Result<Response<Self::ResponseStream>, Status>>;

    fn call(&mut self, _: Request<wire::OwnMachineRequest>) -> Self::Future {
        ready(Ok(Response::new(tokio_stream::pending())))
    }
}

struct Run(mpsc::Sender<Guest>);

impl StreamingService<wire::RunMachineProcessRequest> for Run {
    type Response = wire::RunMachineProcessResponse;
    type ResponseStream = UnboundedReceiverStream<Result<Self::Response, Status>>;
    type Future =
        Pin<Box<dyn Future<Output = Result<Response<Self::ResponseStream>, Status>> + Send>>;

    fn call(
        &mut self,
        request: Request<Streaming<wire::RunMachineProcessRequest>>,
    ) -> Self::Future {
        let guests = self.0.clone();
        Box::pin(async move {
            let mut requests = request.into_inner();
            let Some(Input::Start(start)) = requests.message().await?.and_then(|r| r.message)
            else {
                return Err(Status::invalid_argument("no start"));
            };
            let (sent, input) = mpsc::channel();
            tokio::spawn(async move {
                while let Ok(Some(request)) = requests.message().await {
                    if sent.send(request.message.unwrap()).is_err() {
                        break;
                    }
                }
            });
            let (output, responses) = tokio::sync::mpsc::unbounded_channel();
            guests
                .send(Guest {
                    start,
                    input,
                    output,
                })
                .unwrap();
            Ok(Response::new(UnboundedReceiverStream::new(responses)))
        })
    }
}

/// A fake host behind a pipe of its own, for as long as the test program runs.
struct Host {
    pipe: String,
    guests: mpsc::Receiver<Guest>,
    deleted: mpsc::Receiver<String>,
}

impl Host {
    fn start() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let pipe = format!(
            r"\\.\pipe\nestlet-console-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let (guests, guest) = mpsc::channel();
        let (deleted, deletion) = mpsc::channel();
        let (ready, listening) = mpsc::channel();
        let name = pipe.clone();
        std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(serve(name, Fake { guests, deleted }, ready));
        });
        listening.recv_timeout(TIMEOUT).unwrap();
        Self {
            pipe,
            guests: guest,
            deleted: deletion,
        }
    }

    fn guest(&self) -> Guest {
        self.guests.recv_timeout(TIMEOUT).expect("a process")
    }
}

/// The CLI only talks to a pipe that its user owns.
fn instance(name: &str, first: bool) -> NamedPipeServer {
    let access = Access::user_only().unwrap();
    let mut attributes = access.attributes();
    // SAFETY: `attributes` is a valid structure, and it and `access` outlive the call.
    unsafe {
        ServerOptions::new()
            .first_pipe_instance(first)
            .create_with_security_attributes_raw(name, (&raw mut attributes).cast())
    }
    .unwrap()
}

async fn serve(name: String, fake: Fake, ready: mpsc::Sender<()>) {
    let mut next = instance(&name, true);
    ready.send(()).unwrap();
    let (connections, incoming) = tokio::sync::mpsc::channel(1);
    tokio::spawn(async move {
        loop {
            // A client that left before it was served.
            while next.connect().await.is_err() {
                next.disconnect().unwrap();
            }
            let mut pipe = std::mem::replace(&mut next, instance(&name, false));
            // tonic serves this kind of stream as it is.
            let (near, mut far) = tokio::io::duplex(1 << 16);
            tokio::spawn(async move { tokio::io::copy_bidirectional(&mut pipe, &mut far).await });
            if connections.send(Ok::<_, io::Error>(near)).await.is_err() {
                return;
            }
        }
    });
    Server::builder()
        .add_service(fake)
        .serve_with_incoming(ReceiverStream::new(incoming))
        .await
        .unwrap();
}

// The console.

/// A program in a pseudo console, as a terminal window runs one.
struct Console {
    pty: Option<HPCON>,
    keys: File,
    screen: mpsc::Receiver<Vec<u8>>,
    shown: Vec<u8>,
    process: OwnedHandle,
}

fn pipe() -> (File, File) {
    let (mut read, mut write) = (null_mut(), null_mut());
    // SAFETY: both handles are writable; each is owned once.
    unsafe {
        assert_ne!(CreatePipe(&mut read, &mut write, null(), 0), 0);
        (File::from_raw_handle(read), File::from_raw_handle(write))
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

impl Console {
    fn spawn(program: &Path, args: &[&str], extra: &[(&str, &str)]) -> Self {
        let (input, keys) = pipe();
        let (mut output, drawn) = pipe();
        let mut pty = Default::default();
        let size = COORD {
            X: COLS as i16,
            Y: ROWS as i16,
        };
        // SAFETY: the handles are open and `pty` is writable.
        let created = unsafe {
            CreatePseudoConsole(
                size,
                input.as_raw_handle(),
                drawn.as_raw_handle(),
                0,
                &mut pty,
            )
        };
        assert_eq!(created, 0, "cannot create a pseudo console");
        drop((input, drawn));
        let (show, screen) = mpsc::channel();
        std::thread::spawn(move || {
            let mut bytes = [0; 4096];
            while let Ok(length @ 1..) = output.read(&mut bytes) {
                if show.send(bytes[..length].to_vec()).is_err() {
                    break;
                }
            }
        });

        let line = std::iter::once(program.to_str().unwrap())
            .chain(args.iter().copied())
            .map(|argument| format!("\"{argument}\""))
            .collect::<Vec<_>>()
            .join(" ");
        let mut line = wide(&line);
        let environment: Vec<u16> = env::vars()
            .filter(|(key, _)| key != "NO_COLOR" && key != "TERM")
            .chain(extra.iter().map(|&(k, v)| (k.to_owned(), v.to_owned())))
            .flat_map(|(key, value)| wide(&format!("{key}={value}")))
            .chain([0])
            .collect();

        let mut size = 0;
        // SAFETY: a null list only asks for the size.
        unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size) };
        let mut list = vec![0usize; size.div_ceil(size_of::<usize>())];
        let attributes = list.as_mut_ptr().cast();
        let mut startup = STARTUPINFOEXW::default();
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        // Or the child would take the redirected streams of the test instead of the console.
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = INVALID_HANDLE_VALUE;
        startup.StartupInfo.hStdOutput = INVALID_HANDLE_VALUE;
        startup.StartupInfo.hStdError = INVALID_HANDLE_VALUE;
        startup.lpAttributeList = attributes;
        let mut process = PROCESS_INFORMATION::default();
        // SAFETY: the list has the size asked for, and every pointer outlives its call.
        unsafe {
            assert_ne!(
                InitializeProcThreadAttributeList(attributes, 1, 0, &mut size),
                0
            );
            assert_ne!(
                UpdateProcThreadAttribute(
                    attributes,
                    0,
                    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                    pty as *const c_void,
                    size_of::<HPCON>(),
                    null_mut(),
                    null(),
                ),
                0
            );
            let started = CreateProcessW(
                null(),
                line.as_mut_ptr(),
                null(),
                null(),
                0,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                environment.as_ptr().cast(),
                null(),
                &startup.StartupInfo,
                &mut process,
            );
            assert_ne!(started, 0, "{}", io::Error::last_os_error());
            DeleteProcThreadAttributeList(attributes);
        }
        // SAFETY: both handles are new and owned once.
        let (process, _thread) = unsafe {
            (
                OwnedHandle::from_raw_handle(process.hProcess),
                OwnedHandle::from_raw_handle(process.hThread),
            )
        };
        Self {
            pty: Some(pty),
            keys,
            screen,
            shown: Vec::new(),
            process,
        }
    }

    fn send(&mut self, keys: &str) {
        self.keys.write_all(keys.as_bytes()).unwrap();
    }

    fn resize(&self, rows: u16, cols: u16) {
        let size = COORD {
            X: cols as i16,
            Y: rows as i16,
        };
        // SAFETY: the pseudo console is open.
        assert_eq!(unsafe { ResizePseudoConsole(self.pty.unwrap(), size) }, 0);
    }

    /// What it has drawn, without escape sequences or spaces: the console moves the cursor over
    /// some of those.
    fn text(&self) -> String {
        let drawn = String::from_utf8_lossy(&self.shown);
        let mut chars = drawn.chars();
        let mut text = String::new();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                match chars.next() {
                    Some('[') => {
                        chars.find(|c| ('@'..='~').contains(c));
                    }
                    Some(']') => {
                        chars.find(|&c| c == '\x07');
                    }
                    _ => {}
                }
            } else if !c.is_whitespace() {
                text.push(c);
            }
        }
        text
    }

    fn wait_for(&mut self, shown: &str) {
        let wanted: String = shown.split_whitespace().collect();
        let end = Instant::now() + TIMEOUT;
        while !self.text().contains(&wanted) {
            let left = end.saturating_duration_since(Instant::now());
            let more = self.screen.recv_timeout(left).unwrap_or_else(|_| {
                panic!(
                    "no {shown:?} on the screen: {:?}",
                    String::from_utf8_lossy(&self.shown)
                )
            });
            self.shown.extend(more);
        }
    }

    fn exit_code(&self) -> u32 {
        let process = self.process.as_raw_handle();
        let mut code = 0;
        // SAFETY: the handle is open and `code` is writable.
        unsafe {
            assert_eq!(
                WaitForSingleObject(process, TIMEOUT.as_millis() as u32),
                WAIT_OBJECT_0,
                "still running: {}",
                self.text()
            );
            assert_ne!(GetExitCodeProcess(process, &mut code), 0);
        }
        code
    }

    /// What closing the window does.
    fn close(&mut self) {
        if let Some(pty) = self.pty.take() {
            // SAFETY: it is open and closed once.
            unsafe { ClosePseudoConsole(pty) };
        }
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        self.close();
    }
}

/// The CLI in a console, started by a helper that compares the console before and after.
struct Attached {
    console: Console,
    report: PathBuf,
    _dir: tempfile::TempDir,
}

impl Attached {
    fn new(args: &[&str]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let report = dir.path().join("console");
        let console = Console::spawn(
            &env::current_exe().unwrap(),
            &["console_helper", "--exact", "--nocapture"],
            &[
                ("NESTLET_CONSOLE_REPORT", report.to_str().unwrap()),
                ("NESTLET_CONSOLE_ARGS", &args.join("\n")),
            ],
        );
        Self {
            console,
            report,
            _dir: dir,
        }
    }

    /// The CLI ended with `code` and left the console as it found it, and every escape sequence of
    /// its colors was interpreted. Returns the text of the window.
    fn ended(&self, code: i32) -> String {
        assert_eq!(self.console.exit_code(), 0, "{}", self.console.text());
        let report = fs::read_to_string(&self.report).unwrap();
        let [ended, before, after, window] = report.lines().collect::<Vec<_>>()[..] else {
            panic!("{report}");
        };
        assert_eq!(ended, code.to_string(), "{window}");
        assert_eq!(after, before, "the console was not restored");
        assert!(!window.contains("[0m"), "{window}");
        window.to_owned()
    }
}

fn open_console(name: &str) -> File {
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(name)
        .unwrap()
}

fn set_output_mode(mode: u32) {
    let console = open_console("CONOUT$");
    // SAFETY: the handle is open.
    let set = unsafe { SetConsoleMode(console.as_raw_handle(), mode) };
    assert_ne!(set, 0, "{}", io::Error::last_os_error());
}

/// The text of the window. A sequence that was not interpreted is there as it was written, which
/// the output of a pseudo console does not tell apart.
fn window_text() -> String {
    let console = open_console("CONOUT$");
    let mut text = vec![0; usize::from(ROWS) * usize::from(COLS)];
    let mut read = 0;
    let start = COORD { X: 0, Y: 0 };
    // SAFETY: `text` is writable for the length given and `read` outlives the call.
    let done = unsafe {
        ReadConsoleOutputCharacterW(
            console.as_raw_handle(),
            text.as_mut_ptr(),
            text.len() as u32,
            start,
            &mut read,
        )
    };
    assert_ne!(done, 0, "{}", io::Error::last_os_error());
    String::from_utf16_lossy(&text[..read as usize])
}

/// Input mode, output mode and output code page of the console of this process.
fn console_state() -> [u32; 3] {
    let mode = |name| {
        let console = open_console(name);
        let mut mode = 0;
        // SAFETY: the handle is open and `mode` is writable.
        let read = unsafe { GetConsoleMode(console.as_raw_handle(), &mut mode) };
        assert_ne!(read, 0, "{name}: {}", io::Error::last_os_error());
        mode
    };
    // SAFETY: the call takes no pointer.
    let code_page = unsafe { GetConsoleOutputCP() };
    [mode("CONIN$"), mode("CONOUT$"), code_page]
}

unsafe extern "system" fn stay(_event: u32) -> windows_sys::core::BOOL {
    1
}

/// Not a test: what `Attached` runs inside the console.
#[test]
fn console_helper() {
    let Ok(report) = env::var("NESTLET_CONSOLE_REPORT") else {
        return;
    };
    // Ctrl-C and Ctrl-Break reach every process of the console: this one stays to report. A runner
    // may have started the tests with Ctrl-C ignored, which children inherit.
    // SAFETY: the handler is a plain function.
    unsafe {
        SetConsoleCtrlHandler(None, 0);
        SetConsoleCtrlHandler(Some(stay), 1);
    }
    // The classic console starts without escape sequences: the CLI has to turn them on.
    set_output_mode(ENABLE_PROCESSED_OUTPUT | ENABLE_WRAP_AT_EOL_OUTPUT);
    let before = console_state();
    let args = env::var("NESTLET_CONSOLE_ARGS").unwrap();
    let status = Command::new(nestlet())
        .args(args.split('\n'))
        .status()
        .unwrap();
    let after = console_state();
    let code = status.code().unwrap();
    let window = window_text();
    fs::write(report, format!("{code}\n{before:?}\n{after:?}\n{window}")).unwrap();
}

// The tests.

#[test]
fn keys_sizes_and_split_output_cross_a_terminal() {
    let host = Host::start();
    let mut cli = Attached::new(&["--host", &host.pipe, "exec", "-it", "m", "sh"]);
    let guest = host.guest();
    assert!(guest.start.stdin);
    assert_eq!(
        guest.start.terminal,
        Some(wire::TerminalSize {
            rows: ROWS.into(),
            cols: COLS.into()
        })
    );
    assert_eq!(guest.start.env.len(), 1);
    assert_eq!(guest.start.env[0].value, "xterm");
    guest.started();

    // Enter, Ctrl-C, Ctrl-Z, Ctrl-D, arrow up and a letter that takes two bytes.
    for keys in ["echo hi\r", "\x03", "\x1a", "\x04", "\x1b[A", "ñ"] {
        cli.console.send(keys);
        guest.typed(keys);
    }
    // An emoji as Windows Terminal sends it, a key event for each UTF-16 half. They are read apart.
    cli.console.send("\x1b[0;0;55357;1;0;1_");
    std::thread::sleep(Duration::from_millis(300));
    cli.console.send("\x1b[0;0;56832;1;0;1_");
    guest.typed("😀");

    // Two characters cut in pieces, then a byte that is no text.
    for piece in [
        &b"split \xc3"[..],
        b"\xb1 \xf0\x9f",
        b"\x98\x80 whole \xff end",
    ] {
        guest.send(Event::Stdout(piece.to_vec()));
        std::thread::sleep(Duration::from_millis(100));
    }
    cli.console.wait_for("split ñ 😀 whole \u{fffd} end");

    cli.console.resize(40, 120);
    match guest.input() {
        Input::Resize(size) => assert_eq!((size.rows, size.cols), (40, 120)),
        other => panic!("{other:?} instead of a resize"),
    }
    guest.exit();
    cli.ended(0);
}

#[test]
fn the_console_is_restored_after_an_error_of_the_host() {
    let host = Host::start();
    let mut cli = Attached::new(&["--host", &host.pipe, "exec", "-it", "m", "sh"]);
    let guest = host.guest();
    guest.started();
    guest.output.send(Err(Status::unavailable("gone"))).unwrap();
    cli.console.wait_for("nestlet: attachment lost: gone");
    cli.ended(1);
}

#[test]
fn ctrl_break_ends_a_run_and_deletes_its_machine() {
    let host = Host::start();
    let mut cli = Attached::new(&["--host", &host.pipe, "run", "--rm", "-it", "alpine", "sh"]);
    let guest = host.guest();
    guest.started();
    // A key event of Windows, which only a terminal can send: Ctrl with the Break key.
    cli.console.send("\x1b[3;70;3;1;8;1_");
    cli.console.wait_for("attachment interrupted");
    assert_eq!(host.deleted.recv_timeout(TIMEOUT).unwrap(), "m");
    cli.ended(1);
}

#[test]
fn ctrl_c_without_a_terminal_ends_the_attachment() {
    let host = Host::start();
    let mut cli = Attached::new(&["--host", &host.pipe, "exec", "m", "sleep"]);
    let guest = host.guest();
    guest.started();
    guest.send(Event::Stdout(b"asleep".to_vec()));
    cli.console.wait_for("asleep");
    cli.console.send("\x03");
    cli.console.wait_for("attachment interrupted");
    cli.ended(1);
}

#[test]
fn closing_the_window_deletes_the_machine_of_a_run() {
    let host = Host::start();
    let mut console = Console::spawn(
        &nestlet(),
        &["--host", &host.pipe, "run", "--rm", "-it", "alpine", "sh"],
        &[],
    );
    let guest = host.guest();
    guest.started();
    guest.send(Event::Stdout(b"open".to_vec()));
    console.wait_for("open");
    console.close();
    assert_eq!(host.deleted.recv_timeout(TIMEOUT).unwrap(), "m");
}

#[test]
fn colors_are_drawn_and_the_console_is_left_as_it_was() {
    let mut cli = Attached::new(&["help"]);
    cli.console
        .wait_for("Run and manage lightweight virtual machines.");
    let window = cli.ended(0);
    // A colored heading is among what was checked.
    assert!(window.contains("SYSTEM"), "{window}");
}

/// Every byte, among the line endings that a text mode would convert.
fn binary() -> Vec<u8> {
    (0..=255)
        .chain(*b"\r\n\n\r\x1a")
        .cycle()
        .take(100_000)
        .collect()
}

fn redirected(host: &Host, args: &[&str], stdin: Stdio, stdout: Stdio) -> Child {
    Command::new(nestlet())
        .args(["--host", &host.pipe])
        .args(args)
        .stdin(stdin)
        .stdout(stdout)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

#[test]
fn redirected_output_is_the_bytes_of_the_guest() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("out");
    let bytes = binary();
    for to_file in [true, false] {
        let host = Host::start();
        let stdout = if to_file {
            File::create(&file).unwrap().into()
        } else {
            Stdio::piped()
        };
        let child = redirected(&host, &["exec", "m", "cat"], Stdio::null(), stdout);
        let guest = host.guest();
        let answer = std::thread::spawn({
            let bytes = bytes.clone();
            move || {
                guest.started();
                for piece in bytes.chunks(1000) {
                    guest.send(Event::Stdout(piece.to_vec()));
                    guest.send(Event::Stderr(piece.to_vec()));
                }
                guest.exit();
                guest
            }
        });
        // Reads both pipes while the CLI writes them.
        let output = child.wait_with_output().unwrap();
        answer.join().unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr == bytes, "standard error changed");
        let stdout = if to_file {
            fs::read(&file).unwrap()
        } else {
            output.stdout
        };
        assert!(stdout == bytes, "standard output changed (file: {to_file})");
    }
}

#[test]
fn a_binary_standard_input_arrives_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("in");
    let bytes = binary();
    fs::write(&file, &bytes).unwrap();
    let host = Host::start();
    let input = File::open(&file).unwrap().into();
    let child = redirected(&host, &["exec", "-i", "m", "cat"], input, Stdio::piped());
    let guest = host.guest();
    guest.started();
    let mut got = Vec::new();
    loop {
        match guest.input() {
            Input::Stdin(piece) => got.extend(piece),
            Input::Eof(true) => break,
            other => panic!("{other:?}"),
        }
    }
    assert!(got == bytes, "standard input changed");
    guest.exit();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn a_terminal_needs_a_console_for_its_input() {
    let host = Host::start();
    let child = redirected(
        &host,
        &["exec", "-it", "m", "sh"],
        Stdio::null(),
        Stdio::piped(),
    );
    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("requires a console"), "{error}");
}
