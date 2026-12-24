//! Whether Windows lets a program run a virtual machine on this computer.

use std::{ffi::c_void, io, ptr::null_mut};

use windows_sys::{
    Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
    core::{s, w},
};

const MISSING: &str = "the Windows Hypervisor Platform is not enabled: run `Enable-WindowsOptionalFeature -Online -FeatureName HypervisorPlatform` in PowerShell as administrator, then restart Windows; if it is enabled already, turn on virtualization in the firmware settings";

/// Refuse a computer without a hypervisor a program can use: nothing emulates one.
pub(crate) fn check() -> io::Result<()> {
    if present() {
        return Ok(());
    }
    Err(io::Error::new(io::ErrorKind::Unsupported, MISSING))
}

/// Asks `WHvGetCapability`. The library is loaded here: where the feature was never enabled it is
/// missing, and a program that links it would not start.
fn present() -> bool {
    // The tests also run where there is no hypervisor, and need it missing where there is one.
    #[cfg(debug_assertions)]
    if let Some(answer) = std::env::var_os("NESTLET_TEST_HYPERVISOR") {
        return answer == "present";
    }
    type GetCapability = unsafe extern "system" fn(i32, *mut c_void, u32, *mut u32) -> i32;
    // WHvCapabilityCodeHypervisorPresent, whose answer is a Windows BOOL.
    const HYPERVISOR_PRESENT: i32 = 0;
    let mut present = 0_i32;
    let mut written = 0;
    // SAFETY: both names end in NUL; the function of this name has this signature, and it writes at
    // most the four bytes of `present` and the count of them.
    unsafe {
        let library = LoadLibraryExW(
            w!("WinHvPlatform.dll"),
            null_mut(),
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        );
        if library.is_null() {
            return false;
        }
        let Some(address) = GetProcAddress(library, s!("WHvGetCapability")) else {
            return false;
        };
        let get =
            std::mem::transmute::<unsafe extern "system" fn() -> isize, GetCapability>(address);
        get(
            HYPERVISOR_PRESENT,
            (&raw mut present).cast(),
            size_of_val(&present) as u32,
            &mut written,
        ) >= 0
            && present != 0
    }
}
