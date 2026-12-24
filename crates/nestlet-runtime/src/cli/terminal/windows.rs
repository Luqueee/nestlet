use std::io;

pub(crate) struct Terminal;

impl Terminal {
    pub(crate) fn enter() -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub(crate) fn restore(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Rows and columns of the window, if standard output or input is one.
pub(crate) fn window() -> Option<(u32, u32)> {
    None
}

pub(crate) struct Resizes;

impl Resizes {
    pub(crate) fn new() -> io::Result<Self> {
        Ok(Self)
    }

    pub(crate) async fn next(&mut self) {
        std::future::pending().await
    }
}

pub(crate) struct Endings;

impl Endings {
    pub(crate) fn new() -> io::Result<Self> {
        Ok(Self)
    }

    pub(crate) async fn next(&mut self) -> &'static str {
        std::future::pending().await
    }
}
