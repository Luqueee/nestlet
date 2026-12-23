#![cfg(target_os = "linux")]

use std::{
    os::fd::{FromRawFd, OwnedFd},
    ptr,
    sync::{Arc, RwLock},
};

use napi::{
    Env, Error, Result, Status,
    bindgen_prelude::{BigInt, Buffer, JsValue, PromiseRaw, ToNapiValue},
};
use napi_derive::napi;
use tokio::{
    io::unix::AsyncFd,
    sync::{mpsc, oneshot},
};

// These declarations mirror the versioned C header. No Rust runtime internals cross this boundary.
#[repr(C)]
#[derive(Clone, Copy)]
struct Bytes {
    data: *const u8,
    len: usize,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct NativeBuffer {
    data: *mut u8,
    len: usize,
}
#[repr(C)]
struct NativeStatus {
    code: i32,
    message: NativeBuffer,
    details: NativeBuffer,
}

unsafe extern "C" {
    fn nestlet_runtime_open_dir_v1(
        abi: u32,
        path: Bytes,
        version: Bytes,
        pin: *const u8,
        engine_limit: u64,
        data_dir: Bytes,
        image_cache_limit: u64,
        out: *mut *mut (),
        status: *mut NativeStatus,
    ) -> i32;
    fn nestlet_runtime_close_v1(runtime: *mut (), status: *mut NativeStatus) -> i32;
    fn nestlet_runtime_free_v1(runtime: *mut ());
    fn nestlet_call_start_v1(runtime: *mut (), method: Bytes, mode: i32, out: *mut *mut ()) -> i32;
    fn nestlet_call_import_disk_v1(
        runtime: *mut (),
        fd: i32,
        id: Bytes,
        role: Bytes,
        out: *mut *mut (),
    ) -> i32;
    fn nestlet_call_send_v1(call: *mut (), message: Bytes) -> i32;
    fn nestlet_call_finish_input_v1(call: *mut ()) -> i32;
    fn nestlet_call_read_fd_v1(call: *mut ()) -> i32;
    fn nestlet_call_write_fd_v1(call: *mut ()) -> i32;
    fn nestlet_call_recv_v1(
        call: *mut (),
        message: *mut NativeBuffer,
        status: *mut NativeStatus,
    ) -> i32;
    fn nestlet_call_cancel_v1(call: *mut ()) -> i32;
    fn nestlet_call_free_v1(call: *mut ());
    fn nestlet_buffer_free_v1(buffer: NativeBuffer);
    fn nestlet_status_free_v1(status: NativeStatus);
}

const OK: i32 = 0;
const WOULD_BLOCK: i32 = 1;
const TERMINAL: i32 = 2;
const QUEUE: usize = 8;
const MAX_MESSAGE: usize = 16 * 1024 * 1024;

fn bytes(value: &[u8]) -> Bytes {
    Bytes {
        data: value.as_ptr(),
        len: value.len(),
    }
}
fn empty_buffer() -> NativeBuffer {
    NativeBuffer {
        data: ptr::null_mut(),
        len: 0,
    }
}
fn empty_status() -> NativeStatus {
    NativeStatus {
        code: 0,
        message: empty_buffer(),
        details: empty_buffer(),
    }
}
fn error(message: impl Into<String>) -> Error {
    Error::new(Status::GenericFailure, message.into())
}
fn promise<T, F>(env: Env, future: F) -> Result<PromiseRaw<'static, T>>
where
    T: Send + ToNapiValue + 'static,
    F: Future<Output = Result<T>> + Send + 'static,
{
    let value = env.spawn_future(future)?;
    Ok(PromiseRaw::new(env.raw(), value.raw()))
}
fn result_error(operation: &str, code: i32) -> Error {
    error(format!("{operation} failed (ABI result {code})"))
}
fn copy_buffer(value: NativeBuffer) -> Vec<u8> {
    if value.len == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(value.data, value.len) }.to_vec()
    }
}

#[derive(Clone)]
struct Terminal {
    code: i32,
    message: Vec<u8>,
    details: Vec<u8>,
}
fn take_status(status: NativeStatus) -> Terminal {
    let value = Terminal {
        code: status.code,
        message: copy_buffer(status.message),
        details: copy_buffer(status.details),
    };
    unsafe { nestlet_status_free_v1(status) };
    value
}

struct RuntimeCore {
    raw: usize,
}
unsafe impl Send for RuntimeCore {}
unsafe impl Sync for RuntimeCore {}
impl Drop for RuntimeCore {
    fn drop(&mut self) {
        let raw = self.raw;
        if std::thread::Builder::new()
            .name("nestlet-cleanup".into())
            .spawn(move || unsafe { nestlet_runtime_free_v1(raw as *mut ()) })
            .is_err()
        {
            unsafe { nestlet_runtime_free_v1(raw as *mut ()) };
        }
    }
}

