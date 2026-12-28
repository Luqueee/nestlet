#![cfg(target_os = "linux")]
// The ABI dispatcher preserves the tonic status used by the shared runtime.
#![allow(clippy::result_large_err)]

#[cfg(test)]
mod tests;

use std::{
    collections::HashMap,
    ffi::OsStr,
    fs::File,
    io,
    os::{
        fd::{FromRawFd, RawFd},
        unix::ffi::OsStrExt,
    },
    path::Path,
    ptr,
    sync::{Arc, Condvar, Mutex, Weak},
};

use futures_util::{FutureExt, stream};
use nestlet_runtime::{EmbeddedOptions, EmbeddedRuntime, MessageStream, VerifiedEngine};
use tokio::{runtime::Runtime, sync::Notify, task::JoinHandle};
use tokio_stream::StreamExt;
use tonic::{Code, Status};

/// 2: opening takes a data directory and an image cache limit.
const ABI_VERSION: u32 = 2;
const OK: i32 = 0;
const WOULD_BLOCK: i32 = 1;
const TERMINAL: i32 = 2;
const INVALID_ARGUMENT: i32 = 3;
const INTERNAL: i32 = 4;
const INCOMPATIBLE: i32 = 5;
const MAX_MESSAGE: usize = 16 * 1024 * 1024;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Bytes {
    data: *const u8,
    len: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Buffer {
    data: *mut u8,
    len: usize,
}

#[repr(C)]
pub struct CallStatus {
    code: i32,
    message: Buffer,
    details: Buffer,
}

#[repr(C)]
pub struct Asset {
    name: Bytes,
    fd: i32,
}

impl Buffer {
    fn new(bytes: &[u8]) -> Self {
        Self::from_vec(bytes.to_vec())
    }

    fn from_vec(bytes: Vec<u8>) -> Self {
        if bytes.is_empty() {
            return Self {
                data: ptr::null_mut(),
                len: 0,
            };
        }
        let mut bytes = bytes.into_boxed_slice();
        let result = Self {
            data: bytes.as_mut_ptr(),
            len: bytes.len(),
        };
        std::mem::forget(bytes);
        result
    }
}

impl CallStatus {
    fn from_status(status: &Status) -> Self {
        Self {
            code: status.code() as i32,
            message: Buffer::new(status.message().as_bytes()),
            details: Buffer::new(status.details()),
        }
    }
}

unsafe fn bytes<'a>(value: Bytes) -> Result<&'a [u8], i32> {
    if value.len == 0 {
        return Ok(&[]);
    }
    if value.data.is_null() || value.len > isize::MAX as usize {
        return Err(INVALID_ARGUMENT);
    }
    Ok(unsafe { std::slice::from_raw_parts(value.data, value.len) })
}

unsafe fn text<'a>(value: Bytes) -> Result<&'a str, i32> {
    std::str::from_utf8(unsafe { bytes(value)? }).map_err(|_| INVALID_ARGUMENT)
}

unsafe fn set_status(out: *mut CallStatus, status: &Status) {
    if !out.is_null() {
        unsafe { out.write(CallStatus::from_status(status)) };
    }
}

struct Signal {
    fd: RawFd,
    set: bool,
}

impl Signal {
    fn new(set: bool) -> io::Result<Self> {
        let fd = unsafe { libc::eventfd(u32::from(set), libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { fd, set })
    }

    fn set(&mut self, value: bool) {
        if self.set == value {
            return;
        }
        let mut word = 1_u64;
        loop {
            let result = unsafe {
                if value {
                    libc::write(self.fd, (&word as *const u64).cast(), 8)
                } else {
                    libc::read(self.fd, (&mut word as *mut u64).cast(), 8)
                }
            };
            if result == 8 {
                break;
            }
            assert_eq!(
                io::Error::last_os_error().kind(),
                io::ErrorKind::Interrupted,
                "eventfd failed"
            );
        }
        self.set = value;
    }
}

impl Drop for Signal {
    fn drop(&mut self) {
        unsafe { libc::close(self.fd) };
    }
}

struct State {
    input: Option<Vec<u8>>,
    input_closed: bool,
    output: Option<Vec<u8>>,
    terminal: Option<Status>,
    cancelled: bool,
    read: Signal,
    write: Signal,
}

impl State {
    fn refresh(&mut self) {
        self.read
            .set(self.output.is_some() || self.terminal.is_some());
        self.write.set(
            self.input_closed || self.input.is_none() || self.terminal.is_some() || self.cancelled,
        );
    }
}

struct Call {
    state: Mutex<State>,
    input_changed: Notify,
    output_changed: Notify,
    cancelled: Notify,
}

impl Call {
    fn new() -> io::Result<Self> {
        Ok(Self {
            state: Mutex::new(State {
                input: None,
                input_closed: false,
                output: None,
                terminal: None,
                cancelled: false,
                read: Signal::new(false)?,
                write: Signal::new(true)?,
            }),
            input_changed: Notify::new(),
            output_changed: Notify::new(),
            cancelled: Notify::new(),
        })
    }

    fn cancel(&self) {
        let mut state = self.state.lock().unwrap();
        if state.terminal.is_some() {
            return;
        }
        state.cancelled = true;
        state.refresh();
        drop(state);
        self.cancelled.notify_one();
        self.input_changed.notify_one();
        self.output_changed.notify_one();
    }

    async fn cancellation(&self) {
        loop {
            let notified = self.cancelled.notified();
            if self.state.lock().unwrap().cancelled {
                return;
            }
            notified.await;
        }
    }

    async fn next_input(&self) -> Option<Vec<u8>> {
        loop {
            let notified = self.input_changed.notified();
            {
                let mut state = self.state.lock().unwrap();
                if let Some(message) = state.input.take() {
                    state.refresh();
                    return Some(message);
                }
                if state.input_closed || state.cancelled {
                    return None;
                }
            }
            notified.await;
        }
    }

    async fn push_output(&self, message: Vec<u8>) {
        loop {
            let notified = self.output_changed.notified();
            {
                let mut state = self.state.lock().unwrap();
                if state.output.is_none() {
                    state.output = Some(message);
                    state.refresh();
                    return;
                }
            }
            notified.await;
        }
    }

    fn finish(&self, status: Status) {
        let mut state = self.state.lock().unwrap();
        if state.terminal.is_some() {
            return;
        }
        state.terminal = Some(if state.cancelled {
            Status::cancelled("call cancelled")
        } else {
            status
        });
        state.refresh();
    }
}

struct Lifecycle {
    closing: bool,
    result: Option<Result<(), String>>,
    calls: Vec<(Weak<Call>, JoinHandle<()>)>,
}

#[allow(non_camel_case_types)]
pub struct nestlet_runtime_v1 {
    executor: Runtime,
    runtime: Arc<EmbeddedRuntime>,
    lifecycle: Mutex<Lifecycle>,
    closed: Condvar,
}

#[allow(non_camel_case_types)]
pub struct nestlet_call_v1 {
    call: Arc<Call>,
}

impl nestlet_runtime_v1 {
    fn close(&self) -> Result<(), String> {
        let mut lifecycle = self.lifecycle.lock().unwrap();
        loop {
            if let Some(result) = &lifecycle.result {
                return result.clone();
            }
            if !lifecycle.closing {
                break;
            }
            lifecycle = self.closed.wait(lifecycle).unwrap();
        }
        lifecycle.closing = true;
        let calls = std::mem::take(&mut lifecycle.calls);
        drop(lifecycle);
        for (call, _) in &calls {
            if let Some(call) = call.upgrade() {
                call.cancel();
            }
        }
        let result = self.executor.block_on(async {
            let mut errors = Vec::new();
            for (_, task) in calls {
                if let Err(error) = task.await {
                    errors.push(error.to_string());
                }
            }
            if let Err(error) = self.runtime.close().await {
                errors.push(error.to_string());
            }
            if errors.is_empty() {
                Ok(())
            } else {
                Err(errors.join("; "))
            }
        });
        let mut lifecycle = self.lifecycle.lock().unwrap();
        lifecycle.result = Some(result.clone());
        self.closed.notify_all();
        result
    }
}

fn make_runtime(
    create: impl FnOnce() -> io::Result<EmbeddedRuntime>,
) -> io::Result<nestlet_runtime_v1> {
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let runtime = {
        let _entered = executor.enter();
        Arc::new(create()?)
    };
    Ok(nestlet_runtime_v1 {
        executor,
        runtime,
        lifecycle: Mutex::new(Lifecycle {
            closing: false,
            result: None,
            calls: Vec::new(),
        }),
        closed: Condvar::new(),
    })
}

async fn one_request(call: &Call) -> Result<Vec<u8>, Status> {
    let request = call
        .next_input()
        .await
        .ok_or_else(|| Status::invalid_argument("request is missing"))?;
    if call.next_input().await.is_some() {
        return Err(Status::invalid_argument(
            "multiple requests for unary method",
        ));
    }
    Ok(request)
}

async fn dispatch(
    runtime: Arc<EmbeddedRuntime>,
    call: Arc<Call>,
    method: String,
    mode: i32,
) -> Result<(), Status> {
    match mode {
        0 => {
            let request = one_request(&call).await?;
            let response = runtime.unary(&method, &request).await?;
            call.push_output(response).await;
        }
        1 | 3 => {
            let input: MessageStream = Box::pin(stream::unfold(call.clone(), |call| async move {
                call.next_input().await.map(|message| (Ok(message), call))
            }));
            if mode == 1 {
                let response = runtime.client_stream(&method, input).await?;
                call.push_output(response).await;
            } else if method != "RunMachineProcess" {
                return Err(Status::unimplemented("unknown bidirectional method"));
            } else {
                let mut responses = runtime.process_stream(input).await?;
                while let Some(response) = responses.next().await {
                    call.push_output(response?).await;
                }
            }
        }
        2 => {
            let request = one_request(&call).await?;
            let mut responses = runtime.server_stream(&method, &request).await?;
            while let Some(response) = responses.next().await {
                call.push_output(response?).await;
            }
        }
        _ => return Err(Status::invalid_argument("unknown call mode")),
    }
    Ok(())
}

macro_rules! ffi {
    ($body:expr, $fallback:expr) => {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| $body)).unwrap_or($fallback)
    };
}

