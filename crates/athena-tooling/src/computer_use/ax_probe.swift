// Read-only Apple Silicon acceptance helper. Build with the macOS SDK (see checklist).
import AppKit
import ApplicationServices
import CryptoKit
import ScreenCaptureKit

private enum ProbeError: Error { case unavailable }
private typealias Record = [String: Any]

private func attribute(_ element: AXUIElement, _ name: String) -> CFTypeRef? {
    var value: CFTypeRef?
    guard AXUIElementCopyAttributeValue(element, name as CFString, &value) == .success else { return nil }
    return value
}

private func frame(_ element: AXUIElement) -> CGRect? {
    var point = CGPoint.zero
    var size = CGSize.zero
    guard let p = attribute(element, kAXPositionAttribute), CFGetTypeID(p) == AXValueGetTypeID(),
          let s = attribute(element, kAXSizeAttribute), CFGetTypeID(s) == AXValueGetTypeID(),
          AXValueGetValue(p as! AXValue, .cgPoint, &point),
          AXValueGetValue(s as! AXValue, .cgSize, &size) else { return nil }
    return CGRect(origin: point, size: size)
}

private struct Binding {
    let pid: pid_t
    let id: CGWindowID
    let root: AXUIElement
    let window: SCWindow
    let title: String

    static func resolve(_ pid: pid_t, _ id: CGWindowID) async throws -> Binding {
        guard AXIsProcessTrusted() else { throw ProbeError.unavailable }
        let content = try await SCShareableContent.excludingDesktopWindows(true, onScreenWindowsOnly: false)
        let owned = content.windows.filter { $0.owningApplication?.processID == pid }
        guard let window = owned.first(where: { $0.windowID == id }),
              let title = window.title, !title.isEmpty,
              owned.filter({ $0.title == title && $0.frame == window.frame }).count == 1
        else { throw ProbeError.unavailable }

        // There is no public general AX-window-to-CGWindowID conversion. Require
        // a unique match in both namespaces, then pin and compare the AX object.
        let app = AXUIElementCreateApplication(pid)
        guard let roots = attribute(app, kAXWindowsAttribute) as? [AXUIElement] else { throw ProbeError.unavailable }
        let matches = roots.filter { attribute($0, kAXTitleAttribute) as? String == title && frame($0) == window.frame }
        guard matches.count == 1 else { throw ProbeError.unavailable }
        return Binding(pid: pid, id: id, root: matches[0], window: window, title: title)
    }

    func current() async throws -> Binding {
        let latest = try await Binding.resolve(pid, id)
        guard CFEqual(root, latest.root), title == latest.title else { throw ProbeError.unavailable }
        return latest
    }

    var discovery: Record { ["pid": pid, "window": id, "title": title] }
}

private struct Tree {
    var nodes = [Record]()
    var retained = [(element: AXUIElement, token: UInt64)]()
    var truncated = false

    mutating func visit(_ element: AXUIElement, parent: Int?, depth: Int, binding: Binding,
                        scale: CGFloat, previous: [(element: AXUIElement, token: UInt64)],
                        next: inout UInt64) throws {
        guard nodes.count < 128, depth <= 8 else { truncated = true; return }
        var owner: pid_t = 0
        guard AXUIElementGetPid(element, &owner) == .success, owner == binding.pid,
              !retained.contains(where: { CFEqual($0.element, element) }),
              let role = attribute(element, kAXRoleAttribute) as? String
        else { throw ProbeError.unavailable }
        if parent != nil {
            guard let window = attribute(element, kAXWindowAttribute), CFEqual(window, binding.root)
            else { truncated = true; return }
        }

        let index = nodes.count
        let id: UInt64
        if let old = previous.first(where: { CFEqual($0.element, element) }) {
            id = old.token
        } else {
            id = next
            next += 1
        }
        retained.append((element, id))
        let rect = binding.window.frame
        let clipped = (frame(element) ?? .null).intersection(rect)
        var bounds = [0, 0, 0, 0]
        if !clipped.isNull && !clipped.isEmpty {
            let x = Int(floor((clipped.minX - rect.minX) * scale))
            let y = Int(floor((clipped.minY - rect.minY) * scale))
            bounds = [x, y, Int(ceil((clipped.maxX - rect.minX) * scale)) - x,
                      Int(ceil((clipped.maxY - rect.minY) * scale)) - y]
        }
        let label = attribute(element, kAXTitleAttribute) as? String ?? ""
        var record: Record = ["role": role, "label": String(label.prefix(256)), "bounds": bounds, "id": id, "actionable": false]
        if let parent { record["parent"] = parent }
        nodes.append(record)

        var count = 0
        let status = AXUIElementGetAttributeValueCount(element, kAXChildrenAttribute as CFString, &count)
        if status == .noValue || status == .attributeUnsupported { return }
        guard status == .success else { throw ProbeError.unavailable }
        let limit = depth == 8 ? 0 : min(count, 128 - nodes.count)
        if count > limit { truncated = true }
        if limit == 0 { return }
        var list: CFArray?
        guard AXUIElementCopyAttributeValues(element, kAXChildrenAttribute as CFString, 0, limit, &list) == .success,
              let children = list as? [AXUIElement] else { throw ProbeError.unavailable }
        for child in children {
            try visit(child, parent: index, depth: depth + 1, binding: binding,
                      scale: scale, previous: previous, next: &next)
        }
    }
}

