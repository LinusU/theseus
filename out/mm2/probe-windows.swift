// List the on-screen windows owned by a PID via CGWindowListCopyWindowInfo.
// Unlike the System Events window queries in probe-input.sh this needs no
// Accessibility permission, so it still reports bounds/layer when AX is
// absent (window titles may come back empty without it).
//
//   xcrun swiftc -O out/mm2/probe-windows.swift -o /tmp/probe-windows
//   /tmp/probe-windows <pid>
import Foundation
import CoreGraphics

let a = CommandLine.arguments
guard a.count == 2, let pid = pid_t(a[1]) else { print("usage: probe-windows <pid>"); exit(2) }
let opts: CGWindowListOption = [.optionOnScreenOnly, .excludeDesktopElements]
guard let list = CGWindowListCopyWindowInfo(opts, kCGNullWindowID) as? [[String: Any]] else {
    exit(1)
}
var out: [String] = []
for w in list {
    guard let owner = w[kCGWindowOwnerPID as String] as? NSNumber, owner.int32Value == pid else {
        continue
    }
    let id = w[kCGWindowNumber as String] as? Int ?? 0
    let name = w[kCGWindowName as String] as? String ?? ""
    let b = w[kCGWindowBounds as String] as? [String: Any] ?? [:]
    let x = b["X"] as? Double ?? 0
    let y = b["Y"] as? Double ?? 0
    let wd = b["Width"] as? Double ?? 0
    let h = b["Height"] as? Double ?? 0
    let layer = w[kCGWindowLayer as String] as? Int ?? 0
    // The id feeds `screencapture -l<id>`, which captures the window's own
    // composited pixels even while another window or dialog covers it.
    out.append("\"\(name)\" @\(Int(x)),\(Int(y)) \(Int(wd))x\(Int(h)) L\(layer) #\(id)")
}
print(out.isEmpty ? "no-window" : out.joined(separator: "; "))