#[unsafe(no_mangle)]
pub extern "C" fn nestlet_abi_version_v1() -> u32 {
    ABI_VERSION
}

/// # Safety
/// `buffer` must be an unfreed buffer returned by this ABI.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nestlet_buffer_free_v1(buffer: Buffer) {
    ffi!(
        {
            if !buffer.data.is_null() {
                drop(unsafe {
                    Box::from_raw(ptr::slice_from_raw_parts_mut(buffer.data, buffer.len))
                });
            }
        },
        ()
    );
}

/// # Safety
/// `status` must be an unfreed status returned by this ABI.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nestlet_status_free_v1(status: CallStatus) {
    unsafe { nestlet_buffer_free_v1(status.message) };
    unsafe { nestlet_buffer_free_v1(status.details) };
}

/// An empty directory and a zero limit select the defaults.
unsafe fn options(data_dir: Bytes, image_cache_limit: u64) -> Result<EmbeddedOptions, i32> {
    let data_dir = unsafe { bytes(data_dir) }?;
    Ok(EmbeddedOptions {
        data_dir: (!data_dir.is_empty()).then(|| Path::new(OsStr::from_bytes(data_dir)).into()),
        image_cache_limit: (image_cache_limit != 0).then_some(image_cache_limit),
        bridges: Vec::new(),
    })
}

