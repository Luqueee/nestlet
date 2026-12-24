use nestlet_runtime::Workspace;
use std::path::{Path, PathBuf};

/// Append `program` to an initramfs under its own name, as one more archive: the kernel unpacks
/// them all. The supplied fixture is neither extracted nor modified.
pub(crate) fn append_program(initramfs: &Path, program: &Path) {
    let mut archives = std::fs::read(initramfs).unwrap();
    let data = std::fs::read(program).unwrap();
    let name = program.file_name().unwrap().to_str().unwrap();
    archives.resize(archives.len().next_multiple_of(4), 0);
    for (name, mode, data) in [(name, 0o100_755, &data[..]), ("TRAILER!!!", 0, &[])] {
        let fields = [
            1, // inode
            mode,
            0, // user
            0, // group
            1, // links
            0, // time
            data.len(),
            0, // device, four fields
            0,
            0,
            0,
            name.len() + 1,
            0, // checksum
        ];
        archives.extend(b"070701");
        for field in fields {
            archives.extend(format!("{field:08x}").bytes());
        }
        archives.extend(name.bytes());
        archives.push(0);
        archives.resize(archives.len().next_multiple_of(4), 0);
        archives.extend(data);
        archives.resize(archives.len().next_multiple_of(4), 0);
    }
    std::fs::write(initramfs, archives).unwrap();
}
pub(crate) fn finish_network_test(
    result: std::thread::Result<()>,
    workspaces: &mut [&mut Workspace],
    directories: &[PathBuf],
) {
    let mut errors = Vec::new();
    for workspace in workspaces {
        if let Err(first) = workspace.stop()
            && let Err(second) = workspace.stop()
        {
            errors.push(format!("first cleanup: {first}; retry: {second}"));
        }
    }
    for directory in directories {
        if directory.exists() {
            errors.push(format!(
                "workspace directory remains: {}",
                directory.display()
            ));
        }
    }
    if let Err(panic) = result {
        for error in &errors {
            eprintln!("cleanup failed after test panic: {error}");
        }
        std::panic::resume_unwind(panic);
    }
    assert!(errors.is_empty(), "cleanup failed: {}", errors.join("; "));
}