struct CallCore {
    raw: RwLock<usize>,
    terminal: std::sync::Mutex<Option<Terminal>>,
    _runtime: Arc<RuntimeCore>,
}
impl Drop for CallCore {
    fn drop(&mut self) {
        let raw = *self.raw.get_mut().unwrap_or_else(|e| e.into_inner());
        if raw != 0 {
            unsafe { nestlet_call_free_v1(raw as *mut ()) };
        }
    }
}
impl CallCore {
    fn with_raw<T>(&self, f: impl FnOnce(*mut ()) -> T) -> Option<T> {
        let raw = self.raw.read().unwrap_or_else(|e| e.into_inner());
        (*raw != 0).then(|| f(*raw as *mut ()))
    }
    fn release(&self, terminal: Terminal) {
        *self.terminal.lock().unwrap_or_else(|e| e.into_inner()) = Some(terminal);
        let mut raw = self.raw.write().unwrap_or_else(|e| e.into_inner());
        if *raw != 0 {
            unsafe { nestlet_call_free_v1(*raw as *mut ()) };
            *raw = 0;
        }
    }
    fn cached(&self) -> Option<Terminal> {
        self.terminal
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

enum Input {
    Send(Vec<u8>, oneshot::Sender<std::result::Result<(), String>>),
    Finish(oneshot::Sender<std::result::Result<(), String>>),
}
struct Receive(oneshot::Sender<std::result::Result<Received, String>>);
enum Received {
    Message(Vec<u8>),
    Terminal(Terminal),
}

fn duplicated(fd: i32) -> Result<OwnedFd> {
    if fd < 0 {
        return Err(error("native call returned no notification fd"));
    }
    let duplicate = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) };
    if duplicate < 0 {
        return Err(error(format!(
            "duplicate notification fd: {}",
            std::io::Error::last_os_error()
        )));
    }
    Ok(unsafe { OwnedFd::from_raw_fd(duplicate) })
}

async fn readable(fd: &AsyncFd<OwnedFd>) -> std::result::Result<(), String> {
    let mut readiness = fd.readable().await.map_err(|e| e.to_string())?;
    // The ABI owns the level signal. It alone reads and rearms the underlying eventfd.
    readiness.clear_ready();
    Ok(())
}

async fn write_worker(call: Arc<CallCore>, fd: AsyncFd<OwnedFd>, mut queue: mpsc::Receiver<Input>) {
    while let Some(item) = queue.recv().await {
        match item {
            Input::Send(data, done) => {
                let result = loop {
                    let code = call
                        .with_raw(|raw| unsafe { nestlet_call_send_v1(raw, bytes(&data)) })
                        .unwrap_or(TERMINAL);
                    match code {
                        OK => break Ok(()),
                        WOULD_BLOCK => {
                            if let Err(e) = readable(&fd).await {
                                break Err(e);
                            }
                        }
                        TERMINAL => break Err("call is terminal; receive its status".into()),
                        _ => break Err(format!("send failed (ABI result {code})")),
                    }
                };
                let _ = done.send(result);
            }
            Input::Finish(done) => {
                let code = call
                    .with_raw(|raw| unsafe { nestlet_call_finish_input_v1(raw) })
                    .unwrap_or(TERMINAL);
                let _ = done.send(if code == OK {
                    Ok(())
                } else {
                    Err(format!("finish failed (ABI result {code})"))
                });
            }
        }
    }
}

fn read_now(call: &CallCore) -> std::result::Result<Option<Received>, String> {
    if let Some(status) = call.cached() {
        return Ok(Some(Received::Terminal(status)));
    }
    let mut message = empty_buffer();
    let mut status = empty_status();
    let code = call
        .with_raw(|raw| unsafe { nestlet_call_recv_v1(raw, &mut message, &mut status) })
        .unwrap_or(TERMINAL);
    match code {
        OK => {
            let data = copy_buffer(message);
            unsafe { nestlet_buffer_free_v1(message) };
            Ok(Some(Received::Message(data)))
        }
        WOULD_BLOCK => Ok(None),
        TERMINAL => {
            if let Some(existing) = call.cached() {
                return Ok(Some(Received::Terminal(existing)));
            }
            let terminal = take_status(status);
            call.release(terminal.clone());
            Ok(Some(Received::Terminal(terminal)))
        }
        _ => Err(format!("receive failed (ABI result {code})")),
    }
}

async fn read_worker(
    call: Arc<CallCore>,
    fd: AsyncFd<OwnedFd>,
    mut queue: mpsc::Receiver<Receive>,
) {
    while let Some(Receive(done)) = queue.recv().await {
        let result = loop {
            match read_now(&call) {
                Ok(Some(value)) => break Ok(value),
                Ok(None) => {
                    if let Err(e) = readable(&fd).await {
                        break Err(e);
                    }
                }
                Err(error) => break Err(error),
            }
        };
        let _ = done.send(result);
    }
}

