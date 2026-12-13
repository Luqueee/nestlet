use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::ImageError;
use crate::tool::{self, Tool};

pub(crate) fn create_overlay(
    qemu_img: &Path,
    base: &Path,
    overlay: PathBuf,
    timeout: Duration,
) -> Result<(), ImageError> {
    let mut command = Command::new(qemu_img);
    command
        .arg("create")
        .arg("-f")
        .arg("qcow2")
        .arg("-F")
        .arg("qcow2")
        .arg("-b")
        .arg(base)
        .arg(&overlay);
    tool::run(
        Tool::QemuImg,
        command,
        qemu_img,
        "run qemu-img",
        overlay,
        timeout,
    )
}

pub(crate) fn convert_overlay(
    qemu_img: &Path,
    overlay: &Path,
    output: PathBuf,
    timeout: Duration,
) -> Result<(), ImageError> {
    let mut command = Command::new(qemu_img);
    command
        .args(["convert", "-f", "qcow2", "-O", "qcow2"])
        .arg(overlay)
        .arg(&output);
    tool::run(
        Tool::QemuImg,
        command,
        qemu_img,
        "run qemu-img convert",
        output,
        timeout,
    )
    .map_err(|error| ImageError {
        stage: "convert workspace disk",
        ..error
    })
}
