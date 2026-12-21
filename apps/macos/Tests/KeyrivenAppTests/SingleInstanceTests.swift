import Foundation
import XCTest
@testable import KeyrivenApp

final class SingleInstanceTests: XCTestCase {
    private func temporaryDirectory() throws -> URL {
        let directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("keyriven-single-instance-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        return directory
    }

    func testSecondInstanceIsRejectedUntilFirstReleasesLock() throws {
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }

        let first = SingleInstance(directory: directory)
        let second = SingleInstance(directory: directory)

        XCTAssertTrue(first.acquire())
        XCTAssertFalse(SingleInstance.waitForReadyState(in: directory, timeout: 0.03))
        XCTAssertFalse(second.acquire())

        first.markReady()
        XCTAssertTrue(SingleInstance.waitForReadyState(in: directory, timeout: 0.5))

        first.release()
        XCTAssertTrue(second.acquire())
        XCTAssertFalse(SingleInstance.waitForReadyState(in: directory, timeout: 0.03))
        second.markReady()
        XCTAssertTrue(SingleInstance.waitForReadyState(in: directory, timeout: 0.5))
        second.release()
    }

    func testLockingProblemsFailOpen() throws {
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let blocker = directory.appendingPathComponent("not-a-directory")
        try Data("x".utf8).write(to: blocker)

        let instance = SingleInstance(directory: blocker)
        XCTAssertTrue(instance.acquire(), "lock failures must not prevent startup")
        instance.release()
    }
}
