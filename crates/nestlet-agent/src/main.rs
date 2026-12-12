mod platform;
mod process;
mod service;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    if let Err(error) = service::run().await {
        eprintln!("nestlet agent: {error}");
        std::process::exit(1);
    }
}