/// # Safety
/// Byte slices, the 32-byte pin and non-null output pointers must remain valid for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nestlet_runtime_open_dir_v1(
    abi_version: u32,
    path: Bytes,
    version: Bytes,
    pin: *const u8,
    engine_limit: u64,
    data_dir: Bytes,
    image_cache_limit: u64,
    out: *mut *mut nestlet_runtime_v1,
    status: *mut CallStatus,
) -> i32 {
    unsafe {
        nestlet_runtime_open_dir_bridges_v1(
            abi_version,
            path,
            version,
            pin,
            engine_limit,
            data_dir,
            image_cache_limit,
            Bytes {
                data: ptr::null(),
                len: 0,
            },
            out,
            status,
        )
    }
}

/// # Safety
/// Byte slices, the 32-byte pin and non-null output pointers must remain valid for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nestlet_runtime_open_dir_bridges_v1(
    abi_version: u32,
    path: Bytes,
    version: Bytes,
    pin: *const u8,
    engine_limit: u64,
    data_dir: Bytes,
    image_cache_limit: u64,
    bridges: Bytes,
    out: *mut *mut nestlet_runtime_v1,
    status: *mut CallStatus,
) -> i32 {
    ffi!(
        {
            if abi_version != ABI_VERSION {
                return INCOMPATIBLE;
            }
            if out.is_null() || pin.is_null() {
                return INVALID_ARGUMENT;
            }
            unsafe { out.write(ptr::null_mut()) };
            let path = match unsafe { bytes(path) } {
                Ok(path) => path,
                Err(error) => return error,
            };
            let version = match unsafe { text(version) } {
                Ok(version) => version,
                Err(error) => return error,
            };
            let pin: [u8; 32] = unsafe { std::slice::from_raw_parts(pin, 32) }
                .try_into()
                .unwrap();
            let mut options = match unsafe { options(data_dir, image_cache_limit) } {
                Ok(options) => options,
                Err(error) => return error,
            };
            let bridges = match unsafe { text(bridges) } {
                Ok(bridges) => bridges,
                Err(error) => return error,
            };
            if !bridges.is_empty() {
                options.bridges = bridges.split(',').map(str::to_owned).collect();
            }
            let result = make_runtime(|| {
                EmbeddedRuntime::new(
                    Path::new(OsStr::from_bytes(path)),
                    version,
                    pin,
                    engine_limit,
                    &options,
                )
            });
            match result {
                Ok(runtime) => {
                    unsafe { out.write(Box::into_raw(Box::new(runtime))) };
                    OK
                }
                Err(error) => {
                    unsafe { set_status(status, &Status::failed_precondition(error.to_string())) };
                    INTERNAL
                }
            }
        },
        INTERNAL
    )
}

