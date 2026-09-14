// Post real key presses (down+up) via CGEvent to the HID tap, for live
// input checks of the windowed macOS build. The game window must be the
// key window (frontmost — probe-input.sh shows when it is).
// Needs Accessibility permission for the app running it: without AX trust
// macOS silently drops every posted event (verified 2026-09-14 — same for
// `postToPid`), so a silent run means the permission is missing, not that
// delivery failed.
//
//   xcrun swiftc -O out/mm2/probe-key.swift -o /tmp/probe-key
//   /tmp/probe-key 125 126 36        # down arrow, up arrow, return
import Foundation
import CoreGraphics
let a = CommandLine.arguments
guard a.count >= 2 else { print("usage: probe-key <keycode>..."); exit(2) }
for s in a.dropFirst() {
    guard let code = UInt16(s) else { print("bad keycode \(s)"); continue }
    for down in [true, false] {
        guard let e = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: down) else {
            print("event failed"); exit(1)
        }
        e.post(tap: .cghidEventTap)
        usleep(80000)
    }
    print("pressed keycode \(code)")
}
