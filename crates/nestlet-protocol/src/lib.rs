//! Internal, versioned guest control protocol; not a stable public API.

// Transport framing has its own version, independent of the gRPC service.
pub const READY: &[u8] = b"NESTLET_READY_V1\n";
pub const TRANSITION: &[u8] = b"START_GRPC_V1";
pub const VERSION: u32 = 3;
/// Virtio socket port a macOS guest agent connects to on the host.
pub const VSOCK_CONTROL_PORT: u32 = 1024;

#[allow(
    clippy::result_large_err,
    reason = "tonic fixes the generated RPC error type to Status"
)]
pub mod v3 {
    tonic::include_proto!("nestlet.control.v3");
}