// Foundation coalesces duplicate object members. Count separators outside strings
// and compare with the validated schema's member count before accepting a request.
private let maxFrameBytes = 1 << 20

private func nextFrame() throws -> Data? {
    var frame = Data()
    while frame.count < maxFrameBytes {
        let byte = getchar()
        if byte == EOF {
            if frame.isEmpty { return nil }
            throw ProbeError.unavailable
        }
        if byte == 10 { return frame }
        guard byte >= 32 && byte != 127 else { throw ProbeError.unavailable }
        frame.append(UInt8(byte))
    }
    throw ProbeError.unavailable
}

private func integer(_ value: Any?, _ range: ClosedRange<Int64>) throws -> Int64 {
    guard let number = value as? NSNumber, CFGetTypeID(number) != CFBooleanGetTypeID(),
          let n = Int64(number.stringValue), range.contains(n) else { throw ProbeError.unavailable }
    return n
}

private func clean(_ value: Any?) -> Bool {
    guard let s = value as? String else { return false }
    return !s.isEmpty && !s.unicodeScalars.contains { $0.value < 32 || (127...159).contains($0.value) }
}

private func actionMembers(_ value: Any?) throws -> Int {
    if (value as? String) == "Focus" { return 0 }
    guard let action = value as? Record, action.count == 1, let (kind, payload) = action.first
    else { throw ProbeError.unavailable }
    switch kind {
    case "Click", "Scroll":
        let click = kind == "Click"
        guard let coords = payload as? Record, coords.count == 2 else { throw ProbeError.unavailable }
        let range = click ? 0...Int64(UInt32.max) : Int64(Int32.min)...Int64(Int32.max)
        _ = try integer(coords[click ? "x" : "dx"], range)
        _ = try integer(coords[click ? "y" : "dy"], range)
        return 3
    case "TypeText":
        guard clean(payload) else { throw ProbeError.unavailable }
    case "KeyChord":
        guard let keys = payload as? [String], !keys.isEmpty, keys.allSatisfy({ clean($0) }) else { throw ProbeError.unavailable }
    default: throw ProbeError.unavailable
    }
    return 1
}

