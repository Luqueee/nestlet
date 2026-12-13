// swift-tools-version:5.9
import PackageDescription

// Helper process that links Virtualization.framework for the `vz` backend.
// It is not a Cargo workspace member. `HelperOptions` (flag parsing) builds anywhere;
// the executable needs macOS and Virtualization.framework.
let package = Package(
    name: "nestlet-vz-helper",
    platforms: [.macOS(.v13)],
    targets: [
        .target(name: "HelperOptions", path: "Sources/HelperOptions"),
        .executableTarget(
            name: "nestlet-vz-helper",
            dependencies: ["HelperOptions"],
            path: "Sources/nestlet-vz-helper"
        ),
        .testTarget(
            name: "HelperOptionsTests",
            dependencies: ["HelperOptions"],
            path: "Tests/HelperOptionsTests"
        ),
    ]
)
