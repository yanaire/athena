// Read-only Windows x64 acceptance helper, using the Windows SDK and C++/WinRT.
#define NOMINMAX
#include <windows.h>
#include <uiautomation.h>
#include <d3d11.h>
#include <dwmapi.h>
#include <windows.graphics.capture.interop.h>
#include <windows.graphics.directx.direct3d11.interop.h>
#include <winrt/Windows.Data.Json.h>
#include <winrt/Windows.Graphics.Capture.h>
#include <winrt/Windows.Graphics.DirectX.Direct3D11.h>
#include <winrt/Windows.Graphics.Imaging.h>
#include <winrt/Windows.Security.Cryptography.Core.h>
#include <winrt/Windows.Storage.Streams.h>
#include <algorithm>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <fcntl.h>
#include <io.h>
#include <limits>
#include <string_view>
#include <iostream>
#include <memory>
#include <string>
#include <thread>

#pragma comment(lib, "windowsapp")
#pragma comment(lib, "d3d11")
#pragma comment(lib, "dwmapi")
#pragma comment(lib, "ole32")
#pragma comment(lib, "oleaut32")
#pragma comment(lib, "user32")

using namespace winrt;
using namespace Windows::Data::Json;
using namespace Windows::Graphics::Capture;
using namespace Windows::Graphics::DirectX;
using namespace Windows::Graphics::DirectX::Direct3D11;
using namespace Windows::Graphics::Imaging;
using namespace Windows::Security::Cryptography;

static void require(bool valid) {
    if (!valid) throw hresult_error(E_FAIL);
}

static auto number(double n) { return JsonValue::CreateNumberValue(n); }

static JsonArray numbers(std::initializer_list<LONG> values) {
    JsonArray array;
    for (auto value : values) array.Append(number(value));
    return array;
}

static hstring name(IUIAutomationElement* element) {
    BSTR value = nullptr;
    check_hresult(element->get_CurrentName(&value));
    std::unique_ptr<OLECHAR, decltype(&SysFreeString)> owner(value, SysFreeString);
    return hstring(value ? value : L"", SysStringLen(value));
}

static JsonArray runtime_id(IUIAutomationElement* element) {
    SAFEARRAY* raw = nullptr;
    check_hresult(element->GetRuntimeId(&raw));
    std::unique_ptr<SAFEARRAY, decltype(&SafeArrayDestroy)> owner(raw, SafeArrayDestroy);
    require(raw && SafeArrayGetDim(raw) == 1 && SafeArrayGetElemsize(raw) == sizeof(int));
    LONG lo, hi;
    check_hresult(SafeArrayGetLBound(raw, 1, &lo));
    check_hresult(SafeArrayGetUBound(raw, 1, &hi));
    auto count = static_cast<int64_t>(hi) - lo + 1;
    require(count > 0 && count <= 128);
    JsonArray id;
    for (int i = 0; i < count; ++i) {
        LONG index = lo + i;
        int part;
        check_hresult(SafeArrayGetElement(raw, &index, &part));
        id.Append(number(part));
    }
    return id;
}

struct Tree {
    IUIAutomationTreeWalker* walker;
    DWORD pid;
    HWND hwnd;
    RECT frame;
    JsonArray nodes;
    bool truncated = false;

