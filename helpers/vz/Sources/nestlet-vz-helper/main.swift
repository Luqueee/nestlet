import Foundation
import HelperOptions
import Virtualization

// One process per machine. It runs a Linux or macOS guest on Virtualization.framework,
// connects the guest's control channel to the runtime's control socket (the named console
// port for Linux, a virtio socket the agent connects to for macOS) and exits when the VM
// stops. The runtime kills this process to stop the VM, and holds the other end of its
// standard input: when that closes the runtime is gone, however it ended, and the helper
// takes the VM with it. `install` instead creates a macOS
// bundle from a restore image and `provision` boots a new bundle once to create its account.
//
// Exit status: 0 when the guest stopped itself (or an installation finished); 64 for a
// usage error; 1 for any other failure. Every failure prints one
// `nestlet-vz-helper: <reason>` line on stderr, where a Linux guest's boot console also
// appears.

final class Delegate: NSObject, VZVirtualMachineDelegate {
    func guestDidStop(_ virtualMachine: VZVirtualMachine) {
        exit(0)
    }

    func virtualMachine(_ virtualMachine: VZVirtualMachine, didStopWithError error: Error) {
        fail("the virtual machine stopped with an error: \(error.localizedDescription)")
    }
}

/// End this process, and with it the VM, when the runtime's end of standard input closes.
func endWithHost() {
    Thread.detachNewThread {
        var byte: UInt8 = 0
        while true {
            let count = read(STDIN_FILENO, &byte, 1)
            if count == 0 { fail("the host that started this machine is gone") }
            if count < 0 && errno != EINTR {
                fail("cannot watch the host: \(String(cString: strerror(errno)))")
            }
        }
    }
}

func run(_ options: HelperOptions) {
    endWithHost()
    let control: FileHandle
    switch options.control {
    case .socket(let path): control = connectControl(path)
    case .descriptor(let number):
        control = FileHandle(fileDescriptor: number, closeOnDealloc: true)
    }
    let configuration: VZVirtualMachineConfiguration
    var bridge: ControlBridge?
    do {
        switch options.boot {
        case .linux(let kernel, let initramfs, let commandLine):
            configuration = try makeLinuxConfiguration(
                options, kernel: kernel, initramfs: initramfs, commandLine: commandLine,
                control: control)
        case .macOS(let boot):
            configuration = try makeMacOSConfiguration(options, boot: boot)
            bridge = ControlBridge(control: control)
        }
    } catch {
        fail("the framework rejected the machine configuration: \(error.localizedDescription)")
    }
    let delegate = Delegate()
    let machine = VZVirtualMachine(configuration: configuration)
    machine.delegate = delegate
    if case .macOS(let boot) = options.boot, let bridge {
        guard let device = machine.socketDevices.first as? VZVirtioSocketDevice else {
            fail("the machine has no virtio socket device")
        }
        let listener = VZVirtioSocketListener()
        listener.delegate = bridge
        device.setSocketListener(listener, forPort: boot.vsockPort)
    }
    machine.start { result in
        if case .failure(let error) = result {
            fail("the framework refused to start the virtual machine: \(error.localizedDescription)")
        }
    }
    // Keep the machine, delegate and bridge alive for the life of the process.
    withExtendedLifetime((machine, delegate, bridge)) { dispatchMain() }
}

signal(SIGPIPE, SIG_IGN)
let command: Command
do {
    command = try parseCommand(Array(CommandLine.arguments.dropFirst()))
} catch {
    fail("\(error)", code: 64)
}
guard VZVirtualMachine.isSupported else {
    fail("Virtualization.framework is not supported on this host")
}
switch command {
case .run(let options):
    run(options)
case .install(let options):
    runInstall(options)
    dispatchMain()
case .provision(let options):
    runProvision(options)
}
