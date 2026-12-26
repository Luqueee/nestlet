use std::io;

fn emit(text: &str) {
    use std::io::IsTerminal;
    let window = io::stdout()
        .is_terminal()
        .then(super::terminal::window)
        .flatten();
    let width = window.map_or_else(
        || {
            std::env::var("COLUMNS")
                .ok()
                .and_then(|v| v.parse().ok())
                .filter(|v| *v > 0)
                .unwrap_or(80)
        },
        |(_, columns)| columns as usize,
    );
    for line in text.split('\n') {
        if line.chars().count() <= width {
            println!("{line}");
            continue;
        }
        let indent = line.len() - line.trim_start_matches(' ').len();
        let prefix = " ".repeat(indent);
        let mut length = 0;
        for word in line.split_whitespace() {
            let needed = word.chars().count() + usize::from(length > indent);
            if length == 0 {
                print!("{prefix}");
                length = indent;
            }
            if length > indent && length + needed > width {
                print!("\n{prefix}");
                length = indent;
            }
            if length > indent {
                print!(" ");
                length += 1;
            }
            print!("{word}");
            length += word.chars().count();
        }
        println!();
    }
}

pub(super) fn main() {
    println!("{}", super::style("NESTLET", "1;32"));
    emit("Run and manage lightweight virtual machines.\n");
    println!("{}", super::style("MACHINES", "1"));
    emit(
        "  run         Start a machine\n  exec        Run a command in a machine\n  cp          Copy files with a machine\n  ps, list    List machines and resource usage\n  start       Start a stopped machine\n  stop        Stop a machine\n  rm          Remove a machine\n  snapshot    Save the disk of a machine under a name\n  snapshots   List or remove snapshots\n  fork        Fork a machine\n  volume      Manage shared volumes",
    );
    println!("\n{}", super::style("SYSTEM", "1"));
    emit(
        "  daemon      Install and manage the local host\n  update      Update Nestlet and its daemons\n  completion  Generate shell completion\n  help        Show this help",
    );
    let user = if MAC || WINDOWS { "" } else { " --user" };
    let host = if WINDOWS { "PIPE" } else { "SOCKET" };
    emit(&format!(
        "\nUse `nestlet <command> --help` for details.\nGlobal options: --host {host} (before the command), --version\n\nExamples:\n  nestlet daemon install{user}\n  nestlet run alpine\n  nestlet daemon status",
    ));
}

/// launchd starts the only host of a Mac, the user's, and Windows starts one at sign-in.
const MAC: bool = cfg!(target_os = "macos");
const WINDOWS: bool = cfg!(windows);

