//! Image builds: a Dockerfile and a context go into a throwaway VM that runs BuildKit.

pub(crate) mod context;
pub(crate) mod dockerfile;
pub(crate) mod ignore;
pub(crate) mod stage;

/// What a host that serves builds is configured with.
#[derive(Clone, Debug)]
pub(crate) struct BuildSettings {
    /// The sealed system disk generation that holds BuildKit, runc and `nestlet-build`.
    pub(crate) disk_id: String,
    /// Networks a build may ask for, each also one of the host's approved bridges.
    pub(crate) networks: Vec<String>,
    /// Size of the persistent BuildKit cache.
    pub(crate) cache_bytes: u64,
    /// Largest build context accepted.
    pub(crate) max_context_bytes: u64,
    /// Largest image a build may produce.
    pub(crate) output_bytes: u64,
    pub(crate) cpus: u32,
    pub(crate) memory_mib: u32,
}

impl BuildSettings {
    pub(crate) const DEFAULT_CACHE: u64 = 8 << 30;
    pub(crate) const DEFAULT_CONTEXT: u64 = 256 << 20;
    pub(crate) const DEFAULT_OUTPUT: u64 = 4 << 30;
}
