import Foundation
import HelperOptions
import Virtualization

/// Install macOS from a local restore image into a new bundle directory: a sparse raw
/// disk, auxiliary storage and the hardware model. The directory must not exist; it is
/// removed again if the installation fails. No manifest is written (sealing is a separate
/// step) and no machine identifier is kept: an instance gets its own when it first starts.
///
/// Framework calls run on the main queue; this function returns immediately and exits the
/// process when the installation ends.
func runInstall(_ options: InstallOptions) {
    let output = URL(fileURLWithPath: options.output)
    guard !FileManager.default.fileExists(atPath: output.path) else {
        fail("\(output.path) already exists")
    }
    let image = URL(fileURLWithPath: options.restoreImage)
    guard FileManager.default.fileExists(atPath: image.path) else {
        fail("restore image \(image.path) does not exist")
    }
    func abort(_ message: String) -> Never {
        try? FileManager.default.removeItem(at: output)
        fail(message)
    }
    VZMacOSRestoreImage.load(from: image) { result in
        DispatchQueue.main.async {
            let restoreImage: VZMacOSRestoreImage
            switch result {
            case .success(let loaded): restoreImage = loaded
            case .failure(let error): fail("cannot read the restore image: \(error.localizedDescription)")
            }
            guard let requirements = restoreImage.mostFeaturefulSupportedConfiguration else {
                fail("this host supports no hardware model of the restore image")
            }
            let cpus = options.cpus ?? max(4, requirements.minimumSupportedCPUCount)
            let memory = UInt64(options.memoryMiB ?? 8192) * 1024 * 1024
            guard cpus >= requirements.minimumSupportedCPUCount else {
                fail("the restore image needs at least \(requirements.minimumSupportedCPUCount) CPUs")
            }
            guard memory >= requirements.minimumSupportedMemorySize else {
                fail("the restore image needs at least \(requirements.minimumSupportedMemorySize / (1024 * 1024)) MiB")
            }
            do {
                try FileManager.default.createDirectory(
                    at: output, withIntermediateDirectories: false,
                    attributes: [.posixPermissions: 0o700])
                let hardwareModel = requirements.hardwareModel
                try hardwareModel.dataRepresentation.write(
                    to: output.appendingPathComponent("hardware-model.bin"))
                let diskURL = output.appendingPathComponent("disk.img")
                guard FileManager.default.createFile(atPath: diskURL.path, contents: nil) else {
                    abort("cannot create \(diskURL.path)")
                }
                let handle = try FileHandle(forWritingTo: diskURL)
                try handle.truncate(atOffset: UInt64(options.diskGiB) << 30)
                try handle.close()
                let auxiliary = try VZMacAuxiliaryStorage(
                    creatingStorageAt: output.appendingPathComponent("auxiliary.bin"),
                    hardwareModel: hardwareModel, options: [])

                let configuration = VZVirtualMachineConfiguration()
                configuration.cpuCount = cpus
                configuration.memorySize = memory
                let platform = VZMacPlatformConfiguration()
                platform.hardwareModel = hardwareModel
                platform.auxiliaryStorage = auxiliary
                platform.machineIdentifier = VZMacMachineIdentifier()
                configuration.platform = platform
                configuration.bootLoader = VZMacOSBootLoader()
                let attachment = try VZDiskImageStorageDeviceAttachment(url: diskURL, readOnly: false)
                configuration.storageDevices = [VZVirtioBlockDeviceConfiguration(attachment: attachment)]
                configuration.entropyDevices = [VZVirtioEntropyDeviceConfiguration()]
                let graphics = VZMacGraphicsDeviceConfiguration()
                graphics.displays = [
                    VZMacGraphicsDisplayConfiguration(widthInPixels: 1920, heightInPixels: 1080, pixelsPerInch: 80)
                ]
                configuration.graphicsDevices = [graphics]
                try configuration.validate()

                let installer = VZMacOSInstaller(
                    virtualMachine: VZVirtualMachine(configuration: configuration),
                    restoringFromImageAt: image)
                var last = -1
                // dispatchMain() does not run the main run loop, so a Timer would never fire.
                let timer = DispatchSource.makeTimerSource(queue: .main)
                timer.schedule(deadline: .now() + 5, repeating: 5)
                timer.setEventHandler {
                    let percent = Int(installer.progress.fractionCompleted * 100)
                    if percent != last {
                        last = percent
                        warn("installing: \(percent)%")
                    }
                }
                timer.resume()
                installer.install { result in
                    timer.cancel()
                    if case .failure(let error) = result {
                        abort("the installation failed: \(error.localizedDescription)")
                    }
                    warn("installed macOS \(restoreImage.buildVersion) into \(output.path)")
                    exit(0)
                }
            } catch {
                abort("cannot prepare the installation: \(error.localizedDescription)")
            }
        }
    }
}
