import Foundation

/// A disk to attach, in the order given on the command line.
public struct DiskOption: Equatable {
    public var path: String
    public var readOnly: Bool

    public init(path: String, readOnly: Bool) {
        self.path = path
        self.readOnly = readOnly
    }
}

/// How the machine starts.
public enum Boot: Equatable {
    /// A Linux kernel and initramfs started directly with a command line.
    case linux(kernel: String, initramfs: String, commandLine: String)
    /// A macOS guest started from its installed disk (the first `--disk`) and these files.
    case macOS(MacOSBoot)
}

public struct MacOSBoot: Equatable {
    public var hardwareModel: String
    public var auxiliaryStorage: String
    /// Read when it exists; otherwise a fresh identifier is generated and written here.
    public var machineIdentifier: String
    /// Virtio socket port the guest agent connects to.
    public var vsockPort: UInt32
}

/// The host's end of the control channel.
public enum Control: Equatable {
    /// A Unix socket the helper connects to.
    case socket(String)
    /// A connected socket the helper inherited. The host uses it when the path of the
    /// machine does not fit a socket address.
    case descriptor(Int32)
}

/// The one network card of a Linux guest.
public struct NetworkOption: Equatable {
    /// An inherited, connected datagram socket: one Ethernet frame per datagram.
    public var descriptor: Int32
    public var mac: String

    public init(descriptor: Int32, mac: String) {
        self.descriptor = descriptor
        self.mac = mac
    }
}

/// Everything the runtime tells the helper to run a machine. Flags only: there is no other
/// protocol, except that the helper ends when its standard input does.
public struct HelperOptions: Equatable {
    public var boot: Boot
    public var cpus: Int
    public var memoryMiB: Int
    /// Attachment order: the first is the guest's `vda` (Linux) or its system disk (macOS).
    public var disks: [DiskOption]
    public var control: Control
    /// `nil` for a machine without a network: it gets no card at all.
    public var network: NetworkOption?
}

/// `nestlet-vz-helper install`: create a macOS bundle's disk, auxiliary storage and
/// hardware model from a local restore image.
public struct InstallOptions: Equatable {
    public var restoreImage: String
    /// A directory that must not exist; it is created and, on failure, removed.
    public var output: String
    public var cpus: Int?
    public var memoryMiB: Int?
    public var diskGiB: Int
}

/// `nestlet-vz-helper provision`: boot a freshly installed bundle once, with a graphics
/// device and a NAT network, so the framework's first-boot setup creates an account.
public struct ProvisionOptions: Equatable {
    public var bundle: String
    public var user: String
    /// A file holding the account's password: it is never an argument, so it does not
    /// appear in process listings.
    public var passwordFile: String
    public var cpus: Int?
    public var memoryMiB: Int?
}

public enum Command: Equatable {
    case run(HelperOptions)
    case install(InstallOptions)
    case provision(ProvisionOptions)
}

public struct UsageError: Error, Equatable, CustomStringConvertible {
    public var description: String
    init(_ description: String) { self.description = description }
}

private let readOnlySuffix = ",ro"
private let linuxFlags: Set<String> = [
    "--kernel", "--initramfs", "--cmdline", "--network-fd", "--network-mac",
]
private let macOSFlags: Set<String> = [
    "--hardware-model", "--auxiliary-storage", "--machine-identifier", "--vsock-port",
]
private let commonFlags: Set<String> = [
    "--boot", "--cpus", "--memory-mib", "--control-socket", "--control-fd",
]

/// Split `arguments` into single-valued flags and repeated `--disk` values; `allowed` lists
/// the flags that take exactly one value and may appear once.
private func split(_ arguments: [String], allowed: Set<String>, repeated: String?) throws
    -> (single: [String: String], repeated: [String])
{
    var single: [String: String] = [:]
    var many: [String] = []
    var index = 0
    while index < arguments.count {
        let flag = arguments[index]
        guard flag == repeated || allowed.contains(flag) else {
            throw UsageError("unknown argument \(flag)")
        }
        guard index + 1 < arguments.count else {
            throw UsageError("\(flag) needs a value")
        }
        let value = arguments[index + 1]
        index += 2
        if flag == repeated {
            many.append(value)
            continue
        }
        guard single[flag] == nil else {
            throw UsageError("\(flag) given more than once")
        }
        single[flag] = value
    }
    return (single, many)
}

private func positive(_ flag: String, _ value: String) throws -> Int {
    guard let number = Int(value), number > 0 else {
        throw UsageError("\(flag) must be a positive integer, not \(value)")
    }
    return number
}

/// An inherited descriptor: never one of the standard streams.
private func descriptor(_ flag: String, _ value: String) throws -> Int32 {
    guard let number = Int32(value), number > 2 else {
        throw UsageError("\(flag) must be an inherited descriptor, not \(value)")
    }
    return number
}

/// Parse the helper's arguments (without the program name).
public func parseCommand(_ arguments: [String]) throws -> Command {
    if arguments.first == "install" {
        return .install(try parseInstall(Array(arguments.dropFirst())))
    }
    if arguments.first == "provision" {
        return .provision(try parseProvision(Array(arguments.dropFirst())))
    }
    return .run(try parseOptions(arguments))
}