/// # Safety
/// Byte slices, asset array, the 32-byte pin and non-null output pointers must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nestlet_runtime_open_fds_v1(
    abi_version: u32,
    manifest: Bytes,
    version: Bytes,
    pin: *const u8,
    assets: *const Asset,
    count: usize,
    engine_limit: u64,
    data_dir: Bytes,
    image_cache_limit: u64,
    out: *mut *mut nestlet_runtime_v1,
    status: *mut CallStatus,
) -> i32 {
    ffi!(
        {
            if abi_version != ABI_VERSION {
                return INCOMPATIBLE;
            }
            if out.is_null() || pin.is_null() || (count != 0 && assets.is_null()) || count > 1024 {
                return INVALID_ARGUMENT;
            }
            unsafe { out.write(ptr::null_mut()) };
            let manifest = match unsafe { bytes(manifest) } {
                Ok(value) => value,
                Err(error) => return error,
            };
            let version = match unsafe { text(version) } {
                Ok(value) => value,
                Err(error) => return error,
            };
            let pin: [u8; 32] = unsafe { std::slice::from_raw_parts(pin, 32) }
                .try_into()
                .unwrap();
            let assets = if count == 0 {
                &[]
            } else {
                unsafe { std::slice::from_raw_parts(assets, count) }
            };
            let mut files = HashMap::new();
            for asset in assets {
                let name = match unsafe { text(asset.name) } {
                    Ok(value) => value.to_owned(),
                    Err(error) => return error,
                };
                let fd = unsafe { libc::fcntl(asset.fd, libc::F_DUPFD_CLOEXEC, 3) };
                if fd < 0 {
                    unsafe {
                        set_status(
                            status,
                            &Status::invalid_argument(io::Error::last_os_error().to_string()),
                        )
                    };
                    return INVALID_ARGUMENT;
                }
                if files
                    .insert(name, unsafe { File::from_raw_fd(fd) })
                    .is_some()
                {
                    return INVALID_ARGUMENT;
                }
            }
            let options = match unsafe { options(data_dir, image_cache_limit) } {
                Ok(options) => options,
                Err(error) => return error,
            };
            let result = make_runtime(|| {
                let engine =
                    VerifiedEngine::from_files(manifest, version, pin, engine_limit, |name| {
                        files.remove(name).ok_or_else(|| {
                            io::Error::new(io::ErrorKind::NotFound, format!("missing asset {name}"))
                        })
                    })?;
                EmbeddedRuntime::from_engine(engine, &options)
            });
            match result {
                Ok(runtime) => {
                    unsafe { out.write(Box::into_raw(Box::new(runtime))) };
                    OK
                }
                Err(error) => {
                    unsafe { set_status(status, &Status::failed_precondition(error.to_string())) };
                    INTERNAL
                }
            }
        },
        INTERNAL
    )
}

/// # Safety
/// `runtime` must be live and `status`, if non-null, must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nestlet_runtime_close_v1(
    runtime: *mut nestlet_runtime_v1,
    status: *mut CallStatus,
) -> i32 {
    ffi!(
        {
            let Some(runtime) = (unsafe { runtime.as_ref() }) else {
                return INVALID_ARGUMENT;
            };
            match runtime.close() {
                Ok(()) => OK,
                Err(error) => {
                    unsafe { set_status(status, &Status::internal(error)) };
                    INTERNAL
                }
            }
        },
        INTERNAL
    )
}

