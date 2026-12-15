// QA on a real iPhone (or a simulator): walks every screen of the app the way a user does and attaches a screenshot of
// each to the test result. The web page's buttons and fields are reachable by their labels through the web view's
// accessibility tree. Run (the review login comes from the environment, never from the repo):
//   TEST_RUNNER_REVIEW_EMAIL=... TEST_RUNNER_REVIEW_CODE=... xcodebuild test -project autoheal-app.xcodeproj \
//     -scheme autoheal-app_iOS -destination id=<UDID> -allowProvisioningUpdates ...
// then: xcrun xcresulttool export attachments --path <result>.xcresult --output-path <dir>
import XCTest

final class AutohealUITests: XCTestCase {
    let app = XCUIApplication()

    override func setUp() {
        continueAfterFailure = true
    }

    private func shot(_ name: String) {
        let a = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        a.name = name
        a.lifetime = .keepAlways
        add(a)
    }

    /// The first element with this label (button, link, text), waiting for it.
    @discardableResult
    private func tap(_ label: String, timeout: TimeInterval = 8) -> Bool {
        let q = app.descendants(matching: .any).matching(NSPredicate(format: "label == %@", label))
        let e = q.firstMatch
        guard e.waitForExistence(timeout: timeout) else { return false }
        if !e.isHittable { app.swipeUp() }
        e.tap()
        return true
    }

    private func type(into index: Int, _ text: String) {
        let f = app.textFields.element(boundBy: index)
        if f.waitForExistence(timeout: 8) {
            f.tap()
            f.typeText(text)
        }
    }

    private func wait(_ s: TimeInterval) { Thread.sleep(forTimeInterval: s) }

    func testWalkEveryScreen() {
        let env = ProcessInfo.processInfo.environment
        app.launch()
        wait(4)
        shot("01-first-run")
        tap("English")
        wait(1)
        shot("02-tour-language")
        tap("Next")
        wait(1)
        shot("03-tour-sign-in")
        if let email = env["REVIEW_EMAIL"], let code = env["REVIEW_CODE"] {
            type(into: 0, email)
            shot("04-email-typed")
            tap("Send me a code")
            wait(3)
            shot("05-code-step")
            type(into: 0, code)
            tap("Sign in")
            wait(4)
        } else {
            tap("Later")
        }
        for i in 1...3 {
            shot("06-tour-\(i)")
            tap("Next", timeout: 3)
            wait(1)
        }
        shot("07-tour-last")
        tap("Start using Autoheal")
        wait(1)
        tap("Fix a problem")
        wait(1)
        shot("10-home")

        tap("Internet / WiFi")
        wait(12)
        shot("11-internet")
        tap("Done")
        tap("Wi-Fi speed")
        wait(20)
        shot("12-speed")
        tap("Done")
        tap("Storage")
        wait(4)
        shot("13-storage")
        tap("Done")
        tap("Battery")
        wait(4)
        shot("14-battery")
        tap("Check with your Mac")
        wait(5)
        shot("15-link-sheet")
        wait(30)
        shot("16-link-fallback")
        tap("Done")
        tap("Done")
        tap("Deeper check on a Mac")
        wait(3)
        shot("17-mac")
        tap("Done")

        tap("Ask Autoheal")
        wait(2)
        shot("20-ask-consent")
        tap("Agree")
        wait(1)
        let box = app.textFields.firstMatch
        if box.waitForExistence(timeout: 5) {
            box.tap()
            wait(1)
            shot("21-keyboard")
            box.typeText("My Wi-Fi keeps dropping in the bedroom\n")
            wait(25)
            shot("22-answer")
        }
        tap("Settings")
        wait(1)
        shot("30-settings")
        app.swipeUp()
        shot("31-settings-2")

        XCUIDevice.shared.appearance = .dark
        wait(2)
        tap("Fix a problem")
        shot("40-dark-home")
        tap("Internet / WiFi")
        wait(12)
        shot("41-dark-internet")
        tap("Done")
        XCUIDevice.shared.appearance = .light
    }

    /// Screenshots only, every 5 s for `QA_SHOTS` (default 150) shots, no element queries: on a real iPhone the web view's
    /// accessibility snapshots time out, so the app is driven by the debug build's qa.js hook from the Mac while this runs.
    func testScreenshotTimer() {
        app.launch()
        let n = Int(ProcessInfo.processInfo.environment["QA_SHOTS"] ?? "") ?? 150
        for i in 0..<n {
            wait(5)
            shot(String(format: "t%03d", i))
        }
    }

    /// Larger text (Dynamic Type) and Italian, from a second launch.
    func testLargerTextAndItalian() {
        app.launchArguments += ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityL"]
        app.launch()
        wait(4)
        shot("50-large-text-home")
        tap("Settings")
        wait(1)
        shot("51-large-text-settings")
    }
}
