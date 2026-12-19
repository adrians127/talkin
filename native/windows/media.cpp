// Windows 11 SDK, C++/WinRT and D3D11. The capture worker owns all WGC objects.
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <roapi.h>
#include <d3d11.h>
#include <dxgi1_2.h>
#include <mfapi.h>
#include <mfidl.h>
#include <winrt/Windows.Foundation.h>
#include <winrt/Windows.Devices.Enumeration.h>
#include <winrt/Windows.Graphics.h>
#include <winrt/Windows.Graphics.Capture.h>
#include <winrt/Windows.Graphics.DirectX.Direct3D11.h>
#include <windows.graphics.capture.interop.h>
#include <windows.graphics.directx.direct3d11.interop.h>
#include <algorithm>
#include <atomic>
#include <memory>

using namespace winrt;
using namespace winrt::Windows::Graphics::Capture;
using namespace winrt::Windows::Graphics::DirectX;
using namespace winrt::Windows::Graphics::DirectX::Direct3D11;
using namespace winrt::Windows::Foundation;

extern "C" bool tk_microphone() {
    using namespace winrt::Windows::Devices::Enumeration;
    const auto hr = RoInitialize(RO_INIT_MULTITHREADED);
    if (FAILED(hr) && hr != RPC_E_CHANGED_MODE) return false;
    bool available = false;
    try {
        auto access = DeviceAccessInformation::CreateFromDeviceClass(DeviceClass::AudioCapture);
        const auto status = access.CurrentStatus();
        // Unspecified leaves the final decision to the WebRTC audio module.
        available = status != DeviceAccessStatus::DeniedBySystem && status != DeviceAccessStatus::DeniedByUser;
    } catch (...) {}
    if (SUCCEEDED(hr)) RoUninitialize();
    return available;
}

static bool has_hardware_transform(GUID category, GUID format, bool encode) {
    MFT_REGISTER_TYPE_INFO type{MFMediaType_Video, format};
    IMFActivate **items = nullptr;
    UINT32 count = 0;
    if (FAILED(MFTEnumEx(category, MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
                         encode ? nullptr : &type, encode ? &type : nullptr, &items, &count))) return false;
    for (UINT32 i = 0; i < count; ++i) items[i]->Release();
    CoTaskMemFree(items);
    return count != 0;
}

extern "C" unsigned tk_codecs() {
    const auto hr = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
    unsigned bits = 0;
    if (SUCCEEDED(MFStartup(MF_VERSION))) {
        const GUID formats[] = {MFVideoFormat_H264, MFVideoFormat_VP90, MFVideoFormat_AV1};
        for (int i = 0; i < 3; ++i) {
            if (has_hardware_transform(MFT_CATEGORY_VIDEO_ENCODER, formats[i], true)) bits |= 1u << (2*i);
            if (has_hardware_transform(MFT_CATEGORY_VIDEO_DECODER, formats[i], false)) bits |= 2u << (2*i);
        }
        MFShutdown();
    }
    if (SUCCEEDED(hr)) CoUninitialize();
    return bits;
}

struct Displays { uint64_t *ids; unsigned cap, count; };
static BOOL CALLBACK add_display(HMONITOR monitor, HDC, LPRECT, LPARAM param) {
    auto &list = *reinterpret_cast<Displays *>(param);
    if (list.count < list.cap) list.ids[list.count++] = reinterpret_cast<uint64_t>(monitor);
    return TRUE;
}

extern "C" unsigned tk_displays(uint64_t *ids, unsigned cap) {
    Displays list{ids,cap,0};
    EnumDisplayMonitors(nullptr,nullptr,add_display,reinterpret_cast<LPARAM>(&list));
    return list.count;
}

struct Device {
    com_ptr<ID3D11Device> device;
    com_ptr<ID3D11DeviceContext> context;
    Device() {
        check_hresult(D3D11CreateDevice(nullptr,D3D_DRIVER_TYPE_HARDWARE,nullptr,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,nullptr,0,D3D11_SDK_VERSION,
            device.put(),nullptr,context.put()));
    }
};

struct Capture : Device {
    GraphicsCaptureItem item{nullptr};
    Direct3D11CaptureFramePool pool{nullptr};
    GraphicsCaptureSession session{nullptr};
    com_ptr<ID3D11Texture2D> staging;
    std::shared_ptr<std::atomic_bool> closed = std::make_shared<std::atomic_bool>(false);
    bool mapped = false;
    explicit Capture(HMONITOR monitor) {
        auto interop = get_activation_factory<GraphicsCaptureItem, IGraphicsCaptureItemInterop>();
        check_hresult(interop->CreateForMonitor(monitor,guid_of<GraphicsCaptureItem>(),put_abi(item)));
        com_ptr<::IInspectable> inspectable;
        check_hresult(CreateDirect3D11DeviceFromDXGIDevice(device.as<IDXGIDevice>().get(),inspectable.put()));
        pool = Direct3D11CaptureFramePool::CreateFreeThreaded(inspectable.as<IDirect3DDevice>(),
            DirectXPixelFormat::B8G8R8A8UIntNormalized,2,item.Size());
        item.Closed([flag = closed](auto const &, auto const &) { *flag = true; });
        session = pool.CreateCaptureSession(item);
        session.IsCursorCaptureEnabled(true);
        session.StartCapture();
    }
    void unmap() {
        if (mapped) context->Unmap(staging.get(),0);
        mapped = false;
    }
    ~Capture() {
        unmap();
        try { session.Close(); pool.Close(); } catch (...) {}
    }
};

