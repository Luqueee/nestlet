//! Per-instance files of a macOS guest.
//!
//! Each instance gets copy-on-write clones of the bundle's disk and auxiliary storage,
//! so writes never reach the bundle or another instance, and a path for the machine
//! identifier the helper writes when it first starts the instance: a fresh identifier
//! makes the instance a distinct machine.

use std::fs;
use std::path::{Path, PathBuf};

use super::{VzBackend, disks};
use crate::ImageError;
use crate::macos_bundle::{AUXILIARY_STORAGE_FILE, Bundle, DISK_FILE};

const MACHINE_IDENTIFIER_FILE: &str = "machine-id.bin";

/// Files of one macOS instance inside its directory.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MacOsInstance {
    pub disk: PathBuf,
    pub auxiliary_storage: PathBuf,
    /// Not created here: the helper generates and writes it.
    pub machine_identifier: PathBuf,
}

impl VzBackend {
    /// Clone the bundle's disk and auxiliary storage into `directory`. The bundle must
    /// have been verified; it is only read. Cloning that is not possible fails with the
    /// clone call's error, never falls back to a copy, never replaces an existing file,
    /// and leaves no partial file behind.
    pub fn prepare_macos_instance(
        &self,
        bundle: &Bundle,
        directory: &Path,
    ) -> Result<MacOsInstance, ImageError> {
        let instance = MacOsInstance {
            disk: directory.join(DISK_FILE),
            auxiliary_storage: directory.join(AUXILIARY_STORAGE_FILE),
            machine_identifier: directory.join(MACHINE_IDENTIFIER_FILE),
        };
        disks::clone(
            self.cloner,
            "clone macOS auxiliary storage",
            &bundle.auxiliary_storage(),
            instance.auxiliary_storage.clone(),
        )?;
        if let Err(mut error) = disks::clone(
            self.cloner,
            "clone macOS disk",
            &bundle.disk(),
            instance.disk.clone(),
        ) {
            error.cleanup = fs::remove_file(&instance.auxiliary_storage).err();
            return Err(error);
        }
        Ok(instance)
    }
}