/// Parse the arguments of a machine run.
///
/// `--disk <path>[,ro]` marks a read-only disk with one trailing `,ro`; the rest is the
/// path, verbatim. Every other flag takes exactly one value and may appear once. Without
/// `--boot` the machine boots Linux directly and needs `--kernel`, `--initramfs` and
/// `--cmdline`; `--boot macos` needs `--hardware-model`, `--auxiliary-storage`,
/// `--machine-identifier` and `--vsock-port` and refuses the Linux flags. The control
/// channel is exactly one of `--control-socket` and `--control-fd`; `--network-fd` and
/// `--network-mac` go together. Unknown flags, missing values and missing required flags
/// are errors.
public func parseOptions(_ arguments: [String]) throws -> HelperOptions {
    let (single, diskValues) = try split(
        arguments, allowed: linuxFlags.union(macOSFlags).union(commonFlags), repeated: "--disk")
    func required(_ flag: String) throws -> String {
        guard let value = single[flag] else { throw UsageError("\(flag) is required") }
        return value
    }
    let macOS: Bool
    switch single["--boot"] {
    case nil: macOS = false
    case "macos": macOS = true
    case let other?: throw UsageError("--boot must be macos, not \(other)")
    }
    let forbidden = macOS ? linuxFlags : macOSFlags
    for flag in forbidden.sorted() where single[flag] != nil {
        throw UsageError("\(flag) is not valid \(macOS ? "with" : "without") --boot macos")
    }
    let disks = diskValues.map { value in
        value.hasSuffix(readOnlySuffix)
            ? DiskOption(path: String(value.dropLast(readOnlySuffix.count)), readOnly: true)
            : DiskOption(path: value, readOnly: false)
    }
    for disk in disks where disk.path.isEmpty {
        throw UsageError("--disk needs a path")
    }
    let boot: Boot
    if macOS {
        let port = try positive("--vsock-port", try required("--vsock-port"))
        guard port <= Int(UInt32.max) else {
            throw UsageError("--vsock-port out of range: \(port)")
        }
        boot = .macOS(MacOSBoot(
            hardwareModel: try required("--hardware-model"),
            auxiliaryStorage: try required("--auxiliary-storage"),
            machineIdentifier: try required("--machine-identifier"),
            vsockPort: UInt32(port)))
    } else {
        boot = .linux(
            kernel: try required("--kernel"),
            initramfs: try required("--initramfs"),
            commandLine: try required("--cmdline"))
    }
    let control: Control
    switch (single["--control-socket"], single["--control-fd"]) {
    case (let path?, nil): control = .socket(path)
    case (nil, let number?): control = .descriptor(try descriptor("--control-fd", number))
    default: throw UsageError("give exactly one of --control-socket and --control-fd")
    }
    var network: NetworkOption?
    switch (single["--network-fd"], single["--network-mac"]) {
    case (nil, nil): break
    case (let number?, let mac?):
        network = NetworkOption(descriptor: try descriptor("--network-fd", number), mac: mac)
    default: throw UsageError("--network-fd and --network-mac go together")
    }
    return HelperOptions(
        boot: boot,
        cpus: try positive("--cpus", try required("--cpus")),
        memoryMiB: try positive("--memory-mib", try required("--memory-mib")),
        disks: disks,
        control: control,
        network: network
    )
}

/// Parse the arguments after `install`.
public func parseInstall(_ arguments: [String]) throws -> InstallOptions {
    let (single, _) = try split(
        arguments,
        allowed: ["--restore-image", "--output", "--cpus", "--memory-mib", "--disk-gib"],
        repeated: nil)
    func required(_ flag: String) throws -> String {
        guard let value = single[flag], !value.isEmpty else {
            throw UsageError("\(flag) is required")
        }
        return value
    }
    return InstallOptions(
        restoreImage: try required("--restore-image"),
        output: try required("--output"),
        cpus: try single["--cpus"].map { try positive("--cpus", $0) },
        memoryMiB: try single["--memory-mib"].map { try positive("--memory-mib", $0) },
        diskGiB: try single["--disk-gib"].map { try positive("--disk-gib", $0) } ?? 64
    )
}

/// Parse the arguments after `provision`. The user name must be a plain account name:
/// lowercase letters, digits, `_` and `-`, starting with a letter or `_`.
public func parseProvision(_ arguments: [String]) throws -> ProvisionOptions {
    let (single, _) = try split(
        arguments,
        allowed: ["--bundle", "--user", "--password-file", "--cpus", "--memory-mib"],
        repeated: nil)
    func required(_ flag: String) throws -> String {
        guard let value = single[flag], !value.isEmpty else {
            throw UsageError("\(flag) is required")
        }
        return value
    }
    let user = try required("--user")
    let first = user.unicodeScalars.first!
    guard
        (first == "_" || ("a"..."z").contains(first)),
        user.unicodeScalars.allSatisfy({
            $0 == "_" || $0 == "-" || ("a"..."z").contains($0) || ("0"..."9").contains($0)
        }), user.count <= 31
    else {
        throw UsageError("--user must be a plain account name, not \(user)")
    }
    return ProvisionOptions(
        bundle: try required("--bundle"),
        user: user,
        passwordFile: try required("--password-file"),
        cpus: try single["--cpus"].map { try positive("--cpus", $0) },
        memoryMiB: try single["--memory-mib"].map { try positive("--memory-mib", $0) }
    )
}