pub(super) fn command(topic: &str) -> io::Result<()> {
    let body = match topic {
        "daemon" => {
            "Usage: nestlet daemon <install|status|start|stop|restart|logs> [OPTIONS]\n\nUse `nestlet daemon <command> --help` for details."
        }
        "daemon install" if MAC => {
            "Usage: nestlet daemon install [--no-units]\n\nRun the host now and whenever you log in, as a launch agent. Repeat it after an update.\n  --no-units  Only verify the program and its guest files"
        }
        "daemon status" if MAC => {
            "Usage: nestlet daemon status [--verbose]\n\nShow RUNNING or STOPPED. --verbose includes the socket and the launch agent."
        }
        "daemon install" if WINDOWS => {
            "Usage: nestlet daemon install [--no-units]\n\nRun the host now and whenever you sign in, without administrator rights. Repeat it after an update.\n  --no-units  Only verify the program, its guest files and the hypervisor"
        }
        "daemon status" if WINDOWS => {
            "Usage: nestlet daemon status [--verbose]\n\nShow RUNNING or STOPPED. --verbose includes the pipe and the sign-in entry."
        }
        "daemon stop" if WINDOWS => {
            "Usage: nestlet daemon stop\n\nStop the host until you start it or sign in again. Running machines may be interrupted or destroyed."
        }
        "daemon start" if MAC || WINDOWS => "Usage: nestlet daemon start\n\nStart the host.",
        "daemon stop" if MAC => {
            "Usage: nestlet daemon stop\n\nStop the host until you start it or log in again. Running machines may be interrupted or destroyed."
        }
        "daemon restart" if MAC || WINDOWS => {
            "Usage: nestlet daemon restart\n\nRestart the host. Running machines may be interrupted or destroyed."
        }
        "daemon logs" if MAC || WINDOWS => {
            "Usage: nestlet daemon logs [--follow]\n\nShow what the host wrote. --follow streams new lines."
        }
        "daemon install" => {
            "Usage: nestlet daemon install [--user] [--assets DIR] [--no-units] [--linger]\n\nInstall the host and guest assets. System scope is the default and requests sudo after verifying the release.\n  --user       Install for the current user without root\n  --assets DIR Use guest assets from DIR instead of downloading\n  --no-units   Do not install systemd units\n  --linger     Keep the user service after logout (requires --user)"
        }
        "daemon status" => {
            "Usage: nestlet daemon status [--user] [--verbose]\n\nShow READY, RUNNING or STOPPED. --verbose includes socket and service states."
        }
        "daemon start" => {
            "Usage: nestlet daemon start [--user]\n\nStart the socket for on-demand host activation."
        }
        "daemon stop" => {
            "Usage: nestlet daemon stop [--user]\n\nStop the socket and service. Running machines may be interrupted or destroyed."
        }
        "daemon restart" => {
            "Usage: nestlet daemon restart [--user]\n\nRestart the socket and service. Running machines may be interrupted or destroyed."
        }
        "daemon logs" => {
            "Usage: nestlet daemon logs [--user] [--follow]\n\nShow the host journal. --follow streams new entries."
        }
        "run" => {
            "Usage: nestlet run [-i|-t|-it] [--rm] [--name NAME] [--network]\n  [--volume NAME:GUEST_PATH[:ro|rw,uid=N,gid=N]]... IMAGE [COMMAND [ARG...]]\n       nestlet run [OPTIONS] --snapshot NAME [COMMAND [ARG...]]\n\n--snapshot starts from a disk snapshot instead of an image.\nA bare `nestlet run` opens an Alpine shell. Without --rm the machine stays running.\nVolumes default to read-write and guest owner 0:0; multiple machines may mount one."
        }
        "exec" => "Usage: nestlet exec [-i|-t|-it] MACHINE COMMAND [ARG...]",
        "cp" => {
            "Usage: nestlet cp [--exclude NAME]... SOURCE DEST\n\nCopy a file or a directory between this computer and a running machine. One of SOURCE and DEST is MACHINE:PATH, with an absolute PATH.\nIf DEST is a directory the copy goes inside it, otherwise it takes that name. A SOURCE of . or ending in /. copies the contents of the directory.\n--exclude NAME skips every file or directory of that name.\nThe image of the machine needs sh and tar."
        }
        "ps" | "list" => {
            "Usage: nestlet ps | list\n\nShow name, status, image, uptime and guest CPU/memory consumption."
        }
        "stop" => "Usage: nestlet stop MACHINE",
        "start" => "Usage: nestlet start MACHINE",
        "rm" => "Usage: nestlet rm [-f] MACHINE",
        "volume" => {
            "Usage: nestlet volume <create|open|rm> [OPTIONS]\n\nUse `nestlet volume <command> --help` for details."
        }
        "volume create" => {
            "Usage: nestlet volume create NAME [--path DIR]\n\nRegister DIR or create a managed directory. Prints name, host path and mount state."
        }
        "volume open" => {
            "Usage: nestlet volume open NAME\n\nPrint name, host path and mount state."
        }
        "volume rm" => {
            "Usage: nestlet volume rm NAME\n\nUnregister the volume without deleting its directory."
        }
        "snapshot" => {
            "Usage: nestlet snapshot MACHINE NAME [--memory] [--volume-mode shared|copy]\n\nSave the disk; start machines from it with `nestlet run --snapshot NAME`. It is kept until removed.\n--memory also saves the running processes of a machine without an image; that snapshot lasts as long as the host.\nMounted volumes require shared (live directories) or copy (independent copies)."
        }
        "snapshots" => {
            "Usage: nestlet snapshots\n       nestlet snapshots rm NAME\n\nShow name, kind, image, creation time and size, or remove a snapshot. Machines started from it keep running."
        }
        "fork" => {
            "Usage: nestlet fork MACHINE [--name NAME] [--volume-mode shared|copy]\n\nMounted volumes require shared (live directories) or copy (independent copies)."
        }
        "update" if MAC || WINDOWS => {
            "Usage: nestlet update [--channel stable|dev] [--yes]\n\nInstall the newest signed version of the installer's programs and set up the host again. A running host restarts, which stops its machines: the command asks first, and --yes accepts.\n--channel is remembered. dev also offers development versions; stable goes back to the newest stable version."
        }
        "update" => {
            "Usage: nestlet update [--channel stable|dev | --branch NAME] [--yes]\n\nInstall the newest signed version of nestlet, nestletd and the installed daemons. A running daemon restarts, which stops its machines: the command asks first, and --yes accepts.\n--channel is remembered. dev also offers development versions; stable goes back to the newest stable version.\n--branch installs the newest build of a branch of the Nestlet repository, without a release, and is remembered too. It needs a GitHub session: `gh auth login` or GH_TOKEN."
        }
        "completion" => {
            "Usage: nestlet completion <bash|zsh|fish>\n\nPrint a shell completion script. See the installation documentation for activation.\nThe script asks the host for machine names with `nestlet completion machines`."
        }
        _ => return Err(io::Error::other(format!("unknown command: {topic}"))),
    };
    emit(body);
    Ok(())
}
