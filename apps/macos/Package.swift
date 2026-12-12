// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "Rustybot",
    platforms: [.macOS(.v14)],
    products: [
        .executable(name: "Rustybot", targets: ["Rustybot"])
    ],
    targets: [
        .target(
            name: "RustybotKit",
            path: "Sources/RustybotKit"
        ),
        .executableTarget(
            name: "Rustybot",
            dependencies: ["RustybotKit"],
            path: "Sources/Rustybot"
        ),
        .testTarget(
            name: "RustybotKitTests",
            dependencies: ["RustybotKit"],
            path: "Tests/RustybotKitTests"
        )
    ],
    swiftLanguageModes: [.v5]
)
