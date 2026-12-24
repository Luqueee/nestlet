import XCTest
@testable import HelperOptions

final class OptionsTests: XCTestCase {
    /// The exact argument list the Rust backend builds for a Linux guest (see `argv.rs`).
    let rustArguments = [
        "--kernel", "/k/Image", "--initramfs", "/k/initramfs",
        "--cmdline", "console=hvc0 panic=-1", "--cpus", "2", "--memory-mib", "512",
        "--disk", "/d/root.raw", "--disk", "/d/work.raw", "--disk", "/d/input.raw,ro",
        "--control-socket", "/run/control.sock",
    ]

    /// The exact argument list the Rust backend builds for a macOS guest.
    let macOSArguments = [
        "--boot", "macos", "--hardware-model", "/b/hardware-model.bin",
        "--auxiliary-storage", "/i/auxiliary.bin", "--machine-identifier", "/i/machine-id.bin",
        "--vsock-port", "1024", "--cpus", "2", "--memory-mib", "512",
        "--disk", "/i/disk.img", "--control-socket", "/run/control.sock",
    ]

    func testParsesWhatTheRuntimeSends() throws {
        let options = try parseOptions(rustArguments)
        XCTAssertEqual(options, HelperOptions(
            boot: .linux(kernel: "/k/Image", initramfs: "/k/initramfs", commandLine: "console=hvc0 panic=-1"),
            cpus: 2, memoryMiB: 512,
            disks: [
                DiskOption(path: "/d/root.raw", readOnly: false),
                DiskOption(path: "/d/work.raw", readOnly: false),
                DiskOption(path: "/d/input.raw", readOnly: true),
            ],
            control: .socket("/run/control.sock"), network: nil))
    }

    func testTheControlChannelIsOneSocketOrOneInheritedDescriptor() throws {
        let without = Array(rustArguments.dropLast(2))
        XCTAssertEqual(try parseOptions(without + ["--control-fd", "7"]).control, .descriptor(7))
        XCTAssertThrowsError(try parseOptions(rustArguments + ["--control-fd", "7"]))
        XCTAssertThrowsError(try parseOptions(without))
        for bad in ["2", "0", "-1", "x", "", "99999999999"] {
            XCTAssertThrowsError(try parseOptions(without + ["--control-fd", bad]), bad)
        }
    }

    func testANetworkCardNeedsItsDescriptorAndItsAddress() throws {
        let mac = "52:54:00:12:34:56"
        XCTAssertEqual(
            try parseOptions(rustArguments + ["--network-fd", "9", "--network-mac", mac]).network,
            NetworkOption(descriptor: 9, mac: mac))
        XCTAssertThrowsError(try parseOptions(rustArguments + ["--network-fd", "9"]))
        XCTAssertThrowsError(try parseOptions(rustArguments + ["--network-mac", mac]))
        XCTAssertThrowsError(
            try parseOptions(rustArguments + ["--network-fd", "1", "--network-mac", mac]))
        XCTAssertThrowsError(
            try parseOptions(macOSArguments + ["--network-fd", "9", "--network-mac", mac]))
    }

    func testParsesTheMacOSArgumentsTheRuntimeSends() throws {
        XCTAssertEqual(try parseOptions(macOSArguments), HelperOptions(
            boot: .macOS(MacOSBoot(
                hardwareModel: "/b/hardware-model.bin", auxiliaryStorage: "/i/auxiliary.bin",
                machineIdentifier: "/i/machine-id.bin", vsockPort: 1024)),
            cpus: 2, memoryMiB: 512,
            disks: [DiskOption(path: "/i/disk.img", readOnly: false)],
            control: .socket("/run/control.sock"), network: nil))
        XCTAssertEqual(try parseCommand(macOSArguments), .run(try parseOptions(macOSArguments)))
    }

    func testTheTwoBootModesRefuseEachOthersFlags() {
        XCTAssertThrowsError(try parseOptions(macOSArguments + ["--kernel", "/k/Image"])) {
            XCTAssertEqual("\($0)", "--kernel is not valid with --boot macos")
        }
        XCTAssertThrowsError(try parseOptions(macOSArguments + ["--cmdline", "x"]))
        XCTAssertThrowsError(try parseOptions(rustArguments + ["--hardware-model", "/h"])) {
            XCTAssertEqual("\($0)", "--hardware-model is not valid without --boot macos")
        }
        XCTAssertThrowsError(try parseOptions(rustArguments + ["--vsock-port", "1024"]))
        XCTAssertThrowsError(try parseOptions(rustArguments + ["--boot", "macos"]))
        XCTAssertThrowsError(try parseOptions(rustArguments + ["--boot", "linux"]))
        for flag in ["--hardware-model", "--auxiliary-storage", "--machine-identifier", "--vsock-port"] {
            var arguments = macOSArguments
            let at = arguments.firstIndex(of: flag)!
            arguments.removeSubrange(at...at + 1)
            XCTAssertThrowsError(try parseOptions(arguments), flag)
        }
        for bad in ["0", "-1", "http", "4294967296", ""] {
            var arguments = macOSArguments
            arguments[9] = bad
            XCTAssertThrowsError(try parseOptions(arguments), bad)
        }
    }

