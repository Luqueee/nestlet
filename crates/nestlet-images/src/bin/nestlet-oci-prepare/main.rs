//! Guest-side OCI preparation helper. It mounts the guest's disks and extracts
//! the image, so it exists only for Linux guests.

#[cfg(target_os = "linux")]
mod guest;

#[cfg(target_os = "linux")]
fn main() -> std::io::Result<()> {
    guest::main()
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("nestlet-oci-prepare runs only inside a Linux guest");
    std::process::exit(2);
}
