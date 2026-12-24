//! The named pipe that a Windows host serves. Only its user can open it, and only from this
//! computer; a client checks who created it before it sends anything.

use std::{
    io,
    path::{Path, PathBuf},
    pin::Pin,
    task::{Context, Poll},
    time::Duration,
};

use nestlet_vmm::sys;
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::windows::named_pipe::{ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions},
    sync::mpsc,
};
use tokio_stream::wrappers::ReceiverStream;
use tonic::transport::server::Connected;
use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_PIPE_BUSY};

const PREFIX: &str = r"\\.\pipe\";
/// Between two attempts to open a pipe whose instances are all taken.
const BUSY_RETRY: Duration = Duration::from_millis(20);

/// The pipe of the host of this user.
pub(crate) fn default_name() -> io::Result<PathBuf> {
    Ok(format!("{PREFIX}nestlet-{}", sys::user_sid()?).into())
}

fn check_name(name: &Path) -> io::Result<()> {
    let valid = name.to_str().is_some_and(|name| {
        // Windows ignores the case of the prefix.
        name.get(..PREFIX.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(PREFIX))
            && (PREFIX.len() + 1..=256).contains(&name.len())
            && !name[PREFIX.len()..].contains(['\\', '\0'])
    });
    if valid {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        format!(
            r"invalid host pipe {}: it must be a pipe of this computer, such as {PREFIX}nestlet-test",
            name.display()
        ),
    ))
}

fn is(error: &io::Error, code: u32) -> bool {
    error.raw_os_error() == Some(code as i32)
}

/// One end of the pipe `name` that waits for a client.
fn instance(name: &Path, first: bool) -> io::Result<NamedPipeServer> {
    let access = sys::Access::user_only()?;
    let mut attributes = access.attributes();
    // SAFETY: `attributes` is a valid structure, and it and `access` outlive the call.
    unsafe {
        ServerOptions::new()
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .create_with_security_attributes_raw(name, (&raw mut attributes).cast())
    }
}

/// The pipe of a host. No other process can create one with its name while it lives.
pub(crate) struct Listener {
    name: PathBuf,
    next: NamedPipeServer,
}

impl Listener {
    pub(crate) fn bind(name: &Path) -> io::Result<Self> {
        check_name(name)?;
        let next = instance(name, true).map_err(|error| {
            if is(&error, ERROR_ACCESS_DENIED) || is(&error, ERROR_PIPE_BUSY) {
                io::Error::new(
                    io::ErrorKind::AddrInUse,
                    format!("host pipe {} is already in use", name.display()),
                )
            } else {
                error
            }
        })?;
        Ok(Self {
            name: name.to_owned(),
            next,
        })
    }

    async fn accept(&mut self) -> io::Result<Connection> {
        // A client that left before it was served.
        while self.next.connect().await.is_err() {
            self.next.disconnect()?;
        }
        // Made before the connection is handed over: the name never stays without a pipe.
        let next = instance(&self.name, false)?;
        Ok(Connection(std::mem::replace(&mut self.next, next)))
    }

    /// Every connection, until the stream is dropped.
    pub(crate) fn incoming(mut self) -> ReceiverStream<io::Result<Connection>> {
        let (connections, receiver) = mpsc::channel(1);
        tokio::spawn(async move {
            loop {
                let connection = tokio::select! {
                    connection = self.accept() => connection,
                    () = connections.closed() => return,
                };
                let failed = connection.is_err();
                if connections.send(connection).await.is_err() {
                    return;
                }
                if failed {
                    tokio::time::sleep(BUSY_RETRY).await;
                }
            }
        });
        ReceiverStream::new(receiver)
    }
}

/// A client of the host. Only this user can be one, so there is nothing to know about it.
pub(crate) struct Connection(NamedPipeServer);

impl Connected for Connection {
    type ConnectInfo = ();

    fn connect_info(&self) {}
}

impl AsyncRead for Connection {
    fn poll_read(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().0).poll_read(context, buffer)
    }
}

impl AsyncWrite for Connection {
    fn poll_write(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().0).poll_write(context, bytes)
    }

    fn poll_flush(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().0).poll_flush(context)
    }

    fn poll_shutdown(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().0).poll_shutdown(context)
    }
}