    func testCommandLineAndPathsPassThroughVerbatim() throws {
        var arguments = rustArguments
        arguments[5] = "console=hvc0 root=\"/dev/vda 1\" --disk x,ro $HOME 'q' ;|&\n--cpus"
        arguments[11] = "/d/we ird,\"'.raw"
        let options = try parseOptions(arguments)
        XCTAssertEqual(options.boot, .linux(kernel: "/k/Image", initramfs: "/k/initramfs", commandLine: arguments[5]))
        XCTAssertEqual(options.disks[0].path, "/d/we ird,\"'.raw")
        XCTAssertFalse(options.disks[0].readOnly)
    }

    func testOnlyOneTrailingReadOnlyMarkIsStripped() throws {
        var arguments = rustArguments
        arguments[11] = "/d/x,ro,ro"
        let disk = try parseOptions(arguments).disks[0]
        XCTAssertEqual(disk, DiskOption(path: "/d/x,ro", readOnly: true))
    }

    func testRejectsAnythingElse() {
        XCTAssertThrowsError(try parseOptions(rustArguments + ["--net", "nat"]))
        XCTAssertThrowsError(try parseOptions(Array(rustArguments.dropLast())))
        XCTAssertThrowsError(try parseOptions(rustArguments + ["--cpus", "4"]))
        for flag in ["--kernel", "--initramfs", "--cmdline", "--cpus", "--memory-mib", "--control-socket"] {
            var arguments = rustArguments
            let at = arguments.firstIndex(of: flag)!
            arguments.removeSubrange(at...at + 1)
            XCTAssertThrowsError(try parseOptions(arguments), flag)
        }
        for bad in ["0", "-1", "two", "", "1.5"] {
            var arguments = rustArguments
            arguments[7] = bad
            XCTAssertThrowsError(try parseOptions(arguments), bad)
        }
        var empty = rustArguments
        empty[11] = ",ro"
        XCTAssertThrowsError(try parseOptions(empty))
    }

    func testNoDisksIsAllowedByTheParser() throws {
        let arguments = Array(rustArguments[0..<10]) + Array(rustArguments.suffix(2))
        XCTAssertEqual(try parseOptions(arguments).disks, [])
    }

    func testInstallTakesAnImageAndAnOutputDirectory() throws {
        let command = try parseCommand([
            "install", "--restore-image", "/r/image.ipsw", "--output", "/b/bundle",
        ])
        XCTAssertEqual(command, .install(InstallOptions(
            restoreImage: "/r/image.ipsw", output: "/b/bundle", cpus: nil, memoryMiB: nil, diskGiB: 64)))
        let sized = try parseInstall([
            "--restore-image", "/r", "--output", "/o", "--cpus", "6", "--memory-mib", "16384", "--disk-gib", "80",
        ])
        XCTAssertEqual(sized.cpus, 6)
        XCTAssertEqual(sized.memoryMiB, 16384)
        XCTAssertEqual(sized.diskGiB, 80)
        XCTAssertThrowsError(try parseInstall(["--output", "/o"]))
        XCTAssertThrowsError(try parseInstall(["--restore-image", "/r"]))
        XCTAssertThrowsError(try parseInstall(["--restore-image", "/r", "--output", "/o", "--disk", "x"]))
        XCTAssertThrowsError(try parseInstall(["--restore-image", "/r", "--output", "/o", "--disk-gib", "0"]))
        XCTAssertThrowsError(try parseInstall(["--restore-image", "/r", "--output", ""]))
    }

    func testProvisionTakesABundleAnAccountAndAPasswordFile() throws {
        let options = try parseCommand([
            "provision", "--bundle", "/b", "--user", "builder", "--password-file", "/p",
        ])
        XCTAssertEqual(options, .provision(ProvisionOptions(
            bundle: "/b", user: "builder", passwordFile: "/p", cpus: nil, memoryMiB: nil)))
        XCTAssertEqual(
            try parseProvision(["--bundle", "/b", "--user", "_a-1", "--password-file", "/p", "--cpus", "2", "--memory-mib", "4096"]).cpus,
            2)
        for bad in ["", "Root", "1abc", "a b", "a;b", "é", String(repeating: "a", count: 32)] {
            XCTAssertThrowsError(
                try parseProvision(["--bundle", "/b", "--user", bad, "--password-file", "/p"]), bad)
        }
        XCTAssertThrowsError(try parseProvision(["--bundle", "/b", "--user", "u"]))
        XCTAssertThrowsError(try parseProvision(["--bundle", "/b", "--user", "u", "--password-file", "/p", "--password", "x"]))
    }
}
