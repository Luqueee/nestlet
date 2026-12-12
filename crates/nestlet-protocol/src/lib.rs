//! Internal, versioned guest control protocol; not a stable public API.

pub const READY: &[u8] = b"NESTLET_READY_V1\n";
pub const TRANSITION: &[u8] = b"START_GRPC_V1";
pub const VERSION: u32 = 1;
pub const NEGOTIATE_PATH: &str = "/nestlet.control.v1.Control/Negotiate";

pub mod v1 {
    tonic::include_proto!("nestlet.control.v1");
}

pub mod v2 {
    tonic::include_proto!("nestlet.control.v2");
}
