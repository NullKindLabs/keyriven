import AppKit
import Foundation

/// Bounded, memory-only LRU cache for per-window thumbnail previews.
/// Never writes to disk, never logs titles/images, and rejects stale generations.
final class WindowPreviewCache {
    struct Entry {
        let image: NSImage
        let byteCost: Int
        let generation: UInt64
        var lastAccessTick: UInt64
    }

    private let lock = NSLock()
    private var entries: [String: Entry] = [:]
    private var accessTick: UInt64 = 0
    private var currentGeneration: UInt64 = 0
    private(set) var currentBytes: Int = 0
    private(set) var maxBytes: Int

    init(maxBytes: Int = 64 * 1024 * 1024) {
        self.maxBytes = max(1 * 1024 * 1024, maxBytes)
    }

    convenience init(maxMegabytes: Int) {
        let clamped = max(16, min(512, maxMegabytes))
        self.init(maxBytes: clamped * 1024 * 1024)
    }

    func setMaxMegabytes(_ mb: Int) {
        let clamped = max(16, min(512, mb))
        lock.lock()
        defer { lock.unlock() }
        maxBytes = clamped * 1024 * 1024
        evictIfNeededLocked()
    }

    var count: Int {
        lock.lock()
        defer { lock.unlock() }
        return entries.count
    }

    func advanceGeneration(to generation: UInt64) {
        lock.lock()
        defer { lock.unlock() }
        if generation > currentGeneration {
            currentGeneration = generation
        }
    }

    func store(_ image: NSImage, forKey key: String, generation: UInt64, byteCost: Int? = nil) {
        let cost = max(1, byteCost ?? Self.estimateByteCost(for: image))
        lock.lock()
        defer { lock.unlock() }

        // Reject stale generation writes atomically if cache was invalidated or a newer generation began.
        if generation < currentGeneration {
            return
        }
        if let existing = entries[key], generation < existing.generation {
            return
        }
        if cost > maxBytes {
            return
        }
        if generation > currentGeneration {
            currentGeneration = generation
        }
        if let existing = entries.removeValue(forKey: key) {
            currentBytes -= existing.byteCost
        }
        accessTick &+= 1
        entries[key] = Entry(
            image: image,
            byteCost: cost,
            generation: generation,
            lastAccessTick: accessTick
        )
        currentBytes += cost
        evictIfNeededLocked()
    }

    func image(forKey key: String, minimumGeneration: UInt64 = 0) -> NSImage? {
        lock.lock()
        defer { lock.unlock() }
        guard var entry = entries[key] else { return nil }
        guard entry.generation >= minimumGeneration else { return nil }
        accessTick &+= 1
        entry.lastAccessTick = accessTick
        entries[key] = entry
        return entry.image
    }

    func remove(forKey key: String) {
        lock.lock()
        defer { lock.unlock() }
        if let removed = entries.removeValue(forKey: key) {
            currentBytes -= removed.byteCost
        }
    }

    func clear() {
        lock.lock()
        defer { lock.unlock() }
        currentGeneration &+= 1
        if currentGeneration == 0 { currentGeneration = 1 }
        entries.removeAll()
        currentBytes = 0
    }

    private func evictIfNeededLocked() {
        while currentBytes > maxBytes, !entries.isEmpty {
            guard let oldestKey = entries.min(by: { $0.value.lastAccessTick < $1.value.lastAccessTick })?.key else {
                break
            }
            if let removed = entries.removeValue(forKey: oldestKey) {
                currentBytes -= removed.byteCost
            }
        }
    }

    static func estimateByteCost(for image: NSImage) -> Int {
        if let cg = image.cgImage(forProposedRect: nil, context: nil, hints: nil) {
            return max(1, cg.bytesPerRow * cg.height)
        }
        let w = max(1, Int(image.size.width.rounded()))
        let h = max(1, Int(image.size.height.rounded()))
        return w * h * 4
    }
}
