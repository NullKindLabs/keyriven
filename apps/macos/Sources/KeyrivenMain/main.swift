import AppKit
import Foundation
import KeyrivenApp

let arguments = CommandLine.arguments
if arguments.contains("--smoke") {
    exit(Smoke.run(arguments: arguments))
}

let launchArguments = Array(arguments.dropFirst())
let startInMonitor = launchArguments.contains("--monitor") || launchArguments.first == "monitor"
let application = NSApplication.shared
let delegate = AppDelegate()
delegate.startInMonitor = startInMonitor
application.delegate = delegate
application.setActivationPolicy(.accessory)
application.run()
