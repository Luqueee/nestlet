import Foundation
import HelperOptions
import Virtualization

// One process per machine. It runs a Linux guest on Virtualization.framework, bridges the
// guest's `nestlet.control` console port to the runtime's control socket, and exits when
// the VM stops. The runtime kills this process to stop the VM.
//
// Exit status: 0 when the guest stopped itself; 64 for a usage error; 1 for any other
// failure. Every failure prints one `nestlet-vz-helper: <reason>` line on stderr, where the
// guest's boot console also appears.

func fail(_ message: String, code: Int32 = 1) -> Never {
    FileHandle.standardError.write(Data("nestlet-vz-helper: \(message)\n".utf8))
    exit(code)
}

/// Connect to the runtime's Unix control socket. The descriptor carries the control
/// stream in both directions, unchanged.
func connectControl(_ path: String) -> FileHandle {
    var address = sockaddr_un()
    address.sun_family = sa_family_t(AF_UNIX)
    address.sun_len = UInt8(MemoryLayout<sockaddr_un>.size)
    let bytes = Array(path.utf8)
    guard bytes.count < MemoryLayout.size(ofValue: address.sun_path) else {
        fail("control socket path is too long: \(path)")
    }
    withUnsafeMutableBytes(of: &address.sun_path) { $0.copyBytes(from: bytes) }
    let descriptor = socket(AF_UNIX, SOCK_STREAM, 0)
    guard descriptor >= 0 else {
        fail("cannot create a socket: \(String(cString: strerror(errno)))")
    }
    let connected = withUnsafePointer(to: &address) { pointer in
        pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) {
            connect(descriptor, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
        }
    }
    guard connected == 0 else {
        fail("cannot connect to control socket \(path): \(String(cString: strerror(errno)))")
    }
    return FileHandle(fileDescriptor: descriptor, closeOnDealloc: true)
}

/// The guest machine: direct Linux boot, virtio block disks in the order given, a boot
/// console on stderr, the named control port and an entropy device. No graphics, network,
/// audio or shared directory device is attached.
func makeConfiguration(_ options: HelperOptions, control: FileHandle) throws
    -> VZVirtualMachineConfiguration
{
    let configuration = VZVirtualMachineConfiguration()
    configuration.cpuCount = options.cpus
    configuration.memorySize = UInt64(options.memoryMiB) * 1024 * 1024

    let loader = VZLinuxBootLoader(kernelURL: URL(fileURLWithPath: options.kernel))
    loader.initialRamdiskURL = URL(fileURLWithPath: options.initramfs)
    loader.commandLine = options.commandLine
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

final class Delegate: NSObject, VZVirtualMachineDelegate {
    func guestDidStop(_ virtualMachine: VZVirtualMachine) {
        exit(0)
    }

    func virtualMachine(_ virtualMachine: VZVirtualMachine, didStopWithError error: Error) {
        fail("the virtual machine stopped with an error: \(error.localizedDescription)")
    }
}

let options: HelperOptions
do {
    options = try parseOptions(Array(CommandLine.arguments.dropFirst()))
} catch {
    fail("\(error)", code: 64)
}
guard VZVirtualMachine.isSupported else {
    fail("Virtualization.framework is not supported on this host")
}
let control = connectControl(options.controlSocket)
let configuration: VZVirtualMachineConfiguration
do {
    configuration = try makeConfiguration(options, control: control)
} catch {
    fail("the framework rejected the machine configuration: \(error.localizedDescription)")
}
let delegate = Delegate()
let machine = VZVirtualMachine(configuration: configuration)
machine.delegate = delegate
machine.start { result in
    if case .failure(let error) = result {
        fail("the framework refused to start the virtual machine: \(error.localizedDescription)")
    }
}
dispatchMain()
