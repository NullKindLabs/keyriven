import AppKit
import CoreGraphics
import Foundation
import KeyrivenBridge
#if canImport(ScreenCaptureKit)
import ScreenCaptureKit
#endif

/// Captures optional, local, memory-only per-window preview thumbnails.
/// Uses ScreenCaptureKit / SCScreenshotManager on macOS 14+ and gracefully
/// degrades to crisp app-icon fallback when Screen Recording is denied,
/// unavailable, or on macOS 12–13.
final class MacWindowPreviewProvider {
    private struct InFlightKey: Hashable {
        let generation: UInt64
        let windowId: String
    }

    var onInvalidated: (() -> Void)?

    let cache: WindowPreviewCache
    private let maxConcurrentCaptures = 3
    private let queue = DispatchQueue(label: "io.github.prakhar-1005.keyriven.preview", qos: .userInitiated)
    private let semaphore: DispatchSemaphore
    private var inFlight = Set<InFlightKey>()
    private var failedWindowStatuses: [String: String] = [:]
    private let stateLock = NSLock()
    private var activeGeneration: UInt64 = 0
    private var lastPermissionGranted: Bool = false
    private var lockObserver: NSObjectProtocol?
    private var terminateObserver: NSObjectProtocol?

    init(cache: WindowPreviewCache = WindowPreviewCache()) {
        self.cache = cache
        self.semaphore = DispatchSemaphore(value: maxConcurrentCaptures)
        self.lastPermissionGranted = Self.preflightScreenRecording()
        observeLifecycleNotifications()
    }