/// Connect to the host at `name`. A pipe that another user created is refused before anything is
/// sent to it.
pub(crate) async fn connect(name: &Path) -> io::Result<NamedPipeClient> {
    check_name(name)?;
    let refused = || {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("host pipe {} belongs to another user", name.display()),
        )
    };
    loop {
        // Tokio opens it so that the host can learn who connects but never act as that user.
        match ClientOptions::new().open(name) {
            Ok(pipe) if sys::owned_by_user(&pipe)? => return Ok(pipe),
            Ok(_) => return Err(refused()),
            Err(error) if is(&error, ERROR_PIPE_BUSY) => tokio::time::sleep(BUSY_RETRY).await,
            Err(error) if is(&error, ERROR_ACCESS_DENIED) => return Err(refused()),
            Err(error) => return Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_stream::StreamExt;

    fn name(test: &str) -> PathBuf {
        format!("{PREFIX}nestlet-test-{test}-{}", std::process::id()).into()
    }

    /// `name` as a client on the network would open it.
    fn over_the_network(name: &Path) -> PathBuf {
        name.to_str()
            .unwrap()
            .replacen(r"\\.", r"\\127.0.0.1", 1)
            .into()
    }

    #[tokio::test]
    async fn clients_are_served_at_once_and_one_after_another() {
        let name = name("serve");
        let mut incoming = Listener::bind(&name).unwrap().incoming();
        let mut open = Vec::new();
        for byte in 0..5 {
            let mut client = connect(&name).await.unwrap();
            let mut server = incoming.next().await.unwrap().unwrap();
            client.write_u8(byte).await.unwrap();
            assert_eq!(server.read_u8().await.unwrap(), byte);
            server.write_u8(byte + 1).await.unwrap();
            assert_eq!(client.read_u8().await.unwrap(), byte + 1);
            open.push((client, server));
        }
        // One that leaves at once does not stop the next.
        drop(connect(&name).await.unwrap());
        drop(incoming.next().await);
        let _client = connect(&name).await.unwrap();
        incoming.next().await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn a_name_in_use_is_refused_and_free_again_once_its_host_ends() {
        let name = name("taken");
        let host = Listener::bind(&name).unwrap();
        let error = Listener::bind(&name).err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::AddrInUse, "{error}");
        drop(host);
        // Another program's pipe, which would let anybody add an instance to it.
        let other = ServerOptions::new().create(&name).unwrap();
        let error = Listener::bind(&name).err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::AddrInUse, "{error}");
        drop(other);
        Listener::bind(&name).unwrap();
        assert_eq!(
            connect(Path::new(r"\\.\pipe\nestlet-test-nobody"))
                .await
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
    }

    #[tokio::test]
    async fn a_client_from_the_network_is_refused() {
        // The path works at all: a pipe that takes them is opened through it.
        let open = name("open");
        let _server = ServerOptions::new()
            .reject_remote_clients(false)
            .create(&open)
            .unwrap();
        ClientOptions::new().open(over_the_network(&open)).unwrap();

        let private = name("private");
        let _host = Listener::bind(&private).unwrap();
        let error = ClientOptions::new()
            .open(over_the_network(&private))
            .unwrap_err();
        assert!(is(&error, ERROR_ACCESS_DENIED), "{error}");
        connect(&private).await.unwrap();
    }

    #[tokio::test]
    async fn a_pipe_that_another_user_created_is_refused() {
        // Only an administrator can create something that its group owns.
        let name = name("foreign");
        let access = sys::Access::new("O:BAD:P(A;;GA;;;WD)").unwrap();
        let mut attributes = access.attributes();
        let mut server = match unsafe {
            ServerOptions::new()
                .create_with_security_attributes_raw(&name, (&raw mut attributes).cast())
        } {
            Ok(server) => server,
            Err(error) => {
                eprintln!("skipped: this user is no administrator ({error})");
                return;
            }
        };
        let error = connect(&name).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{error}");
        // It connected and closed again without a byte.
        server.connect().await.ok();
        assert!(server.read_u8().await.is_err());
    }

    #[test]
    fn only_a_pipe_of_this_computer_is_a_name() {
        check_name(&default_name().unwrap()).unwrap();
        check_name(Path::new(r"\\.\PIPE\nestlet")).unwrap();
        for name in [
            "",
            r"\\.\pipe\",
            r"\\.\pipe\a\b",
            r"\\server\pipe\nestlet",
            r"C:\nestlet.sock",
            "nestlet",
        ] {
            assert!(check_name(Path::new(name)).is_err(), "{name}");
        }
    }
}
