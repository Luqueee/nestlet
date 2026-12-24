import Foundation
import HelperOptions
import Virtualization

/// Boot a freshly installed bundle once so the framework's first-boot setup (macOS 27 and
/// later) creates the account, turns Remote Login on and leaves nobody logged in. The
/// machine has a graphics device (first-boot setup did not take effect without one on the
/// recorded host) and a NAT network device so the account can be reached over SSH; no
/// window is shown. Its machine identifier is not kept: every instance gets its own.
///
/// The NAT device's MAC address is printed on stderr so the caller can find the guest's
/// lease. The process exits 0 when the guest stops itself.
func runProvision(_ options: ProvisionOptions) {
    let bundle = URL(fileURLWithPath: options.bundle)
    let passwordText: String
    do {
        passwordText = try String(contentsOfFile: options.passwordFile, encoding: .utf8)
    } catch {
        fail("cannot read \(options.passwordFile): \(error.localizedDescription)")
    }
    let password = passwordText.trimmingCharacters(in: .newlines)
    guard !password.isEmpty else { fail("\(options.passwordFile) is empty") }
    do {
        guard
            let hardwareModel = VZMacHardwareModel(
                dataRepresentation: try Data(
                    contentsOf: bundle.appendingPathComponent("hardware-model.bin")))
        else { fail("hardware-model.bin is not a hardware model") }
        guard hardwareModel.isSupported else {
            fail("this host does not support the bundle's hardware model")
        }
        let configuration = VZVirtualMachineConfiguration()
        configuration.cpuCount = options.cpus ?? 4
        configuration.memorySize = UInt64(options.memoryMiB ?? 8192) * 1024 * 1024
        let platform = VZMacPlatformConfiguration()
        platform.hardwareModel = hardwareModel
        platform.auxiliaryStorage = VZMacAuxiliaryStorage(
            url: bundle.appendingPathComponent("auxiliary.bin"))
        platform.machineIdentifier = VZMacMachineIdentifier()
        configuration.platform = platform
        configuration.bootLoader = VZMacOSBootLoader()
        let attachment = try VZDiskImageStorageDeviceAttachment(
            url: bundle.appendingPathComponent("disk.img"), readOnly: false)
        configuration.storageDevices = [VZVirtioBlockDeviceConfiguration(attachment: attachment)]
        configuration.entropyDevices = [VZVirtioEntropyDeviceConfiguration()]
        let graphics = VZMacGraphicsDeviceConfiguration()
        graphics.displays = [
            VZMacGraphicsDisplayConfiguration(widthInPixels: 1920, heightInPixels: 1080, pixelsPerInch: 80)
        ]
        configuration.graphicsDevices = [graphics]
        let network = VZVirtioNetworkDeviceConfiguration()
        network.attachment = VZNATNetworkDeviceAttachment()
        configuration.networkDevices = [network]
        try configuration.validate()
        warn("guest MAC \(network.macAddress.string)")

        let start = VZMacOSVirtualMachineStartOptions()
        // Only the SDK of macOS 27, which comes with Swift 6.4, declares these options.
        #if compiler(>=6.4)
        if #available(macOS 27.0, *) {
            let provisioning = VZMacGuestProvisioningOptions()
            provisioning.fullName = options.user
            provisioning.username = options.user
            provisioning.password = password
            provisioning.logsInAutomatically = false
            provisioning.enablesRemoteLogin = true
            try start.setGuestProvisioning(provisioning)
        } else {
            fail("first-boot provisioning needs macOS 27 or later on the host")
        }
        #else
        fail("this helper was built without first-boot provisioning: build it with Swift 6.4 or later")
        #endif

        let delegate = Delegate()
        let machine = VZVirtualMachine(configuration: configuration)
        machine.delegate = delegate
        machine.start(options: start) { error in
            if let error {
                fail("the framework refused to start the virtual machine: \(error.localizedDescription)")
            }
        }
        withExtendedLifetime((machine, delegate)) { dispatchMain() }
    } catch {
        fail("the framework rejected the machine configuration: \(error.localizedDescription)")
    }
}