    void visit(IUIAutomationElement* element, int parent, unsigned depth) {
        int process;
        CONTROLTYPEID role;
        UIA_HWND handle;
        check_hresult(element->get_CurrentProcessId(&process));
        check_hresult(element->get_CurrentControlType(&role));
        check_hresult(element->get_CurrentNativeWindowHandle(&handle));
        if (static_cast<DWORD>(process) != pid || (parent >= 0 &&
            (role == UIA_WindowControlTypeId || (handle && GetAncestor(reinterpret_cast<HWND>(handle), GA_ROOT) != hwnd)))) {
            truncated = true;
            return;
        }
        RECT rect, clip{};
        check_hresult(element->get_CurrentBoundingRectangle(&rect));
        JsonObject node;
        if (IntersectRect(&clip, &rect, &frame)) {
            node.Insert(L"bounds", numbers({clip.left - frame.left, clip.top - frame.top,
                                            clip.right - clip.left, clip.bottom - clip.top}));
        } else {
            node.Insert(L"bounds", numbers({0, 0, 0, 0}));
        }
        if (parent >= 0) node.Insert(L"parent", number(parent));
        node.Insert(L"actionable", JsonValue::CreateBooleanValue(false));
        node.Insert(L"id", runtime_id(element));
        node.Insert(L"role", JsonValue::CreateStringValue(to_hstring(role)));
        auto label = name(element);
        // Bound UTF-16 without splitting a surrogate pair.
        size_t length = std::min<size_t>(256, label.size());
        if (length && IS_HIGH_SURROGATE(label[length - 1])) --length;
        node.Insert(L"label", JsonValue::CreateStringValue(hstring(label.c_str(), static_cast<uint32_t>(length))));
        int index = static_cast<int>(nodes.Size());
        nodes.Append(node);
        com_ptr<IUIAutomationElement> child;
        check_hresult(walker->GetFirstChildElement(element, child.put()));
        while (child) {
            if (depth >= 8 || nodes.Size() >= 128) { truncated = true; break; }
            visit(child.get(), index, depth + 1);
            com_ptr<IUIAutomationElement> sibling;
            check_hresult(walker->GetNextSiblingElement(child.get(), sibling.put()));
            child = std::move(sibling);
        }
    }
};

struct Geometry {
    RECT bounds;
    UINT dpi;
    LONG width() const { return bounds.right - bounds.left; }
    LONG height() const { return bounds.bottom - bounds.top; }
};

struct Window {
    DWORD pid;
    HWND hwnd;
    com_ptr<IUIAutomation> automation;
    com_ptr<IUIAutomationElement> root;
    GraphicsCaptureItem item{nullptr};
    hstring title;

    Window(DWORD owner, HWND window) : pid(owner), hwnd(window) {
        check_owner();
        check_hresult(CoCreateInstance(CLSID_CUIAutomation, nullptr, CLSCTX_INPROC_SERVER,
                                       IID_PPV_ARGS(automation.put())));
        check_hresult(automation->ElementFromHandle(hwnd, root.put()));
        title = name(root.get());
        auto interop = get_activation_factory<GraphicsCaptureItem, IGraphicsCaptureItemInterop>();
        check_hresult(interop->CreateForWindow(hwnd, guid_of<GraphicsCaptureItem>(), put_abi(item)));
        validate();
    }

    void check_owner() const {
        DWORD owner = 0;
        require(GetWindowThreadProcessId(hwnd, &owner) && owner == pid &&
                GetAncestor(hwnd, GA_ROOT) == hwnd);
    }

    void validate() const {
        check_owner();
        com_ptr<IUIAutomationElement> current;
        check_hresult(automation->ElementFromHandle(hwnd, current.put()));
        BOOL same = FALSE;
        check_hresult(automation->CompareElements(root.get(), current.get(), &same));
        require(same && name(root.get()) == title);
    }

