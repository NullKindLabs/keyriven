import AppKit
import ApplicationServices
import KeyrivenBridge

/// Metadata for one CGWindowList entry collected in a single snapshot pass.
struct CGWindowCandidate: Equatable {
    let windowId: CGWindowID
    let ownerPid: pid_t
    let frame: CoreRect
    let title: String
    let isOnScreen: Bool
    let orderIndex: Int
}

/// Pure metadata for one AX window before matching to a CGWindowID.
struct AXWindowDescriptor: Equatable {
    let localIndex: Int
    let pid: pid_t
    let frame: CoreRect
    let title: String
    let retainedWindowId: CGWindowID?
}

/// Result of 1-to-1 matching between AX windows and CGWindowIDs for a single PID.
/// Ambiguous matches explicitly return `nil` so two identical-size windows
/// (e.g. two VS Code windows) never collide or swap thumbnails.
struct WindowMatchResult: Equatable {
    let localIndex: Int
    let matchedWindowId: CGWindowID?
    let ambiguous: Bool
}

enum WindowCandidateMatcher {
    static func match(
        axWindows: [AXWindowDescriptor],
        cgCandidates: [CGWindowCandidate],
        tolerance: Int32 = 2
    ) -> [WindowMatchResult] {
        var remainingCG = cgCandidates
        var matched: [Int: (id: CGWindowID?, ambiguous: Bool)] = [:]

        // Pass 1: exact retained identity (only if still present for same PID).
        for ax in axWindows {
            guard let retained = ax.retainedWindowId,
                  let idx = remainingCG.firstIndex(where: { $0.ownerPid == ax.pid && $0.windowId == retained })
            else { continue }
            remainingCG.remove(at: idx)
            matched[ax.localIndex] = (retained, false)
        }

        // Pass 2: reciprocal 1-to-1 unique match on PID + frame + non-empty exact title.
        var titleProposals: [Int: [CGWindowID]] = [:]
        var titleCGClaimers: [CGWindowID: [Int]] = [:]
        for ax in axWindows where matched[ax.localIndex] == nil {
            let trimmedTitle = ax.title.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmedTitle.isEmpty else { continue }
            let hits = remainingCG.filter { cg in
                cg.ownerPid == ax.pid
                    && framesMatch(ax.frame, cg.frame, tolerance: tolerance)
                    && cg.title.trimmingCharacters(in: .whitespacesAndNewlines) == trimmedTitle
            }
            if !hits.isEmpty {
                titleProposals[ax.localIndex] = hits.map(\.windowId)
                for cg in hits {
                    titleCGClaimers[cg.windowId, default: []].append(ax.localIndex)
                }
            }
        }
        var contestedCGIDs = Set<CGWindowID>()
        for ax in axWindows where matched[ax.localIndex] == nil {
            guard let candidates = titleProposals[ax.localIndex] else { continue }
            if candidates.count == 1,
               let cgId = candidates.first,
               (titleCGClaimers[cgId]?.count ?? 0) == 1
            {
                remainingCG.removeAll { $0.windowId == cgId }
                matched[ax.localIndex] = (cgId, false)
            } else {
                for cgId in candidates {
                    contestedCGIDs.insert(cgId)
                }
                matched[ax.localIndex] = (nil, true)
            }
        }
        // Reserve contested CG IDs so weaker frame-only matching can never steal them.
        if !contestedCGIDs.isEmpty {
            remainingCG.removeAll { contestedCGIDs.contains($0.windowId) }
        }

        // Pass 3: reciprocal 1-to-1 unique match on PID + frame only (never guess on ties,
        // contention, or disagreeing non-empty titles).
        var frameProposals: [Int: [CGWindowID]] = [:]
        var frameCGClaimers: [CGWindowID: [Int]] = [:]
        for ax in axWindows where matched[ax.localIndex] == nil {
            guard ax.frame.width > 0 && ax.frame.height > 0 else {
                matched[ax.localIndex] = (nil, false)
                continue
            }
            let axTitle = ax.title.trimmingCharacters(in: .whitespacesAndNewlines)
            let hits = remainingCG.filter { cg in
                guard cg.ownerPid == ax.pid && framesMatch(ax.frame, cg.frame, tolerance: tolerance) else {
                    return false
                }
                let cgTitle = cg.title.trimmingCharacters(in: .whitespacesAndNewlines)
                if !axTitle.isEmpty && !cgTitle.isEmpty && axTitle != cgTitle {
                    return false
                }
                return true
            }
            if !hits.isEmpty {
                frameProposals[ax.localIndex] = hits.map(\.windowId)
                for cg in hits {
                    frameCGClaimers[cg.windowId, default: []].append(ax.localIndex)
                }
            }
        }
        for ax in axWindows where matched[ax.localIndex] == nil {
            guard let candidates = frameProposals[ax.localIndex] else {
                matched[ax.localIndex] = (nil, false)
                continue
            }
            if candidates.count == 1,
               let cgId = candidates.first,
               (frameCGClaimers[cgId]?.count ?? 0) == 1
            {
                remainingCG.removeAll { $0.windowId == cgId }
                matched[ax.localIndex] = (cgId, false)
            } else {
                matched[ax.localIndex] = (nil, true)
            }
        }

        return axWindows.map { ax in
            let entry = matched[ax.localIndex] ?? (nil, false)
            return WindowMatchResult(
                localIndex: ax.localIndex,
                matchedWindowId: entry.id,
                ambiguous: entry.ambiguous
            )
        }
    }