/// # Safety
/// `runtime` must be null or a live handle not in concurrent use.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nestlet_runtime_free_v1(runtime: *mut nestlet_runtime_v1) {
    ffi!(
        {
            if !runtime.is_null() {
                let runtime = unsafe { Box::from_raw(runtime) };
                let _ = runtime.close();
            }
        },
        ()
    );
}

/// # Safety
/// `runtime` and `method` must be live and `out` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nestlet_call_start_v1(
    runtime: *mut nestlet_runtime_v1,
    method: Bytes,
    mode: i32,
    out: *mut *mut nestlet_call_v1,
) -> i32 {
    ffi!(
        {
            let Some(runtime) = (unsafe { runtime.as_ref() }) else {
                return INVALID_ARGUMENT;
            };
            if out.is_null() || !(0..=3).contains(&mode) {
                return INVALID_ARGUMENT;
            }
            unsafe { out.write(ptr::null_mut()) };
            let method = match unsafe { text(method) } {
                Ok(method) if !method.is_empty() => method.to_owned(),
                _ => return INVALID_ARGUMENT,
            };
            let mut lifecycle = runtime.lifecycle.lock().unwrap();
            if lifecycle.closing {
                return TERMINAL;
            }
            lifecycle.calls.retain(|(_, task)| !task.is_finished());
            let call = match Call::new() {
                Ok(call) => Arc::new(call),
                Err(_) => return INTERNAL,
            };
            let worker = call.clone();
            let embedded = runtime.runtime.clone();
            let task = runtime.executor.spawn(async move {
            let result = tokio::select! {
                _ = worker.cancellation() => Err(Status::cancelled("call cancelled")),
                result = std::panic::AssertUnwindSafe(dispatch(embedded, worker.clone(), method, mode)).catch_unwind() =>
                    result.unwrap_or_else(|_| Err(Status::internal("embedded call panicked"))),
            };
            worker.finish(result.err().unwrap_or_else(|| Status::new(Code::Ok, "")));
        });
            lifecycle.calls.push((Arc::downgrade(&call), task));
            unsafe { out.write(Box::into_raw(Box::new(nestlet_call_v1 { call }))) };
            OK
        },
        INTERNAL
    )
}

/// # Safety
/// `runtime` must be live, `out` writable and the byte slices valid for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nestlet_call_import_disk_v1(
    runtime: *mut nestlet_runtime_v1,
    fd: i32,
    id: Bytes,
    role: Bytes,
    out: *mut *mut nestlet_call_v1,
) -> i32 {
    ffi!(
        {
            let Some(runtime) = (unsafe { runtime.as_ref() }) else {
                return INVALID_ARGUMENT;
            };
            if out.is_null() {
                return INVALID_ARGUMENT;
            }
            unsafe { out.write(ptr::null_mut()) };
            let id = match unsafe { text(id) } {
                Ok(value) => value.to_owned(),
                Err(error) => return error,
            };
            let role = match unsafe { text(role) } {
                Ok(value) => value.to_owned(),
                Err(error) => return error,
            };
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
            if flags < 0 || flags & libc::O_ACCMODE == libc::O_WRONLY {
                return INVALID_ARGUMENT;
            }
            let fd = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
            if fd < 0 {
                return INVALID_ARGUMENT;
            }
            let source = unsafe { File::from_raw_fd(fd) };
            let mut lifecycle = runtime.lifecycle.lock().unwrap();
            if lifecycle.closing {
                return TERMINAL;
            }
            lifecycle.calls.retain(|(_, task)| !task.is_finished());
            let call = match Call::new() {
                Ok(call) => Arc::new(call),
                Err(_) => return INTERNAL,
            };
            {
                let mut state = call.state.lock().unwrap();
                state.input_closed = true;
                state.refresh();
            }
            let worker = call.clone();
            let embedded = runtime.runtime.clone();
            let task = runtime.executor.spawn(async move {
                let thread_call = worker.clone();
                let result = tokio::task::spawn_blocking(move || {
                    let cancelled = || thread_call.state.lock().unwrap().cancelled;
                    let mut commit = |publish: &mut dyn FnMut() -> Result<Vec<u8>, Status>| {
                        let mut state = thread_call.state.lock().unwrap();
                        if state.cancelled {
                            return Err(Status::cancelled("call cancelled"));
                        }
                        let message = publish()?;
                        state.output = Some(message);
                        state.terminal = Some(Status::new(Code::Ok, ""));
                        state.refresh();
                        Ok(Vec::new())
                    };
                    embedded.import_disk(source, &id, &role, &cancelled, &mut commit)
                })
                .await;
                let status = match result {
                    Ok(Ok(_)) => Status::new(Code::Ok, ""),
                    Ok(Err(status)) => status,
                    Err(_) => Status::internal("embedded import panicked"),
                };
                worker.finish(status);
            });
            lifecycle.calls.push((Arc::downgrade(&call), task));
            unsafe { out.write(Box::into_raw(Box::new(nestlet_call_v1 { call }))) };
            OK
        },
        INTERNAL
    )
}

