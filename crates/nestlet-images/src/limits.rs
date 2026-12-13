//! Portable extraction budgets; the extraction itself runs only in the Linux guest.

/// Aggregate per-request layer limits, in addition to OCI metadata limits.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterializeLimits {
    /// Maximum compressed layer bytes across the request (default 16 GiB).
    pub compressed_bytes: u64,
    /// Maximum decoded tar bytes across the request (default 32 GiB).
    pub expanded_bytes: u64,
    /// Maximum bytes in one regular file (default 4 GiB).
    pub file_bytes: u64,
    /// Maximum bytes in each GNU long-name/long-link or local PAX record
    /// (default 64 KiB), including GNU terminating NULs. Parsing can retain
    /// up to twice this limit in record buffers and extracted values.
    pub tar_metadata_bytes: u64,
    /// Maximum zstd decoding window as log2(bytes), default 23 (8 MiB).
    /// Values 10 through 30 are supported; 31 is supported on 64-bit hosts.
    pub zstd_window_log_max: u32,
    /// Maximum raw tar records across all layers (default 1,000,000).
    pub entries: u64,
    /// Approximate memory retained for entry paths and link targets across all
    /// layers (default 256 MiB). Each entry also counts a fixed 128-byte
    /// overhead, so many tiny entries are bounded as well.
    pub path_bytes: u64,
}
impl Default for MaterializeLimits {
    fn default() -> Self {
        Self {
            compressed_bytes: 16 * 1024 * 1024 * 1024,
            expanded_bytes: 32 * 1024 * 1024 * 1024,
            file_bytes: 4 * 1024 * 1024 * 1024,
            tar_metadata_bytes: 64 * 1024,
            zstd_window_log_max: 23,
            entries: 1_000_000,
            path_bytes: 256 * 1024 * 1024,
        }
    }
}
