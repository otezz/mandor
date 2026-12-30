import XCTest

/// Does what the lines of the file `STEPS` say, to the app `APP` that already runs. See `touch.sh`.
final class Touch: XCTestCase {
    private var app: XCUIApplication!

    @MainActor
    func testSteps() throws {
        continueAfterFailure = false
        let env = ProcessInfo.processInfo.environment
        app = XCUIApplication(bundleIdentifier: try XCTUnwrap(env["APP"]))
        app.activate()
        let steps = try String(contentsOfFile: try XCTUnwrap(env["STEPS"]), encoding: .utf8)
        for line in steps.split(separator: "\n") where !line.hasPrefix("#") {
            let started = Date()
            try step(String(line))
            let took = String(format: "%.2f", -started.timeIntervalSinceNow)
            print("STEP \(line) (\(took) s, from \(String(format: "%.2f", started.timeIntervalSince1970)))")
        }
    }

    /// By its key, or by the words on it.
    @MainActor
    private func find(_ name: String) -> XCUIElement {
        let either = NSPredicate(format: "identifier == %@ OR label == %@", name, name)
        return app.descendants(matching: .any).matching(either).firstMatch
    }

    @MainActor
    private func there(_ name: String, within seconds: Double = 5) -> XCUIElement {
        let found = find(name)
        if !found.waitForExistence(timeout: seconds) {
            print(app.debugDescription)
            XCTFail("there is no \(name)")
        }
        return found
    }

    /// A press in the middle, whatever the element says about being pressed.
    @MainActor
    private func middle(_ name: String) -> XCUICoordinate {
        there(name).coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
    }

    @MainActor
    private func step(_ line: String) throws {
        let parts = line.split(separator: " ", maxSplits: 1).map(String.init)
        let rest = parts.count > 1 ? parts[1] : ""
        switch parts[0] {
        case "tap": middle(rest).tap()
        case "answer":
            let button = XCUIApplication(bundleIdentifier: "com.apple.springboard").buttons[rest].firstMatch
            XCTAssertTrue(button.waitForExistence(timeout: 5), "the phone asks nothing with \(rest)")
            button.tap()
        case "hold": middle(rest).press(forDuration: 0.8)
        case "at":
            let xy = rest.split(separator: " ").compactMap { Double($0) }
            app.coordinate(withNormalizedOffset: .zero)
                .withOffset(CGVector(dx: xy[0], dy: xy[1])).tap()
        case "hold-at":
            let xy = rest.split(separator: " ").compactMap { Double($0) }
            app.coordinate(withNormalizedOffset: .zero)
                .withOffset(CGVector(dx: xy[0], dy: xy[1])).press(forDuration: 0.8)
        case "type": app.typeText(rest)
        case "type-file": app.typeText(try String(contentsOfFile: rest, encoding: .utf8))
        case "up": app.swipeUp(velocity: .fast)
        case "down": app.swipeDown(velocity: .fast)
        case "back":
            let edge = app.coordinate(withNormalizedOffset: CGVector(dx: 0.0, dy: 0.5))
            edge.press(forDuration: 0.05, thenDragTo: app.coordinate(withNormalizedOffset: CGVector(dx: 0.8, dy: 0.5)))
        case "drag", "hold-drag":
            let xy = rest.split(separator: " ").compactMap { Double($0) }
            let point = { (x: Double, y: Double) in
                self.app.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: x, dy: y))
            }
            if parts[0] == "drag" {
                point(xy[0], xy[1]).press(forDuration: 0.05, thenDragTo: point(xy[2], xy[3]))
            } else {
                point(xy[0], xy[1]).press(
                    forDuration: 0.8, thenDragTo: point(xy[2], xy[3]), withVelocity: .slow,
                    thenHoldForDuration: 0.5)
            }
        case "wait": _ = there(rest, within: 15)
        case "gone":
            XCTAssertTrue(find(rest).waitForNonExistence(timeout: 15), "\(rest) is still there")
        case "sleep": Thread.sleep(forTimeInterval: Double(rest) ?? 1)
        case "home": XCUIDevice.shared.press(.home)
        case "open": app.activate()
        case "app":
            app = XCUIApplication(bundleIdentifier: rest)
            app.activate()
        case "shot":
            try XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(fileURLWithPath: rest))
        case "tree": print(app.debugDescription)
        default: XCTFail("no such step: \(line)")
        }
    }
}
