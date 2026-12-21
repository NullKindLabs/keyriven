import Foundation
import XCTest
@testable import KeyrivenApp

final class SpotlightSearchTests: XCTestCase {
    func testVisibleCandidateFiltering() {
        XCTAssertTrue(SpotlightSearch.isVisibleCandidate("/Users/demo/Documents/report.pdf"))
        XCTAssertFalse(SpotlightSearch.isVisibleCandidate("relative/report.pdf"))
        XCTAssertFalse(SpotlightSearch.isVisibleCandidate("/Users/demo/Library/report.pdf"))
        XCTAssertFalse(SpotlightSearch.isVisibleCandidate("/Users/demo/Documents/node_modules/report.pdf"))
        XCTAssertFalse(SpotlightSearch.isVisibleCandidate("/Users/demo/Library/Caches/report.pdf"))
        XCTAssertFalse(SpotlightSearch.isVisibleCandidate("/Users/demo/.hidden/report.pdf"))
        XCTAssertFalse(SpotlightSearch.isVisibleCandidate("/Applications/Calculator.app"))
    }

    func testPredicateIsParameterizedAndUsesSubstringContains() throws {
        XCTAssertNil(SpotlightSearch.predicate(for: []))
        XCTAssertNil(SpotlightSearch.predicate(for: SpotlightSearch.terms(from: "   ")))
        XCTAssertEqual(SpotlightSearch.terms(from: "  q4   report "), ["q4", "report"])

        let predicate = try XCTUnwrap(SpotlightSearch.predicate(for: ["report"]))
        XCTAssertFalse(predicate is NSCompoundPredicate, "single-term queries must not be one-child AND compounds")
        XCTAssertTrue(predicate.evaluate(with: ["kMDItemFSName": "Quarterly-Report.pdf"]))
        XCTAssertFalse(predicate.evaluate(with: ["kMDItemFSName": "budget.pdf"]))

        let multi = try XCTUnwrap(SpotlightSearch.predicate(for: ["q4", "report"]))
        XCTAssertTrue(multi is NSCompoundPredicate)
        XCTAssertTrue(multi.evaluate(with: ["kMDItemFSName": "Report-Q4.pdf"]))
        XCTAssertFalse(multi.evaluate(with: ["kMDItemFSName": "Report-2024.pdf"]))

        // Quotes, percent signs and predicate syntax characters from user input
        // must be treated as literal values, not format/query syntax.
        let tricky = try XCTUnwrap(SpotlightSearch.predicate(for: ["100% \"quoted\" (draft)"]))
        XCTAssertTrue(tricky.evaluate(with: ["kMDItemFSName": "doc-100% \"quoted\" (draft).txt"]))
    }

    func testRealMetadataQueryCompletesOnce() {
        XCTAssertTrue(Thread.isMainThread)
        let search = SpotlightSearch(timeout: 0.15)
        var completions: [[String]] = []
        let finished = expectation(description: "metadata query timeout/finish")
        search.search("keyriven-no-such-file-\(UUID().uuidString)") { paths in
            completions.append(paths)
            finished.fulfill()
        }
        wait(for: [finished], timeout: 3.0)
        RunLoop.main.run(until: Date().addingTimeInterval(0.2))
        XCTAssertEqual(completions.count, 1)
        XCTAssertTrue(completions[0].isEmpty)
        search.cancel()
    }

    func testRapidSearchReplacementAndCancelSuppressStaleCallbacks() {
        XCTAssertTrue(Thread.isMainThread)
        let search = SpotlightSearch(timeout: 0.05)
        let token = UUID().uuidString
        var callbacks: [String] = []

        for index in 0..<20 {
            search.search("keyriven-\(token)-\(index)") { _ in
                callbacks.append("\(index)")
            }
        }
        search.cancel()
        RunLoop.main.run(until: Date().addingTimeInterval(0.2))
        XCTAssertTrue(callbacks.isEmpty, "cancelling the latest query must suppress every callback")

        let latest = expectation(description: "latest query completes")
        search.search("keyriven-latest-\(token)") { _ in
            callbacks.append("latest")
            latest.fulfill()
        }
        wait(for: [latest], timeout: 3.0)
        RunLoop.main.run(until: Date().addingTimeInterval(0.2))
        XCTAssertEqual(callbacks, ["latest"])
    }

    func testDeinitCancelsActiveQuery() {
        XCTAssertTrue(Thread.isMainThread)
        var search: SpotlightSearch? = SpotlightSearch(timeout: 0.05)
        var called = false
        search?.search("keyriven-deinit-\(UUID().uuidString)") { _ in
            called = true
        }
        search = nil
        RunLoop.main.run(until: Date().addingTimeInterval(0.15))
        XCTAssertFalse(called)
    }
}
