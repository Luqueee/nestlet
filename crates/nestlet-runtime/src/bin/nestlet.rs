#[cfg(windows)]
fn main() {
    eprintln!("nestlet: there is no version for Windows yet");
    std::process::exit(1);
}

#[cfg(unix)]
#[tokio::main(flavor = "current_thread")]
async fn main() {
    match nestlet_runtime::cli(std::env::args_os().skip(1)).await {
        Ok(code) => std::process::exit(i32::from(code)),
        Err(error) => {
            use std::io::IsTerminal;
            if std::io::stderr().is_terminal() && std::env::var_os("NO_COLOR").is_none() {
                eprintln!("\x1b[31mERROR\x1b[0m nestlet: {error}");
            } else {
                eprintln!("nestlet: {error}");
            }
            std::process::exit(1);
        }
    }
}