    Geometry geometry() const {
        Geometry g{};
        check_hresult(DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, &g.bounds, sizeof(g.bounds)));
        g.dpi = GetDpiForWindow(hwnd);
        auto size = item.Size();
        require(g.dpi && g.width() > 0 && g.height() > 0 &&
                g.width() == size.Width && g.height() == size.Height &&
                int64_t(size.Width) * size.Height <= 32 * 1024 * 1024);
        return g;
    }

    JsonObject discovery() const {
        validate();
        JsonObject result;
        result.Insert(L"pid", number(pid));
        result.Insert(L"window", number(static_cast<double>(reinterpret_cast<uintptr_t>(hwnd))));
        result.Insert(L"title", JsonValue::CreateStringValue(title));
        return result;
    }

    JsonObject capture() const {
        JsonObject result;
        result.Insert(L"scope", discovery());
        auto g = geometry();
        com_ptr<ID3D11Device> device;
        check_hresult(D3D11CreateDevice(nullptr, D3D_DRIVER_TYPE_HARDWARE, nullptr, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                      nullptr, 0, D3D11_SDK_VERSION, device.put(), nullptr, nullptr));
        com_ptr<::IInspectable> inspectable;
        check_hresult(CreateDirect3D11DeviceFromDXGIDevice(device.as<IDXGIDevice>().get(), inspectable.put()));
        auto pool = Direct3D11CaptureFramePool::CreateFreeThreaded(inspectable.as<IDirect3DDevice>(),
                    DirectXPixelFormat::B8G8R8A8UIntNormalized, 1, item.Size());
        auto session = pool.CreateCaptureSession(item);
        session.IsCursorCaptureEnabled(false);
        session.StartCapture();
        // A new pool for each authorized observation excludes old queued frames.
        Direct3D11CaptureFrame frame{nullptr};
        auto until = std::chrono::steady_clock::now() + std::chrono::seconds(1);
        while (!(frame = pool.TryGetNextFrame())) {
            require(std::chrono::steady_clock::now() < until);
            std::this_thread::sleep_for(std::chrono::milliseconds(5));
        }
        auto size = frame.ContentSize();
        auto surface = frame.Surface();
        require(size.Width == g.width() && size.Height == g.height() &&
                surface.Description().Width == size.Width && surface.Description().Height == size.Height);
        auto bitmap = SoftwareBitmap::CreateCopyFromSurfaceAsync(surface).get();
        frame.Close();
        session.Close();
        pool.Close();
        Windows::Storage::Streams::Buffer bytes(static_cast<uint32_t>(size.Width * size.Height * 4));
        bitmap.CopyToBuffer(bytes);
        require(bytes.Length() == bytes.Capacity());
        auto hash = Core::HashAlgorithmProvider::OpenAlgorithm(Core::HashAlgorithmNames::Sha256()).HashData(bytes);
        auto hex = to_string(CryptographicBuffer::EncodeToHexString(hash));
        for (char& c : hex) if (c >= 'A' && c <= 'F') c += 'a' - 'A';

        com_ptr<IUIAutomationTreeWalker> walker;
        check_hresult(automation->get_ControlViewWalker(walker.put()));
        Tree tree{walker.get(), pid, hwnd, g.bounds};
        tree.visit(root.get(), -1, 0);
        validate();
        auto after = geometry();
        require(EqualRect(&g.bounds, &after.bounds) && after.dpi == g.dpi);
        result.Insert(L"nodes", tree.nodes);
        result.Insert(L"truncated", JsonValue::CreateBooleanValue(tree.truncated));
        result.Insert(L"origin", numbers({g.bounds.left, g.bounds.top}));
        result.Insert(L"width", number(g.width()));
        result.Insert(L"height", number(g.height()));
        result.Insert(L"scale", number(g.dpi / 96.0));
        result.Insert(L"sha256", JsonValue::CreateStringValue(to_hstring(hex)));
        return result;
    }
};

static constexpr size_t max_frame_bytes = 1 << 20;

static bool next_frame(std::string& frame) {
    frame.clear();
    for (char ch; std::cin.get(ch);) {
        if (ch == '\n') return true;
        auto b = static_cast<unsigned char>(ch);
        require(b >= 32 && b != 127 && frame.size() < max_frame_bytes - 1);
        frame.push_back(ch);
    }
    require(std::cin.eof() && frame.empty());
    return false;
}

static int64_t integer(JsonObject const& object, wchar_t const* key, int64_t lo, int64_t hi) {
    double n = object.GetNamedNumber(key);
    require(n >= static_cast<double>(lo) && n <= static_cast<double>(hi) && std::floor(n) == n);
    return static_cast<int64_t>(n);
}

static bool clean(hstring const& text) {
    return !text.empty() && std::none_of(text.begin(), text.end(), [](wchar_t c) {
        return c < 32 || (c >= 127 && c <= 159);
    });
}

