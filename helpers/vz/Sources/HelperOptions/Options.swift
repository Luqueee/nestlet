import Foundation

/// A disk to attach, in the order given on the command line.
public struct DiskOption: Equatable {
    public var path: String
    public var readOnly: Bool
}

/// Everything the runtime tells the helper. Flags only: there is no other protocol.
public struct HelperOptions: Equatable {
    public var kernel: String
    public var initramfs: String
    public var commandLine: String
    public var cpus: Int
    public var memoryMiB: Int
    /// Attachment order: the first is the guest's `vda`.
    public var disks: [DiskOption]
    public var controlSocket: String
}

public struct UsageError: Error, Equatable, CustomStringConvertible {
    public var description: String
    init(_ description: String) { self.description = description }
}

private let readOnlySuffix = ",ro"

/// Parse the helper's arguments (without the program name).
///
/// `--disk <path>[,ro]` marks a read-only disk with one trailing `,ro`; the rest is the
/// path, verbatim. Every other flag takes exactly one value and may appear once. Unknown
/// flags, missing values and missing required flags are errors.
public func parseOptions(_ arguments: [String]) throws -> HelperOptions {
    var single: [String: String] = [:]
    var disks: [DiskOption] = []
    var index = 0
    let flags: Set<String> = [
        "--kernel", "--initramfs", "--cmdline", "--cpus", "--memory-mib", "--control-socket",
    ]
    while index < arguments.count {
        let flag = arguments[index]
        guard flag == "--disk" || flags.contains(flag) else {
            throw UsageError("unknown argument \(flag)")
        }
        guard index + 1 < arguments.count else {
            throw UsageError("\(flag) needs a value")
        }
        let value = arguments[index + 1]
        index += 2
        if flag == "--disk" {
            if value.hasSuffix(readOnlySuffix) {
                disks.append(DiskOption(path: String(value.dropLast(readOnlySuffix.count)), readOnly: true))
            } else {
                disks.append(DiskOption(path: value, readOnly: false))
            }
            continue
        }
        guard single[flag] == nil else {
            throw UsageError("\(flag) given more than once")
        }
        single[flag] = value
    }
    func required(_ flag: String) throws -> String {
        guard let value = single[flag] else { throw UsageError("\(flag) is required") }
        return value
    }
    func positive(_ flag: String) throws -> Int {
        let text = try required(flag)
        guard let number = Int(text), number > 0 else {
            throw UsageError("\(flag) must be a positive integer, not \(text)")
        }
        return number
    }
    for disk in disks where disk.path.isEmpty {
        throw UsageError("--disk needs a path")
    }
    return HelperOptions(
        kernel: try required("--kernel"),
        initramfs: try required("--initramfs"),
        commandLine: try required("--cmdline"),
        cpus: try positive("--cpus"),
        memoryMiB: try positive("--memory-mib"),
        disks: disks,
        controlSocket: try required("--control-socket")
    )
}
