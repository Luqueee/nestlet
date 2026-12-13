import Foundation
import HelperOptions
import Virtualization

/// The Linux guest machine: direct Linux boot, virtio block disks in the order given, a boot
/// console on stderr, the named control port and an entropy device. No graphics, network,
/// audio or shared directory device is attached.
func makeLinuxConfiguration(
    _ options: HelperOptions, kernel: String, initramfs: String, commandLine: String,
    control: FileHandle
) throws -> VZVirtualMachineConfiguration {
    let configuration = VZVirtualMachineConfiguration()
    configuration.cpuCount = options.cpus
    configuration.memorySize = UInt64(options.memoryMiB) * 1024 * 1024

    let loader = VZLinuxBootLoader(kernelURL: URL(fileURLWithPath: kernel))
    loader.initialRamdiskURL = URL(fileURLWithPath: initramfs)
    loader.commandLine = commandLine
    configuration.bootLoader = loader
    configuration.platform = VZGenericPlatformConfiguration()

    configuration.storageDevices = try options.disks.map { disk in
        let attachment = try VZDiskImageStorageDeviceAttachment(
            url: URL(fileURLWithPath: disk.path), readOnly: disk.readOnly)
        return VZVirtioBlockDeviceConfiguration(attachment: attachment)
    }

    let boot = VZVirtioConsolePortConfiguration()
    boot.isConsole = true
    boot.attachment = VZFileHandleSerialPortAttachment(
        fileHandleForReading: nil, fileHandleForWriting: FileHandle.standardError)
    let port = VZVirtioConsolePortConfiguration()
    port.name = "nestlet.control"
    port.attachment = VZFileHandleSerialPortAttachment(
        fileHandleForReading: control, fileHandleForWriting: control)
    let console = VZVirtioConsoleDeviceConfiguration()
    console.ports[0] = boot
    console.ports[1] = port
    configuration.consoleDevices = [console]
    // The guest agent needs an initialized random pool (it asks for a nonce without
    // blocking); an arm64 guest has no other entropy source here.
    configuration.entropyDevices = [VZVirtioEntropyDeviceConfiguration()]

    try configuration.validate()
    return configuration
}
