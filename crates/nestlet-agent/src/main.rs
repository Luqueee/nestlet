mod platform;
mod process;
#[cfg(target_os = "linux")]
mod service;
#[cfg(target_os = "macos")]
use platform::macos::service;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    if let Err(error) = service::run().await {
        eprintln!("nestlet agent: {error}");
        std::process::exit(1);
    }
}
