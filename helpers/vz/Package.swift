// swift-tools-version:5.9
import PackageDescription

// Helper process that links Virtualization.framework for the `vz` backend.
// It is not a Cargo workspace member and is built only on macOS.
let package = Package(
    name: "nestlet-vz-helper",
    platforms: [.macOS(.v13)],
    targets: [
        .executableTarget(name: "nestlet-vz-helper", path: "Sources/nestlet-vz-helper")
    ]
)
