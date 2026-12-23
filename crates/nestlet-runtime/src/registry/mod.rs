//! Explicit pull of OCI images from registries the administrator approved.
//!
//! The policy lists every registry a pull may contact and the credentials it may use; a
//! reference naming anything else is refused before any network access. Credentials come
//! from files named in the policy, go only to the registry and its approved token hosts,
//! and are never forwarded across a redirect or returned to a caller.

mod http;
mod policy;
mod pull;
mod reference;

#[cfg(unix)]
pub(crate) use http::download;
pub use policy::{Registries, RegistryPolicy};
pub use pull::{PullLimits, pull_layout};
pub use reference::Reference;
