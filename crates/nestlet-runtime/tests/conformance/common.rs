use nestlet_runtime::Workspace;
use std::path::PathBuf;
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
