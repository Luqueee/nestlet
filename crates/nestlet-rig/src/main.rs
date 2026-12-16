use std::process::ExitCode;

const USAGE: &str = "usage: nestlet-rig doctor\n\nNodes come from the environment: NESTLET_RIG_NODES and NESTLET_RIG_NODE_<NAME>_{SSH,CPUS,MEMORY_MB,RUNNERS,ENV_FILE,WORKDIR}.";

fn main() -> ExitCode {
    let command = std::env::args().nth(1);
    if std::env::args().count() != 2 || command.as_deref() != Some("doctor") {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }
    let nodes = match nestlet_rig::config::load(|name| std::env::var(name).ok()) {
        Ok(nodes) => nodes,
        Err(error) => {
            eprintln!("nestlet-rig: {error}");
            return ExitCode::from(2);
        }
    };
    if nestlet_rig::doctor::run(&nodes) {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(2)
    }
}
