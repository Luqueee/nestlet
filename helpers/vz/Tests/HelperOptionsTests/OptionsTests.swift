import XCTest
@testable import HelperOptions

final class OptionsTests: XCTestCase {
    /// The exact argument list the Rust backend builds (see `argv.rs`).
    let rustArguments = [
        "--kernel", "/k/Image", "--initramfs", "/k/initramfs",
        "--cmdline", "console=hvc0 panic=-1", "--cpus", "2", "--memory-mib", "512",
        "--disk", "/d/root.raw", "--disk", "/d/work.raw", "--disk", "/d/input.raw,ro",
        "--control-socket", "/run/control.sock",
    ]

    func testParsesWhatTheRuntimeSends() throws {
        let options = try parseOptions(rustArguments)
        XCTAssertEqual(options, HelperOptions(
            kernel: "/k/Image", initramfs: "/k/initramfs", commandLine: "console=hvc0 panic=-1",
            cpus: 2, memoryMiB: 512,
            disks: [
                DiskOption(path: "/d/root.raw", readOnly: false),
                DiskOption(path: "/d/work.raw", readOnly: false),
                DiskOption(path: "/d/input.raw", readOnly: true),
            ],
            controlSocket: "/run/control.sock"))
    }

    func testCommandLineAndPathsPassThroughVerbatim() throws {
        var arguments = rustArguments
        arguments[5] = "console=hvc0 root=\"/dev/vda 1\" --disk x,ro $HOME 'q' ;|&\n--cpus"
        arguments[11] = "/d/we ird,\"'.raw"
        let options = try parseOptions(arguments)
        XCTAssertEqual(options.commandLine, arguments[5])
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
}
