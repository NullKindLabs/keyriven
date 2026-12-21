import Foundation

/// Native file-candidate provider used by the palette. Cancellation must make
/// late completions harmless.
protocol FileSearching: AnyObject {
    func search(_ text: String, completion: @escaping ([String]) -> Void)
    func cancel()
}

/// Native Spotlight-backed filename search via NSMetadataQuery. Queries are
/// bounded in time and candidate count; changing or hiding cancels the active
/// query immediately. Ranking still happens in the shared Rust core.
///
/// Apple's NSMetadataQuery contract is important here: stop the query (and
/// disable updates) *before* touching results, and read individual items with
/// `resultCount` / `result(at:)` instead of traversing the binding-oriented
/// `results` array while the query may still be mutating it.
final class SpotlightSearch: FileSearching {
    private var query: NSMetadataQuery?
    private var observers: [NSObjectProtocol] = []
    private var timeoutWorkItem: DispatchWorkItem?
    private var completion: (([String]) -> Void)?
    private var generation = 0
    private var finished = true

    private let timeout: TimeInterval
    private let maxCandidates: Int
    private let searchScopes: [Any]

    init(
        timeout: TimeInterval = 0.65,
        maxCandidates: Int = 200,
        searchScopes: [Any] = [NSMetadataQueryUserHomeScope]
    ) {
        self.timeout = timeout
        self.maxCandidates = max(1, maxCandidates)
        self.searchScopes = searchScopes
    }

    deinit {
        cancel()
    }

    static func terms(from text: String) -> [String] {
        text
            .split(whereSeparator: { $0.isWhitespace })
            .map(String.init)
            .filter { !$0.isEmpty }
    }

    static func predicate(for terms: [String]) -> NSPredicate? {
        guard !terms.isEmpty else { return nil }
        let predicates = terms.map { term in
            NSPredicate(format: "%K CONTAINS[cd] %@", NSMetadataItemFSNameKey, term)
        }
        // NSMetadataQuery raises NSInvalidArgumentException for an AND compound
        // predicate with only one subpredicate, which is every ordinary
        // single-word filename query. Return the leaf predicate directly.
        if predicates.count == 1 {
            return predicates[0]
        }
        return NSCompoundPredicate(andPredicateWithSubpredicates: predicates)
    }

    func search(_ text: String, completion: @escaping ([String]) -> Void) {
        cancel()
        let activeGeneration = generation
        guard let predicate = Self.predicate(for: Self.terms(from: text)) else {
            completion([])
            return
        }
        finished = false
        self.completion = completion
        let metadataQuery = NSMetadataQuery()
        metadataQuery.searchScopes = searchScopes
        metadataQuery.predicate = predicate
        metadataQuery.valueListAttributes = [
            NSMetadataItemFSNameKey,
            NSMetadataItemPathKey,
        ]
        metadataQuery.notificationBatchingInterval = 0.05
        metadataQuery.operationQueue = .main

        let center = NotificationCenter.default
        let finishObserver = center.addObserver(
            forName: .NSMetadataQueryDidFinishGathering,
            object: metadataQuery,
            queue: .main
        ) { [weak self] _ in
            self?.finish(generation: activeGeneration)
        }
        let updateObserver = center.addObserver(
            forName: .NSMetadataQueryDidUpdate,
            object: metadataQuery,
            queue: .main
        ) { [weak self] _ in
            self?.handleUpdate(generation: activeGeneration, query: metadataQuery)
        }
        observers = [finishObserver, updateObserver]
        query = metadataQuery

        let work = DispatchWorkItem { [weak self] in
            self?.finish(generation: activeGeneration)
        }
        timeoutWorkItem = work
        DispatchQueue.main.asyncAfter(deadline: .now() + timeout, execute: work)
        if !metadataQuery.start() {
            finish(generation: activeGeneration)
        }
    }

    /// Stop the active query and discard any pending completion.
    func cancel() {
        generation &+= 1
        completion = nil
        finished = true
        if let metadataQuery = query {
            stop(metadataQuery)
        } else {
            timeoutWorkItem?.cancel()
            timeoutWorkItem = nil
        }
    }

    private func handleUpdate(generation activeGeneration: Int, query metadataQuery: NSMetadataQuery) {
        guard activeGeneration == generation, !finished, metadataQuery === query else { return }
        // Stop early once a full batch is available instead of letting
        // Spotlight gather every match for a very broad two-letter query.
        if metadataQuery.resultCount >= maxCandidates {
            finish(generation: activeGeneration)
        }
    }

    private func finish(generation activeGeneration: Int) {
        guard activeGeneration == generation, !finished, let metadataQuery = query else {
            return
        }
        finished = true
        stop(metadataQuery)
        let count = min(metadataQuery.resultCount, maxCandidates)
        var paths: [String] = []
        var seen = Set<String>()
        if count > 0 {
            for index in 0..<count {
                guard let item = metadataQuery.result(at: index) as? NSMetadataItem,
                      let path = item.value(forAttribute: NSMetadataItemPathKey) as? String,
                      Self.isVisibleCandidate(path),
                      seen.insert(path).inserted
                else {
                    continue
                }
                paths.append(path)
            }
        }
        paths.sort()
        let callback = completion
        completion = nil
        callback?(paths)
    }

    private func stop(_ metadataQuery: NSMetadataQuery) {
        metadataQuery.disableUpdates()
        metadataQuery.stop()
        for observer in observers {
            NotificationCenter.default.removeObserver(observer)
        }
        observers.removeAll()
        timeoutWorkItem?.cancel()
        timeoutWorkItem = nil
        if query === metadataQuery {
            query = nil
        }
        finished = true
    }

    static func isVisibleCandidate(_ path: String) -> Bool {
        guard path.hasPrefix("/") else { return false }
        let components = path.split(separator: "/", omittingEmptySubsequences: true).map(String.init)
        guard !components.isEmpty else { return false }
        for component in components {
            if component.hasPrefix(".") { return false }
            if component == "Library" || component == "node_modules" || component == "Caches" {
                return false
            }
        }
        if path.lowercased().hasSuffix(".app") { return false }
        return true
    }
}
