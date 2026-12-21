// swift-tools-version:5.9
import PackageDescription

var products: [Product] = [
    .library(name: "KeyrivenBridge", targets: ["KeyrivenBridge"]),
    .library(name: "KeyrivenMonitorKit", targets: ["KeyrivenMonitorKit"]),
]

var targets: [Target] = [
    .systemLibrary(name: "CKeyrivenCore", path: "Sources/CKeyrivenCore"),
    .target(
        name: "KeyrivenBridge",
        dependencies: ["CKeyrivenCore"],
        path: "Sources/KeyrivenBridge"
    ),
    .target(
        name: "KeyrivenMonitorKit",
        dependencies: ["CKeyrivenCore"],
        path: "Sources/KeyrivenMonitorKit"
    ),
    .testTarget(
        name: "KeyrivenBridgeTests",
        dependencies: ["KeyrivenBridge", "CKeyrivenCore"],
        path: "Tests/KeyrivenBridgeTests"
    ),
    .testTarget(
        name: "KeyrivenMonitorKitTests",
        dependencies: ["KeyrivenMonitorKit", "CKeyrivenCore"],
        path: "Tests/KeyrivenMonitorKitTests"
    ),
]

#if os(macOS)
products.append(.executable(name: "Keyriven", targets: ["Keyriven"]))
targets.append(
    .target(
        name: "KeyrivenApp",
        dependencies: ["KeyrivenBridge", "KeyrivenMonitorKit", "CKeyrivenCore"],
        path: "Sources/Keyriven"
    )
)
targets.append(
    .executableTarget(
        name: "Keyriven",
        dependencies: ["KeyrivenApp"],
        path: "Sources/KeyrivenMain"
    )
)
targets.append(
    .testTarget(
        name: "KeyrivenAppTests",
        dependencies: ["KeyrivenApp", "KeyrivenBridge", "KeyrivenMonitorKit", "CKeyrivenCore"],
        path: "Tests/KeyrivenAppTests"
    )
)
#endif

let package = Package(
    name: "Keyriven",
    platforms: [.macOS(.v12)],
    products: products,
    targets: targets
)
