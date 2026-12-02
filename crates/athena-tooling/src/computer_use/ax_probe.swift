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
        var record: Record = ["role": role, "label": String(label.prefix(256)), "bounds": bounds, "id": id]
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

@main private struct Probe {
    static func main() async throws {
        guard CommandLine.arguments.count == 3, let pid = Int32(CommandLine.arguments[1]), pid > 0,
              let id = UInt32(CommandLine.arguments[2]), id != 0 else { throw ProbeError.unavailable }
        let pinned = try await Binding.resolve(pid, id)
        var retained = [(element: AXUIElement, token: UInt64)]()
        var nextToken: UInt64 = 1
        while let command = readLine() {
            let binding = try await pinned.current()
            var reply = binding.discovery
            switch command {
            case "discover": break
            case "capture":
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
                reply["nodes"] = tree.nodes
                reply["truncated"] = tree.truncated
                reply["origin"] = [rect.minX, rect.minY]
                reply["width"] = image.width
                reply["height"] = image.height
                reply["scale"] = scale
                reply["sha256"] = SHA256.hash(data: pixels as Data).map { String(format: "%02x", $0) }.joined()
            default: throw ProbeError.unavailable
            }
            var line = try JSONSerialization.data(withJSONObject: reply)
            line.append(10)
            FileHandle.standardOutput.write(line)
        }
    }
}