extern "C" void *tk_start(uint64_t id) {
    try { init_apartment(apartment_type::multi_threaded); } catch (...) { return nullptr; }
    try { return new Capture(reinterpret_cast<HMONITOR>(id)); }
    catch (...) { uninit_apartment(); return nullptr; }
}

extern "C" void tk_stop(void *handle) {
    delete static_cast<Capture *>(handle);
    uninit_apartment();
}

extern "C" int tk_poll(void *handle, const uint8_t **data, unsigned *w, unsigned *h, unsigned *pitch) {
    try {
        auto &c = *static_cast<Capture *>(handle);
        c.unmap();
        if (*c.closed) return -1;
        auto frame = c.pool.TryGetNextFrame();
        if (!frame) return 0;
        if (auto latest = c.pool.TryGetNextFrame()) frame = std::move(latest);
        auto access = frame.Surface().as<::Windows::Graphics::DirectX::Direct3D11::IDirect3DDxgiInterfaceAccess>();
        com_ptr<ID3D11Texture2D> texture;
        check_hresult(access->GetInterface(__uuidof(ID3D11Texture2D),texture.put_void()));
        D3D11_TEXTURE2D_DESC desc{};
        texture->GetDesc(&desc);
        auto size = frame.ContentSize();
        if (size.Width != int(desc.Width) || size.Height != int(desc.Height)) return -1;
        if (!c.staging) {
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = desc.MiscFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
            check_hresult(c.device->CreateTexture2D(&desc,nullptr,c.staging.put()));
        }
        c.context->CopyResource(c.staging.get(),texture.get());
        D3D11_MAPPED_SUBRESOURCE mapped{};
        check_hresult(c.context->Map(c.staging.get(),0,D3D11_MAP_READ,0,&mapped));
        c.mapped = true;
        *data = static_cast<const uint8_t *>(mapped.pData);
        *pitch = mapped.RowPitch;
        *w = desc.Width;
        *h = desc.Height;
        return 1;
    } catch (...) { return -1; }
}

// The child window and swap chain are confined to the Tauri UI thread.
struct Surface : Device {
    HWND child = nullptr;
    RECT rect{};
    com_ptr<IDXGISwapChain1> chain;
    unsigned width = 0, height = 0;
    explicit Surface(HWND parent) {
        child = CreateWindowExW(0,L"STATIC",L"",WS_CHILD|WS_CLIPSIBLINGS,
            0,0,1,1,parent,nullptr,GetModuleHandleW(nullptr),nullptr);
        if (!child) throw_last_error();
    }
    ~Surface() { if (IsWindow(child)) DestroyWindow(child); }
    void position() {
        if (!width || !height) return;
        int w = rect.right, h = rect.bottom;
        double scale = std::min(double(w)/width,double(h)/height);
        int dx = int(width*scale), dy = int(height*scale);
        SetWindowPos(child,HWND_TOP,rect.left+(w-dx)/2,rect.top+(h-dy)/2,dx,dy,
            SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }
    void present(const uint8_t *pixels,unsigned w,unsigned h) {
        if (w != width || h != height) {
            if (chain) {
                check_hresult(chain->ResizeBuffers(0,w,h,DXGI_FORMAT_UNKNOWN,0));
            } else {
                com_ptr<IDXGIAdapter> adapter;
                check_hresult(device.as<IDXGIDevice>()->GetAdapter(adapter.put()));
                com_ptr<IDXGIFactory2> factory;
                check_hresult(adapter->GetParent(__uuidof(IDXGIFactory2),factory.put_void()));
                DXGI_SWAP_CHAIN_DESC1 desc{};
                desc.Width = w; desc.Height = h;
                desc.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
                desc.SampleDesc.Count = 1;
                desc.BufferUsage = DXGI_USAGE_RENDER_TARGET_OUTPUT;
                desc.BufferCount = 2;
                desc.SwapEffect = DXGI_SWAP_EFFECT_FLIP_DISCARD;
                desc.Scaling = DXGI_SCALING_STRETCH;
                check_hresult(factory->CreateSwapChainForHwnd(device.get(),child,&desc,nullptr,nullptr,chain.put()));
            }
            width = w; height = h;
            position();
        }
        com_ptr<ID3D11Texture2D> texture;
        check_hresult(chain->GetBuffer(0,__uuidof(ID3D11Texture2D),texture.put_void()));
        context->UpdateSubresource(texture.get(),0,nullptr,pixels,w*4,0);
        auto hr = chain->Present(0,DXGI_PRESENT_DO_NOT_WAIT);
        if (hr != DXGI_ERROR_WAS_STILL_DRAWING) check_hresult(hr);
    }
};

static std::unique_ptr<Surface> surface;
extern "C" void tk_viewport(void *parent, double x,double y,double w,double h) {
    try {
        if (w <= 0 || h <= 0) { surface.reset(); return; }
        HWND hwnd = static_cast<HWND>(parent);
        if (!surface) surface = std::make_unique<Surface>(hwnd);
        double dpi = GetDpiForWindow(hwnd)/96.;
        surface->rect = {LONG(x*dpi),LONG(y*dpi),LONG(w*dpi),LONG(h*dpi)};
        surface->position();
    } catch (...) { surface.reset(); }
}
extern "C" void tk_render(void *, const uint8_t *pixels, unsigned w,unsigned h) {
    try { if (surface) surface->present(pixels,w,h); } catch (...) { surface.reset(); }
}