static size_t action_members(IJsonValue const& value) {
    if (value.ValueType() == JsonValueType::String) {
        require(value.GetString() == L"Focus");
        return 0;
    }
    auto action = value.GetObject();
    require(action.Size() == 1);
    bool click = action.HasKey(L"Click");
    if (click || action.HasKey(L"Scroll")) {
        auto coords = action.GetNamedObject(click ? L"Click" : L"Scroll");
        require(coords.Size() == 2);
        int64_t lo = click ? 0 : INT32_MIN;
        int64_t hi = click ? static_cast<int64_t>(UINT32_MAX) : INT32_MAX;
        integer(coords, click ? L"x" : L"dx", lo, hi);
        integer(coords, click ? L"y" : L"dy", lo, hi);
        return 3;
    }
    if (action.HasKey(L"TypeText")) {
        require(clean(action.GetNamedString(L"TypeText")));
    } else {
        auto keys = action.GetNamedArray(L"KeyChord");
        require(keys.Size() != 0);
        for (auto key : keys) require(clean(key.GetString()));
    }
    return 1;
}

// Count object members before the SDK parser coalesces duplicate keys. All
// numeric fields in a v1 request are integers; quoted action text is opaque.
static size_t member_count(std::string const& frame) {
    size_t count = 0;
    int depth = 0;
    char last = 0;
    bool quoted = false, escaped = false;
    for (char c : frame) {
        if (quoted) {
            if (escaped) escaped = false;
            else if (c == '\\') escaped = true;
            else if (c == '"') quoted = false;
        } else {
            switch (c) {
                case '"': quoted = true; break;
                case ':': ++count; break;
                case '{': case '[': require(++depth <= 8); break;
                case '}': case ']': require(--depth >= 0 && last != ','); break;
                case ',': case '-': case ' ': break;
                default: require(c >= '0' && c <= '9');
            }
        }
        if (c != ' ') last = c;
    }
    return count;
}

int wmain(int argc, wchar_t** argv) try {
    bool opt_in = argc == 4 && std::wstring_view(argv[3]) == L"--host-acceptance-dispatch";
    require(argc == 3 || opt_in);
    require(_setmode(_fileno(stdin), _O_BINARY) != -1 && _setmode(_fileno(stdout), _O_BINARY) != -1);
    init_apartment(apartment_type::multi_threaded);
    auto pid = std::stoul(argv[1]);
    auto hwnd = reinterpret_cast<HWND>(std::stoull(argv[2]));
    require(pid && hwnd);
    std::unique_ptr<Window> window;
    int64_t previous = 0;
    std::string frame;
    while (next_frame(frame)) {
        auto members = member_count(frame);
        require(MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, frame.data(),
                                    static_cast<int>(frame.size()), nullptr, 0) > 0);
        auto envelope = JsonObject::Parse(to_hstring(frame));
        require(envelope.Size() == 3 && integer(envelope, L"version", 1, 1) == 1);
        auto seq = integer(envelope, L"id", 1, UINT32_MAX);
        require(seq == previous + 1);
        previous = seq;
        auto request = envelope.GetNamedObject(L"request");
        auto op = request.GetNamedString(L"op");
        JsonObject reply;
        reply.Insert(L"op", JsonValue::CreateStringValue(op));
        if (op == L"dispatch" || op == L"resolve") {
            require(request.Size() == (op == L"dispatch" ? 3u : 2u));
            require(members == 3 + request.Size() + action_members(request.Lookup(L"action")));
            if (op == L"dispatch") require(integer(request, L"target", 1, UINT32_MAX) == seq - 1);
            reply.Insert(L"op", JsonValue::CreateStringValue(L"error"));
            reply.Insert(L"code", JsonValue::CreateStringValue(opt_in ? L"UnverifiedOnHost" : L"BackendDisabled"));
        } else {
            require((op == L"discover" || op == L"observe") && members == 4 && request.Size() == 1);
            if (!window) {
                require(SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2));
                window = std::make_unique<Window>(pid, hwnd);
            }
            if (op == L"discover") reply.Insert(L"scope", window->discovery());
            else reply.Insert(L"capture", window->capture());
        }
        JsonObject response;
        response.Insert(L"version", number(1));
        response.Insert(L"id", number(static_cast<double>(seq)));
        response.Insert(L"response", reply);
        auto line = to_string(response.Stringify());
        require(line.size() < max_frame_bytes);
        std::cout << line << std::endl;
        require(std::cout.good());
    }
    return 0;
} catch (...) {
    return 1;
}