#[napi(object)]
pub struct OpenOptions {
    pub path: String,
    pub version: String,
    pub manifest_sha256: Buffer,
    pub engine_limit: BigInt,
    /// Absolute path; the runtime's default when absent.
    pub data_dir: Option<String>,
    /// Bytes; the runtime's default when absent.
    pub image_cache_limit: Option<BigInt>,
}

#[napi(object)]
pub struct GrpcStatus {
    pub code: i32,
    pub message: Buffer,
    pub details: Buffer,
}
#[napi(object)]
pub struct CallResult {
    pub message: Option<Buffer>,
    pub status: Option<GrpcStatus>,
}
impl From<Received> for CallResult {
    fn from(value: Received) -> Self {
        match value {
            Received::Message(data) => Self {
                message: Some(data.into()),
                status: None,
            },
            Received::Terminal(status) => Self {
                message: None,
                status: Some(GrpcStatus {
                    code: status.code,
                    message: status.message.into(),
                    details: status.details.into(),
                }),
            },
        }
    }
}

#[napi]
pub struct Runtime {
    core: Arc<RuntimeCore>,
}
#[napi]
pub struct Call {
    core: Arc<CallCore>,
    input: mpsc::Sender<Input>,
    output: mpsc::Sender<Receive>,
}

fn wrap_call(runtime: Arc<RuntimeCore>, raw: usize) -> Result<Call> {
    let core = Arc::new(CallCore {
        raw: RwLock::new(raw),
        terminal: std::sync::Mutex::new(None),
        _runtime: runtime,
    });
    let read = core
        .with_raw(|raw| unsafe { nestlet_call_read_fd_v1(raw) })
        .unwrap_or(-1);
    let write = core
        .with_raw(|raw| unsafe { nestlet_call_write_fd_v1(raw) })
        .unwrap_or(-1);
    let read = unsafe { AsyncFd::register(duplicated(read)?) }.map_err(|e| error(e.to_string()))?;
    let write =
        unsafe { AsyncFd::register(duplicated(write)?) }.map_err(|e| error(e.to_string()))?;
    let (input, writes) = mpsc::channel(QUEUE);
    let (output, reads) = mpsc::channel(QUEUE);
    tokio::spawn(write_worker(core.clone(), write, writes));
    tokio::spawn(read_worker(core.clone(), read, reads));
    Ok(Call {
        core,
        input,
        output,
    })
}

impl Drop for Call {
    fn drop(&mut self) {
        self.core
            .with_raw(|raw| unsafe { nestlet_call_cancel_v1(raw) });
    }
}

fn unsigned(value: &BigInt, name: &str) -> Result<u64> {
    let (negative, number, exact) = value.get_u64();
    if negative || !exact {
        Err(error(format!("{name} must be a nonnegative u64")))
    } else {
        Ok(number)
    }
}

#[napi]
pub fn open(env: Env, options: OpenOptions) -> Result<PromiseRaw<'static, Runtime>> {
    let pin = options.manifest_sha256.to_vec();
    if pin.len() != 32 {
        return Err(error("manifestSha256 must contain exactly 32 bytes"));
    }
    let engine_limit = unsigned(&options.engine_limit, "engineLimit")?;
    let data_dir = options.data_dir.unwrap_or_default().into_bytes();
    let image_cache_limit = match &options.image_cache_limit {
        Some(limit) => unsigned(limit, "imageCacheLimit")?,
        None => 0,
    };
    let path = options.path.into_bytes();
    let version = options.version.into_bytes();
    promise(env, async move {
        tokio::task::spawn_blocking(move || {
            let mut raw = ptr::null_mut();
            let mut status = empty_status();
            let abi = nestlet_ffi::nestlet_abi_version_v1();
            let code = unsafe {
                nestlet_runtime_open_dir_v1(
                    abi,
                    bytes(&path),
                    bytes(&version),
                    pin.as_ptr(),
                    engine_limit,
                    bytes(&data_dir),
                    image_cache_limit,
                    &mut raw,
                    &mut status,
                )
            };
            if code != OK {
                let failure = take_status(status);
                return Err(error(format!(
                    "open failed (gRPC {}): {}",
                    failure.code,
                    String::from_utf8_lossy(&failure.message)
                )));
            }
            if raw.is_null() {
                return Err(error("open returned a null runtime"));
            }
            Ok(Runtime {
                core: Arc::new(RuntimeCore { raw: raw as usize }),
            })
        })
        .await
        .map_err(|e| error(format!("open worker failed: {e}")))?
    })
}

