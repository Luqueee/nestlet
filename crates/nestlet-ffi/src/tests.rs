use super::*;

fn ready(fd: i32) -> bool {
    let mut poll = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    assert!(unsafe { libc::poll(&mut poll, 1, 0) } >= 0);
    poll.revents & libc::POLLIN != 0
}

#[test]
fn rejects_an_incompatible_abi_before_initialization() {
    let empty = Bytes {
        data: ptr::null(),
        len: 0,
    };
    assert_eq!(
        unsafe {
            nestlet_runtime_open_dir_v1(
                ABI_VERSION - 1,
                empty,
                empty,
                ptr::null(),
                0,
                empty,
                0,
                ptr::null_mut(),
                ptr::null_mut(),
            )
        },
        INCOMPATIBLE
    );
}

#[test]
fn cancelling_a_completed_call_preserves_its_result() {
    let call = Call::new().unwrap();
    call.finish(Status::new(Code::Ok, ""));
    call.cancel();
    let state = call.state.lock().unwrap();
    assert!(!state.cancelled);
    assert_eq!(state.terminal.as_ref().unwrap().code(), Code::Ok);
}

#[tokio::test]
async fn stream_backpressure_uses_independent_level_signals() {
    let call = Arc::new(Call::new().unwrap());
    let handle = Box::into_raw(Box::new(nestlet_call_v1 { call: call.clone() }));
    let read = unsafe { nestlet_call_read_fd_v1(handle) };
    let write = unsafe { nestlet_call_write_fd_v1(handle) };
    let data = b"first";
    let message = Bytes {
        data: data.as_ptr(),
        len: data.len(),
    };
    assert!(!ready(read));
    assert!(ready(write));
    assert_eq!(unsafe { nestlet_call_send_v1(handle, message) }, OK);
    assert_eq!(
        unsafe { nestlet_call_send_v1(handle, message) },
        WOULD_BLOCK
    );
    assert!(!ready(write));

    call.push_output(b"response".to_vec()).await;
    assert!(ready(read));
    assert_eq!(call.next_input().await.unwrap(), data);
    assert!(ready(write));
    assert!(ready(read));

    let mut output = Buffer {
        data: ptr::null_mut(),
        len: 0,
    };
    let mut status = CallStatus::from_status(&Status::new(Code::Ok, ""));
    assert_eq!(
        unsafe { nestlet_call_recv_v1(handle, &mut output, &mut status) },
        OK
    );
    assert_eq!(
        unsafe { std::slice::from_raw_parts(output.data, output.len) },
        b"response"
    );
    unsafe { nestlet_buffer_free_v1(output) };
    assert!(!ready(read));
    assert!(ready(write));

    call.finish(Status::cancelled("cancelled"));
    assert!(ready(read));
    assert!(ready(write));
    assert_eq!(unsafe { nestlet_call_send_v1(handle, message) }, TERMINAL);
    assert_eq!(
        unsafe { nestlet_call_recv_v1(handle, &mut output, &mut status) },
        TERMINAL
    );
    assert_eq!(status.code, Code::Cancelled as i32);
    unsafe { nestlet_status_free_v1(status) };
    unsafe { nestlet_call_free_v1(handle) };
}

#[test]
#[ignore = "requires a verified engine and usable KVM"]
fn real_runtime_dispatches_and_closes_without_a_daemon() {
    use sha2::{Digest, Sha256};
    use std::{os::unix::ffi::OsStrExt, path::PathBuf};

    let dir = PathBuf::from(std::env::var_os("NESTLET_TEST_ENGINE_DIR").expect("engine directory"));
    let manifest = std::fs::read(dir.join("MANIFEST.json")).unwrap();
    let pin: [u8; 32] = Sha256::digest(manifest).into();
    let path = dir.as_os_str().as_bytes();
    let version = env!("CARGO_PKG_VERSION").as_bytes();
    let data = std::env::temp_dir().join(format!("nestlet-ffi-{}", std::process::id()));
    let data_dir = data.as_os_str().as_bytes();
    let mut runtime = ptr::null_mut();
    let mut status = CallStatus::from_status(&Status::new(Code::Ok, ""));
    assert_eq!(
        unsafe {
            nestlet_runtime_open_dir_v1(
                ABI_VERSION,
                Bytes {
                    data: path.as_ptr(),
                    len: path.len(),
                },
                Bytes {
                    data: version.as_ptr(),
                    len: version.len(),
                },
                pin.as_ptr(),
                2 * 1024 * 1024 * 1024,
                Bytes {
                    data: data_dir.as_ptr(),
                    len: data_dir.len(),
                },
                0,
                &mut runtime,
                &mut status,
            )
        },
        OK
    );
    struct RuntimeGuard(*mut nestlet_runtime_v1);
    impl Drop for RuntimeGuard {
        fn drop(&mut self) {
            unsafe { nestlet_runtime_free_v1(self.0) }
        }
    }
    let runtime = RuntimeGuard(runtime);
    let method = b"ListMachines";
    let mut call = ptr::null_mut();
    assert_eq!(
        unsafe {
            nestlet_call_start_v1(
                runtime.0,
                Bytes {
                    data: method.as_ptr(),
                    len: method.len(),
                },
                0,
                &mut call,
            )
        },
        OK
    );
    struct CallGuard(*mut nestlet_call_v1);
    impl Drop for CallGuard {
        fn drop(&mut self) {
            unsafe { nestlet_call_free_v1(self.0) }
        }
    }
    let call = CallGuard(call);
    assert_eq!(
        unsafe {
            nestlet_call_send_v1(
                call.0,
                Bytes {
                    data: ptr::null(),
                    len: 0,
                },
            )
        },
        OK
    );
    assert_eq!(unsafe { nestlet_call_finish_input_v1(call.0) }, OK);
    let fd = unsafe { nestlet_call_read_fd_v1(call.0) };
    let mut output = Buffer {
        data: ptr::null_mut(),
        len: 0,
    };
    let mut replies = 0;
    loop {
        let mut event = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        assert_eq!(unsafe { libc::poll(&mut event, 1, 30_000) }, 1);
        match unsafe { nestlet_call_recv_v1(call.0, &mut output, &mut status) } {
            OK => {
                replies += 1;
                assert_eq!(output.len, 0);
                unsafe { nestlet_buffer_free_v1(output) };
            }
            TERMINAL => {
                assert_eq!(replies, 1);
                assert_eq!(status.code, Code::Ok as i32);
                unsafe { nestlet_status_free_v1(status) };
                break;
            }
            result => panic!("unexpected ABI result {result}"),
        }
    }
    drop(call);
    let mut status = CallStatus::from_status(&Status::new(Code::Ok, ""));
    assert_eq!(
        unsafe { nestlet_runtime_close_v1(runtime.0, &mut status) },
        OK
    );
    drop(runtime);
    std::fs::remove_dir_all(data).unwrap();
}

#[tokio::test]
async fn cancellation_wakes_an_idle_call() {
    let call = Arc::new(Call::new().unwrap());
    let other = call.clone();
    let waiting = tokio::spawn(async move { other.cancellation().await });
    call.cancel();
    tokio::time::timeout(std::time::Duration::from_secs(1), waiting)
        .await
        .unwrap()
        .unwrap();
    call.finish(Status::invalid_argument("stream closed"));
    assert_eq!(
        call.state.lock().unwrap().terminal.as_ref().unwrap().code(),
        Code::Cancelled
    );
}