    private static func preflightScreenRecording() -> Bool {
        if #available(macOS 14.0, *) {
            return CGPreflightScreenCaptureAccess()
        }
        return false
    }

    deinit {
        if let obs = lockObserver {
            DistributedNotificationCenter.default().removeObserver(obs)
        }
        if let obs = terminateObserver {
            NotificationCenter.default.removeObserver(obs)
        }
    }

    private func observeLifecycleNotifications() {
        lockObserver = DistributedNotificationCenter.default().addObserver(
            forName: Notification.Name("com.apple.screenIsLocked"),
            object: nil,
            queue: .main
        ) { [weak self] _ in
            self?.clear()
        }
        terminateObserver = NotificationCenter.default.addObserver(
            forName: NSApplication.willTerminateNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            self?.clear()
        }
    }

    var isScreenRecordingAvailable: Bool {
        let granted = Self.preflightScreenRecording()
        stateLock.lock()
        let lost = lastPermissionGranted && !granted
        lastPermissionGranted = granted
        stateLock.unlock()
        if lost {
            clear()
        }
        return granted
    }

    @discardableResult
    func requestScreenRecordingAccess() -> Bool {
        guard #available(macOS 14.0, *) else { return false }
        return CGRequestScreenCaptureAccess()
    }

    func openScreenRecordingSettings() {
        if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture") {
            NSWorkspace.shared.open(url)
        }
    }

    func clear() {
        stateLock.lock()
        activeGeneration &+= 1
        if activeGeneration == 0 { activeGeneration = 1 }
        inFlight.removeAll()
        failedWindowStatuses.removeAll()
        stateLock.unlock()
        cache.clear()
        notifyInvalidatedOnMain()
    }

    func failureStatus(forWindowId windowId: String) -> String? {
        stateLock.lock()
        defer { stateLock.unlock() }
        return failedWindowStatuses[windowId]
    }

    private func notifyInvalidatedOnMain() {
        guard let cb = onInvalidated else { return }
        if Thread.isMainThread {
            cb()
        } else {
            DispatchQueue.main.async {
                cb()
            }
        }
    }

    func beginSessionGeneration() -> UInt64 {
        stateLock.lock()
        defer { stateLock.unlock() }
        activeGeneration &+= 1
        if activeGeneration == 0 { activeGeneration = 1 }
        inFlight.removeAll()
        cache.advanceGeneration(to: activeGeneration)
        return activeGeneration
    }

    func cachedPreview(forKey key: String) -> NSImage? {
        guard isScreenRecordingAvailable else {
            cache.clear()
            return nil
        }
        return cache.image(forKey: key)
    }

    func appIcon(for window: CoreWindowInfo) -> NSImage {
        if let pid = window.pid,
           let app = NSRunningApplication(processIdentifier: pid_t(pid)),
           let icon = app.icon
        {
            return icon
        }
        if let bundleId = window.appId,
           !bundleId.isEmpty,
           let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundleId)
        {
            return NSWorkspace.shared.icon(forFile: url.path)
        }
        return NSWorkspace.shared.icon(for: .applicationBundle)
    }

    /// Asynchronously capture thumbnails for the given windows without blocking Tab cycling.
    func requestPreviews(
        for windows: [CoreWindowInfo],
        cgWindowIDs: [String: CGWindowID],
        generation: UInt64,
        onUpdate: @escaping (_ windowId: String, _ image: NSImage) -> Void
    ) {
        guard isScreenRecordingAvailable else {
            cache.clear()
            return
        }
        guard #available(macOS 14.0, *) else {
            return
        }
        let targets: [(windowId: String, cgId: CGWindowID)] = windows.compactMap { win in
            guard let cgId = cgWindowIDs[win.id] else { return nil }
            let key = InFlightKey(generation: generation, windowId: win.id)
            stateLock.lock()
            let alreadyInFlight = inFlight.contains(key)
            if !alreadyInFlight {
                inFlight.insert(key)
            }
            stateLock.unlock()
            return alreadyInFlight ? nil : (win.id, cgId)
        }
        guard !targets.isEmpty else { return }

        queue.async { [weak self] in
            guard let self = self else { return }
            guard self.isGenerationCurrent(generation) else {
                self.finishInFlight(targets.map(\.windowId), generation: generation)
                return
            }
            Task { [weak self] in
                guard let self = self else { return }
                await self.captureBatchMacOS14(
                    targets: targets,
                    generation: generation,
                    onUpdate: onUpdate
                )
            }
        }
    }

    private func isGenerationCurrent(_ generation: UInt64) -> Bool {
        stateLock.lock()
        defer { stateLock.unlock() }
        return activeGeneration == generation
    }

    private func recordFailure(_ status: String, forWindowId windowId: String) {
        stateLock.lock()
        failedWindowStatuses[windowId] = status
        stateLock.unlock()
    }

    private func clearFailure(forWindowId windowId: String) {
        stateLock.lock()
        failedWindowStatuses.removeValue(forKey: windowId)
        stateLock.unlock()
    }

    private func finishInFlight(_ keys: [String], generation: UInt64) {
        stateLock.lock()
        for windowId in keys {
            inFlight.remove(InFlightKey(generation: generation, windowId: windowId))
        }
        stateLock.unlock()
    }

    @available(macOS 14.0, *)
    private func captureBatchMacOS14(
        targets: [(windowId: String, cgId: CGWindowID)],
        generation: UInt64,
        onUpdate: @escaping (_ windowId: String, _ image: NSImage) -> Void
    ) async {
        defer { finishInFlight(targets.map(\.windowId), generation: generation) }
        guard isGenerationCurrent(generation), isScreenRecordingAvailable else { return }
        guard let content = try? await SCShareableContent.excludingDesktopWindows(true, onScreenWindowsOnly: false) else {
            return
        }
        let byId = Dictionary(uniqueKeysWithValues: content.windows.map { ($0.windowID, $0) })

        for target in targets {
            guard isGenerationCurrent(generation), isScreenRecordingAvailable else { return }
            guard let scWindow = byId[target.cgId] else {
                recordFailure("Window unavailable in ScreenCaptureKit inventory.", forWindowId: target.windowId)
                continue
            }
            guard scWindow.frame.width > 0 && scWindow.frame.height > 0 else {
                recordFailure("Window has zero capturable bounds.", forWindowId: target.windowId)
                continue
            }

            semaphore.wait()
            defer { semaphore.signal() }

            guard isGenerationCurrent(generation), isScreenRecordingAvailable else { return }
            let filter = SCContentFilter(desktopIndependentWindow: scWindow)
            let config = SCStreamConfiguration()
            let maxDim: CGFloat = 480
            let scale = min(1.0, maxDim / max(scWindow.frame.width, scWindow.frame.height))
            config.width = max(1, Int((scWindow.frame.width * scale).rounded()))
            config.height = max(1, Int((scWindow.frame.height * scale).rounded()))
            config.showsCursor = false
            config.capturesAudio = false

            guard let cgImage = try? await SCScreenshotManager.captureImage(
                contentFilter: filter,
                configuration: config
            ) else {
                recordFailure("Capture failed; will retry on next refresh.", forWindowId: target.windowId)
                continue
            }
            clearFailure(forWindowId: target.windowId)
            guard isGenerationCurrent(generation), isScreenRecordingAvailable else { return }
            let image = NSImage(
                cgImage: cgImage,
                size: NSSize(width: cgImage.width, height: cgImage.height)
            )
            cache.store(image, forKey: target.windowId, generation: generation)
            let winId = target.windowId
            DispatchQueue.main.async { [weak self] in
                guard let self = self,
                      self.isGenerationCurrent(generation),
                      self.isScreenRecordingAvailable
                else {
                    return
                }
                onUpdate(winId, image)
            }
        }
    }
}
