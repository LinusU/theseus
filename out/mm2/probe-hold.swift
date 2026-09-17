// Hold real key presses (keyDown ... delay ... keyUp) via CGEvent to the
// HID tap, for live driving checks of the windowed macOS build. The game
// window must be the key window (frontmost — probe-input.sh shows when it
// is). A tap can't drive: the game polls held key state each frame.
// Needs Accessibility permission for the app running it (same as
// probe-key.swift) — without AX trust every post is silently dropped.
//
//   xcrun swiftc -O out/mm2/probe-hold.swift -o /tmp/probe-hold
//   /tmp/probe-hold 126@8000        # hold up arrow 8 s
//   /tmp/probe-hold 123@3000 126@8000  # left 3 s, then up 8 s
import Foundation
import CoreGraphics
let a = CommandLine.arguments
guard a.count >= 2 else { print("usage: probe-hold <keycode>@<ms>..."); exit(2) }
func post(_ code: UInt16, _ down: Bool) {
    guard let e = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: down) else {
        print("event failed"); exit(1)
    }
    e.post(tap: .cghidEventTap)
}
for s in a.dropFirst() {
    let kv = s.split(separator: "@")
    guard let code = UInt16(kv[0]) else { print("bad keycode \(s)"); continue }
    let ms = kv.count > 1 ? UInt32(kv[1]) ?? 1000 : 1000
    post(code, true)
    usleep(ms * 1000)
    post(code, false)
    print("held keycode \(code) for \(ms)ms")
}
