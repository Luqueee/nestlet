import Foundation
import HelperOptions
import Virtualization

/// Read the instance's machine identifier, or generate a fresh one and write it with mode
/// 0600 when the file does not exist: a fresh identifier makes the instance a distinct
/// machine, and a restart of the same instance keeps it.
func loadMachineIdentifier(_ path: String) throws -> VZMacMachineIdentifier {
    let url = URL(fileURLWithPath: path)
    if FileManager.default.fileExists(atPath: path) {
        guard let identifier = VZMacMachineIdentifier(dataRepresentation: try Data(contentsOf: url))
        else { fail("\(path) is not a machine identifier") }
        return identifier
    }
    let identifier = VZMacMachineIdentifier()
    let descriptor = open(path, O_WRONLY | O_CREAT | O_EXCL, 0o600)
    guard descriptor >= 0 else {
        fail("cannot create \(path): \(String(cString: strerror(errno)))")
    }
    let data = identifier.dataRepresentation
    let written = data.withUnsafeBytes { write(descriptor, $0.baseAddress, $0.count) }
    close(descriptor)
    guard written == data.count else {
        unlink(path)
        fail("cannot write \(path)")
    }
    return identifier
}

/// The macOS guest machine: the platform files of the bundle, the macOS boot loader, virtio
/// block disks in the order given, an entropy device and a virtio socket device for the
/// control channel. No graphics, window, network, audio or shared directory device is
/// attached.
func makeMacOSConfiguration(_ options: HelperOptions, boot: MacOSBoot) throws
    -> VZVirtualMachineConfiguration
{
    let configuration = VZVirtualMachineConfiguration()
    configuration.cpuCount = options.cpus
    configuration.memorySize = UInt64(options.memoryMiB) * 1024 * 1024

    guard
        let hardwareModel = VZMacHardwareModel(
            dataRepresentation: try Data(contentsOf: URL(fileURLWithPath: boot.hardwareModel)))
    else { fail("\(boot.hardwareModel) is not a hardware model") }
    guard hardwareModel.isSupported else {
        fail("this host does not support the bundle's hardware model")
    }
    let platform = VZMacPlatformConfiguration()
    platform.hardwareModel = hardwareModel
    platform.auxiliaryStorage = VZMacAuxiliaryStorage(url: URL(fileURLWithPath: boot.auxiliaryStorage))
    platform.machineIdentifier = try loadMachineIdentifier(boot.machineIdentifier)
    configuration.platform = platform
    configuration.bootLoader = VZMacOSBootLoader()

    configuration.storageDevices = try options.disks.map { disk in
        let attachment = try VZDiskImageStorageDeviceAttachment(
            url: URL(fileURLWithPath: disk.path), readOnly: disk.readOnly)
        return VZVirtioBlockDeviceConfiguration(attachment: attachment)
    }
    configuration.entropyDevices = [VZVirtioEntropyDeviceConfiguration()]
    configuration.socketDevices = [VZVirtioSocketDeviceConfiguration()]

    try configuration.validate()
    return configuration
}