#[napi]
impl Runtime {
    #[napi]
    pub fn start(
        &self,
        env: Env,
        method: String,
        mode: String,
    ) -> Result<PromiseRaw<'static, Call>> {
        let mode = match mode.as_str() {
            "unary" => 0,
            "client" => 1,
            "server" => 2,
            "bidi" => 3,
            _ => return Err(error("mode must be unary, client, server or bidi")),
        };
        let runtime = self.core.clone();
        promise(env, async move {
            let method = method.into_bytes();
            let native = runtime.clone();
            let raw = tokio::task::spawn_blocking(move || {
                let mut raw = ptr::null_mut();
                let code = unsafe {
                    nestlet_call_start_v1(native.raw as *mut (), bytes(&method), mode, &mut raw)
                };
                if code != OK {
                    return Err(result_error("start", code));
                }
                if raw.is_null() {
                    return Err(error("start returned a null call"));
                }
                Ok(raw as usize)
            })
            .await
            .map_err(|e| error(format!("start worker failed: {e}")))??;
            wrap_call(runtime, raw)
        })
    }

    #[napi]
    pub fn import_disk(
        &self,
        env: Env,
        fd: i32,
        id: String,
        role: String,
    ) -> Result<PromiseRaw<'static, Call>> {
        let runtime = self.core.clone();
        promise(env, async move {
            let native = runtime.clone();
            let raw = tokio::task::spawn_blocking(move || {
                let mut raw = ptr::null_mut();
                let code = unsafe {
                    nestlet_call_import_disk_v1(
                        native.raw as *mut (),
                        fd,
                        bytes(id.as_bytes()),
                        bytes(role.as_bytes()),
                        &mut raw,
                    )
                };
                if code != OK {
                    return Err(result_error("import disk", code));
                }
                if raw.is_null() {
                    return Err(error("import disk returned a null call"));
                }
                Ok(raw as usize)
            })
            .await
            .map_err(|e| error(format!("import disk worker failed: {e}")))??;
            wrap_call(runtime, raw)
        })
    }

    #[napi]
    pub fn close(&self, env: Env) -> Result<PromiseRaw<'static, ()>> {
        let runtime = self.core.clone();
        promise(env, async move {
            tokio::task::spawn_blocking(move || {
                let mut status = empty_status();
                let code = unsafe { nestlet_runtime_close_v1(runtime.raw as *mut (), &mut status) };
                if code == OK {
                    Ok(())
                } else {
                    let failure = take_status(status);
                    Err(error(format!(
                        "close failed (gRPC {}): {}",
                        failure.code,
                        String::from_utf8_lossy(&failure.message)
                    )))
                }
            })
            .await
            .map_err(|e| error(format!("close worker failed: {e}")))?
        })
    }
}

#[napi]
impl Call {
    #[napi]
    pub fn send(&self, env: Env, data: Buffer) -> Result<PromiseRaw<'static, ()>> {
        if data.len() > MAX_MESSAGE {
            return Err(error("message exceeds 16 MiB"));
        }
        let (done, result) = oneshot::channel();
        self.input
            .try_send(Input::Send(data.to_vec(), done))
            .map_err(|_| error("send queue full or closed; await pending sends"))?;
        promise(env, async move {
            result
                .await
                .map_err(|_| error("send worker stopped"))?
                .map_err(error)
        })
    }

    #[napi]
    pub fn finish(&self, env: Env) -> Result<PromiseRaw<'static, ()>> {
        let (done, result) = oneshot::channel();
        self.input
            .try_send(Input::Finish(done))
            .map_err(|_| error("send queue full or closed; await pending sends"))?;
        promise(env, async move {
            result
                .await
                .map_err(|_| error("send worker stopped"))?
                .map_err(error)
        })
    }

    #[napi]
    pub fn receive(&self, env: Env) -> Result<PromiseRaw<'static, CallResult>> {
        let (done, result) = oneshot::channel();
        self.output
            .try_send(Receive(done))
            .map_err(|_| error("receive queue full or closed"))?;
        promise(env, async move {
            result
                .await
                .map_err(|_| error("receive worker stopped"))?
                .map(CallResult::from)
                .map_err(error)
        })
    }

    #[napi]
    pub fn cancel(&self, env: Env) -> Result<PromiseRaw<'static, ()>> {
        let call = self.core.clone();
        promise(env, async move {
            tokio::task::spawn_blocking(move || {
                let code = call
                    .with_raw(|raw| unsafe { nestlet_call_cancel_v1(raw) })
                    .unwrap_or(OK);
                if code == OK {
                    Ok(())
                } else {
                    Err(result_error("cancel", code))
                }
            })
            .await
            .map_err(|e| error(format!("cancel worker failed: {e}")))?
        })
    }
}