private func parse(_ data: Data, previous: Int64) throws -> (Int64, String) {
    var members = 0, depth = 0
    var quoted = false, escaped = false
    var last: UInt8 = 0
    for byte in data {
        if quoted {
            if escaped { escaped = false }
            else if byte == 92 { escaped = true }
            else if byte == 34 { quoted = false }
        } else {
            switch byte {
            case 34: quoted = true
            case 58: members += 1
            case 123, 91:
                depth += 1
                guard depth <= 8 else { throw ProbeError.unavailable }
            case 125, 93:
                depth -= 1
                guard last != 44, depth >= 0 else { throw ProbeError.unavailable }
            // Requests contain only integer numbers, strings, objects and arrays.
            case 32, 44, 45, 48...57: break
            default: throw ProbeError.unavailable
            }
        }
        if byte != 32 { last = byte }
    }
    guard String(data: data, encoding: .utf8) != nil,
          let root = try JSONSerialization.jsonObject(with: data) as? Record, root.count == 3,
          try integer(root["version"], 1...1) == 1,
          let body = root["request"] as? Record, let op = body["op"] as? String else { throw ProbeError.unavailable }
    let id = try integer(root["id"], 1...Int64(UInt32.max))
    guard id == previous + 1 else { throw ProbeError.unavailable }
    var expected = 3 + body.count
    switch op {
    case "discover", "observe":
        guard body.count == 1 else { throw ProbeError.unavailable }
    case "resolve", "dispatch":
        guard body.count == (op == "dispatch" ? 3 : 2) else { throw ProbeError.unavailable }
        expected += try actionMembers(body["action"])
        if op == "dispatch" {
            guard try integer(body["target"], 1...Int64(UInt32.max)) == id - 1 else { throw ProbeError.unavailable }
        }
    default: throw ProbeError.unavailable
    }
    guard expected == members else { throw ProbeError.unavailable }
    return (id, op)
}

@main private struct Probe {
    static func main() async throws {
        let args = CommandLine.arguments
        let optIn = args.count == 4 && args[3] == "--host-acceptance-dispatch"
        guard args.count == 3 || optIn, let pid = Int32(args[1]), pid > 0,
              let id = UInt32(args[2]), id != 0 else { throw ProbeError.unavailable }
        var pinned: Binding?
        var retained = [(element: AXUIElement, token: UInt64)]()
        var nextToken: UInt64 = 1
        var previous: Int64 = 0
        while let frame = try nextFrame() {
            let (seq, op) = try parse(frame, previous: previous)
            previous = seq
            var reply: Record = ["op": op]
            if op == "dispatch" || op == "resolve" {
                reply = ["op": "error", "code": optIn ? "UnverifiedOnHost" : "BackendDisabled"]
            } else {
                if pinned == nil { pinned = try await Binding.resolve(pid, id) }
                guard let pinned else { throw ProbeError.unavailable }
                let binding = try await pinned.current()
                if op == "discover" {
                    reply["scope"] = binding.discovery
                } else {
                    var capture: Record = ["scope": binding.discovery]
                    let filter = SCContentFilter(desktopIndependentWindow: binding.window)
                    let scale = CGFloat(filter.pointPixelScale)
                    let rect = binding.window.frame
                    let width = rect.width * scale, height = rect.height * scale
                    guard width > 0, height > 0, width.rounded() == width, height.rounded() == height,
                          width * height <= 32 * 1024 * 1024 else { throw ProbeError.unavailable }
                    let config = SCStreamConfiguration()
                    config.width = Int(width)
                    config.height = Int(height)
                    config.showsCursor = false
                    config.ignoreShadowsSingleWindow = true
                    config.includeChildWindows = false
                    let image = try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: config)
                    guard image.width == config.width, image.height == config.height,
                          let pixels = image.dataProvider?.data else { throw ProbeError.unavailable }
                    var tree = Tree()
                    try tree.visit(binding.root, parent: nil, depth: 0, binding: binding,
                                   scale: scale, previous: retained, next: &nextToken)
                    let after = try await pinned.current()
                    guard after.window.frame == rect,
                          SCContentFilter(desktopIndependentWindow: after.window).pointPixelScale == filter.pointPixelScale
                    else { throw ProbeError.unavailable }
                    retained = tree.retained
                    capture["nodes"] = tree.nodes
                    capture["truncated"] = tree.truncated
                    capture["origin"] = [rect.minX, rect.minY]
                    capture["width"] = image.width
                    capture["height"] = image.height
                    capture["scale"] = scale
                    capture["sha256"] = SHA256.hash(data: pixels as Data).map { String(format: "%02x", $0) }.joined()
                    reply["capture"] = capture
                }
            }
            var line = try JSONSerialization.data(withJSONObject: ["version": 1, "id": seq, "response": reply] as Record)
            line.append(10)
            guard line.count <= maxFrameBytes else { throw ProbeError.unavailable }
            FileHandle.standardOutput.write(line)
        }
    }
}