    static func framesMatch(_ a: CoreRect, _ b: CoreRect, tolerance: Int32) -> Bool {
        abs(a.x - b.x) <= tolerance
            && abs(a.y - b.y) <= tolerance
            && abs(a.width - b.width) <= tolerance
            && abs(a.height - b.height) <= tolerance
    }
}

/// Manages single-pass CGWindowList snapshots, retained AXUIElement identity,
/// 1-to-1 CGWindowID matching, and lightweight app-activation MRU observation.
final class MacWindowRegistry {
    private var axElements: [String: AXUIElement] = [:]
    private var cgWindowIDsByWindowKey: [String: CGWindowID] = [:]
    private var retainedIdentityByElement: [(element: AXUIElement, windowId: CGWindowID)] = []
    private var fallbackIDsByElement: [(element: AXUIElement, id: String)] = []
    private var nextFallbackID: UInt64 = 1
    private var workspaceObserver: NSObjectProtocol?

    var onAppActivated: ((pid_t) -> Void)?

    func startObservingAppActivation() {
        guard workspaceObserver == nil else { return }
        workspaceObserver = NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didActivateApplicationNotification,
            object: nil,
            queue: .main
        ) { [weak self] note in
            guard let app = note.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication else {
                return
            }
            self?.onAppActivated?(app.processIdentifier)
        }
    }

    func stopObservingAppActivation() {
        if let observer = workspaceObserver {
            NSWorkspace.shared.notificationCenter.removeObserver(observer)
            workspaceObserver = nil
        }
    }

    deinit {
        stopObservingAppActivation()
    }

    func element(forWindowId id: String) -> AXUIElement? {
        axElements[id]
    }

    func cgWindowID(forWindowId id: String) -> CGWindowID? {
        cgWindowIDsByWindowKey[id]
    }

    func clear() {
        axElements.removeAll()
        cgWindowIDsByWindowKey.removeAll()
        retainedIdentityByElement.removeAll()
        fallbackIDsByElement.removeAll()
    }

    /// Allocate or reuse a session-scoped stable ID for an unmatched AXUIElement
    /// using CFEqual identity lookup so reordering or closing sibling windows never
    /// changes a surviving window's ID.
    func fallbackWindowId(for element: AXUIElement) -> String {
        if let existing = fallbackIDsByElement.first(where: { CFEqual($0.element, element) }) {
            return existing.id
        }
        let id = "ax:\(nextFallbackID)"
        nextFallbackID &+= 1
        if nextFallbackID == 0 { nextFallbackID = 1 }
        fallbackIDsByElement.append((element: element, id: id))
        return id
    }

    /// Perform a single `CGWindowListCopyWindowInfo` inventory pass and group candidates by PID.
    func fetchCGCandidates() -> (byPid: [pid_t: [CGWindowCandidate]], onScreenPidOrder: [pid_t]) {
        guard let list = CGWindowListCopyWindowInfo([.optionAll, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] else {
            return ([:], [])
        }
        var byPid: [pid_t: [CGWindowCandidate]] = [:]
        var onScreenPidOrder: [pid_t] = []
        var seenOnScreen = Set<pid_t>()

        for (orderIndex, info) in list.enumerated() {
            guard let layer = info[kCGWindowLayer as String] as? Int, layer == 0,
                  let pidNum = info[kCGWindowOwnerPID as String] as? NSNumber,
                  let num = info[kCGWindowNumber as String] as? NSNumber,
                  let bounds = info[kCGWindowBounds as String] as? [String: Any],
                  let x = bounds["X"] as? NSNumber,
                  let y = bounds["Y"] as? NSNumber,
                  let w = bounds["Width"] as? NSNumber,
                  let h = bounds["Height"] as? NSNumber
            else { continue }

            let pid = pid_t(pidNum.int32Value)
            let isOnScreen = (info[kCGWindowIsOnscreen as String] as? NSNumber)?.boolValue ?? false
            let title = (info[kCGWindowName as String] as? String) ?? ""
            let frame = CoreRect(
                x: Int32(x.doubleValue.rounded()),
                y: Int32(y.doubleValue.rounded()),
                width: Int32(max(0, w.doubleValue).rounded()),
                height: Int32(max(0, h.doubleValue).rounded())
            )
            let candidate = CGWindowCandidate(
                windowId: num.uint32Value,
                ownerPid: pid,
                frame: frame,
                title: title,
                isOnScreen: isOnScreen,
                orderIndex: orderIndex
            )
            byPid[pid, default: []].append(candidate)
            if isOnScreen && seenOnScreen.insert(pid).inserted {
                onScreenPidOrder.append(pid)
            }
        }
        return (byPid, onScreenPidOrder)
    }

    func update(
        axElements nextElements: [String: AXUIElement],
        cgWindowIDs nextCGIDs: [String: CGWindowID],
        retained nextRetained: [(element: AXUIElement, windowId: CGWindowID)]
    ) {
        axElements = nextElements
        cgWindowIDsByWindowKey = nextCGIDs
        retainedIdentityByElement = nextRetained
        // Prune dead fallback AXUIElement references not present in the latest snapshot.
        let liveValues = Array(nextElements.values)
        fallbackIDsByElement.removeAll { entry in
            !liveValues.contains { CFEqual($0, entry.element) }
        }
    }

    func retainedWindowId(for element: AXUIElement) -> CGWindowID? {
        retainedIdentityByElement.first { CFEqual($0.element, element) }?.windowId
    }

    /// Resolve the exact currently focused window ID for `pid` via
    /// `kAXFocusedWindowAttribute` and `CFEqual`. Returns `nil` when the exact
    /// window cannot be determined so per-window MRU is never corrupted.
    func focusedWindowId(forPid pid: pid_t) -> String? {
        let appElement = AXUIElementCreateApplication(pid)
        var focusedRef: CFTypeRef?
        let status = AXUIElementCopyAttributeValue(
            appElement,
            kAXFocusedWindowAttribute as CFString,
            &focusedRef
        )
        guard status == .success, let focused = focusedRef else {
            return nil
        }
        guard CFGetTypeID(focused) == AXUIElementGetTypeID() else {
            return nil
        }
        let focusedElement = unsafeBitCast(focused, to: AXUIElement.self)
        for (id, el) in axElements where CFEqual(el, focusedElement) {
            return id
        }
        return nil
    }
}
