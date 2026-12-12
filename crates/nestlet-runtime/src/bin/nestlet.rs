#[tokio::main(flavor = "current_thread")]
async fn main() {
    match nestlet_runtime::cli(std::env::args_os().skip(1)).await {
        Ok(code) => std::process::exit(i32::from(code)),
        Err(error) => {
            eprintln!("nestlet: {error}");
            std::process::exit(1);
        }
    }
}
