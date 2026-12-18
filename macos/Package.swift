// swift-tools-version: 5.10
import PackageDescription

let package = Package(
    name: "MacExplorer",
    platforms: [
        .macOS(.v14)
    ],
    products: [
        .library(name: "MacExplorerCore", targets: ["MacExplorerCore"]),
        .executable(name: "MacExplorer", targets: ["MacExplorerApp"]),
        .executable(name: "MacExplorerSelfTest", targets: ["MacExplorerSelfTest"]),
    ],
    targets: [
        .target(
            name: "MacExplorerCore",
            path: "Sources/MacExplorerCore"
        ),
        .executableTarget(
            name: "MacExplorerApp",
            dependencies: ["MacExplorerCore"],
            path: "Sources/MacExplorerApp"
        ),
        .executableTarget(
            name: "MacExplorerSelfTest",
            dependencies: ["MacExplorerCore"],
            path: "Tests/MacExplorerTests"
        ),
    ]
)
