//! `nestlet daemon` on Windows: the host starts when the user signs in.

use super::args::InstallOptions;

type Outcome = Result<u8, Box<dyn std::error::Error>>;

pub(super) async fn setup(_: &InstallOptions) -> Outcome {
    Err("`nestlet daemon install` is not ready on Windows".into())
}

pub(super) async fn run(_: &str, _: bool, _: bool) -> Outcome {
    Err("`nestlet daemon` is not ready on Windows".into())
}