/// # Safety
/// `call` and the message bytes must be valid for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nestlet_call_send_v1(call: *mut nestlet_call_v1, message: Bytes) -> i32 {
    ffi!(
        {
            let Some(call) = (unsafe { call.as_ref() }) else {
                return INVALID_ARGUMENT;
            };
            if message.len > MAX_MESSAGE {
                return INVALID_ARGUMENT;
            }
            let mut state = call.call.state.lock().unwrap();
            if state.terminal.is_some() || state.cancelled {
                return TERMINAL;
            }
            if state.input_closed {
                return INVALID_ARGUMENT;
            }
            if state.input.is_some() {
                return WOULD_BLOCK;
            }
            let message = match unsafe { bytes(message) } {
                Ok(message) => message,
                Err(error) => return error,
            };
            state.input = Some(message.to_vec());
            state.refresh();
            drop(state);
            call.call.input_changed.notify_one();
            OK
        },
        INTERNAL
    )
}

/// # Safety
/// `call` must be a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nestlet_call_finish_input_v1(call: *mut nestlet_call_v1) -> i32 {
    ffi!(
        {
            let Some(call) = (unsafe { call.as_ref() }) else {
                return INVALID_ARGUMENT;
            };
            let mut state = call.call.state.lock().unwrap();
            if state.terminal.is_some() || state.cancelled {
                return TERMINAL;
            }
            state.input_closed = true;
            state.refresh();
            drop(state);
            call.call.input_changed.notify_one();
            OK
        },
        INTERNAL
    )
}

/// # Safety
/// `call` must be a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nestlet_call_read_fd_v1(call: *mut nestlet_call_v1) -> i32 {
    ffi!(
        { unsafe { call.as_ref() }.map_or(-1, |call| call.call.state.lock().unwrap().read.fd) },
        -1
    )
}

/// # Safety
/// `call` must be a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nestlet_call_write_fd_v1(call: *mut nestlet_call_v1) -> i32 {
    ffi!(
        { unsafe { call.as_ref() }.map_or(-1, |call| call.call.state.lock().unwrap().write.fd) },
        -1
    )
}

/// # Safety
/// `call` must be live and both output pointers must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nestlet_call_recv_v1(
    call: *mut nestlet_call_v1,
    message: *mut Buffer,
    status: *mut CallStatus,
) -> i32 {
    ffi!(
        {
            let Some(call) = (unsafe { call.as_ref() }) else {
                return INVALID_ARGUMENT;
            };
            if message.is_null() || status.is_null() {
                return INVALID_ARGUMENT;
            }
            let mut state = call.call.state.lock().unwrap();
            if let Some(value) = state.output.take() {
                unsafe { message.write(Buffer::from_vec(value)) };
                state.refresh();
                drop(state);
                call.call.output_changed.notify_one();
                return OK;
            }
            if let Some(value) = &state.terminal {
                unsafe { set_status(status, value) };
                return TERMINAL;
            }
            WOULD_BLOCK
        },
        INTERNAL
    )
}

/// # Safety
/// `call` must be a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nestlet_call_cancel_v1(call: *mut nestlet_call_v1) -> i32 {
    ffi!(
        {
            let Some(call) = (unsafe { call.as_ref() }) else {
                return INVALID_ARGUMENT;
            };
            call.call.cancel();
            OK
        },
        INTERNAL
    )
}

/// # Safety
/// `call` must be null or a live handle not in concurrent use.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nestlet_call_free_v1(call: *mut nestlet_call_v1) {
    ffi!(
        {
            if !call.is_null() {
                let call = unsafe { Box::from_raw(call) };
                call.call.cancel();
            }
        },
        ()
    );
}
