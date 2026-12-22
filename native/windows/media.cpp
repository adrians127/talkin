// Windows 11 SDK, C++/WinRT and D3D11. The capture worker owns all WGC objects.
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
#include <iphlpapi.h>
#include <netlistmgr.h>
#include <netioapi.h>
#include <roapi.h>
#include <commctrl.h>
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

#include "encoder.h"
#include <map>
using namespace winrt;
using namespace winrt::Windows::Graphics::Capture;
using namespace winrt::Windows::Graphics::DirectX;
using namespace winrt::Windows::Graphics::DirectX::Direct3D11;
using namespace winrt::Windows::Foundation;

extern "C" bool tk_microphone() {
  using namespace winrt::Windows::Devices::Enumeration;
  const auto hr = RoInitialize(RO_INIT_MULTITHREADED);
  if (FAILED(hr) && hr != RPC_E_CHANGED_MODE)
    return false;
  bool available = false;
  try {
    auto access = DeviceAccessInformation::CreateFromDeviceClass(
        DeviceClass::AudioCapture);
    const auto status = access.CurrentStatus();
    // Unspecified leaves the final decision to the WebRTC audio module.
    available = status != DeviceAccessStatus::DeniedBySystem &&
                status != DeviceAccessStatus::DeniedByUser;
  } catch (...) {
  }
  if (SUCCEEDED(hr)) {
    clear_factory_cache();
    RoUninitialize();
  }
  return available;
}

static bool has_hardware_transform(GUID category, GUID format, bool encode) {
  MFT_REGISTER_TYPE_INFO type{MFMediaType_Video, format};
  IMFActivate **items = nullptr;
  UINT32 count = 0;
  if (FAILED(MFTEnumEx(
          category, MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
          encode ? nullptr : &type, encode ? &type : nullptr, &items, &count)))
    return false;
  for (UINT32 i = 0; i < count; ++i)
    items[i]->Release();
  CoTaskMemFree(items);
  return count != 0;
}

extern "C" unsigned tk_codecs() {
  const auto hr = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
  unsigned bits = 0;
  if (SUCCEEDED(MFStartup(MF_VERSION))) {
    const GUID formats[] = {MFVideoFormat_H264, MFVideoFormat_HEVC,
                            MFVideoFormat_AV1};
    for (int i = 0; i < 3; ++i) {
      if (has_hardware_transform(MFT_CATEGORY_VIDEO_ENCODER, formats[i], true))
        bits |= 1u << (2 * i);
      if (has_hardware_transform(MFT_CATEGORY_VIDEO_DECODER, formats[i], false))
        bits |= 2u << (2 * i);
    }
    MFShutdown();
  }
  if (SUCCEEDED(hr))
    CoUninitialize();
  return bits;
}

extern "C" unsigned tk_refresh(uint64_t id) {
  MONITORINFOEXW monitor{};
  monitor.cbSize = sizeof(monitor);
  DEVMODEW mode{};
  mode.dmSize = sizeof(mode);
  if (!GetMonitorInfoW(reinterpret_cast<HMONITOR>(id), &monitor) ||
      !EnumDisplaySettingsW(monitor.szDevice, ENUM_CURRENT_SETTINGS, &mode))
    return 60;
  return mode.dmDisplayFrequency >= 119 ? 120 : 60;
}
struct Displays {
  uint64_t *ids;
  unsigned cap, count;
};
static BOOL CALLBACK add_display(HMONITOR monitor, HDC, LPRECT, LPARAM param) {
  auto &list = *reinterpret_cast<Displays *>(param);
  if (list.count < list.cap)
    list.ids[list.count++] = reinterpret_cast<uint64_t>(monitor);
  return TRUE;
}

extern "C" unsigned tk_displays(uint64_t *ids, unsigned cap) {
  Displays list{ids, cap, 0};
  EnumDisplayMonitors(nullptr, nullptr, add_display,
                      reinterpret_cast<LPARAM>(&list));
  return list.count;
}

// Process-local counters only. A successful Present is a submission, not
// evidence of a distinct frame scanned out on the physical monitor.
static std::atomic_uint64_t captured{}, replaced{}, repeats{}, readbacks{},
    submitted{}, missed{}, errors{};
extern "C" void tk_video_counts(uint64_t *out) {
  out[0] = captured;
  out[1] = replaced;
  out[2] = repeats;
  out[3] = readbacks;
  out[4] = submitted;
  out[5] = missed;
  out[6] = errors;
}
struct Capture : Device {
  GraphicsCaptureItem item{nullptr};
  Direct3D11CaptureFramePool pool{nullptr};
  GraphicsCaptureSession session{nullptr};
  com_ptr<ID3D11Texture2D> staging;
  std::shared_ptr<std::atomic_bool> closed =
      std::make_shared<std::atomic_bool>(false);
  bool mapped = false;
  unsigned mode, fps;
  struct Viewer {
    unsigned codec = 0, height = 0, fps = 0;
    uint64_t last = 0;
    std::unique_ptr<Encoder> encoder;
  };
  std::map<uint64_t, Viewer> viewers;
  uint64_t frameId = 0;
  std::array<std::shared_ptr<PictureLease>, 4> poolSlots;
  std::shared_ptr<PictureLease> latest;
  std::shared_ptr<winrt::handle> wake = std::make_shared<winrt::handle>(
      CreateEventW(nullptr, FALSE, FALSE, nullptr));
  event_token arrived{}, removed{};
  ULONGLONG last = 0;
  explicit Capture(HMONITOR monitor, unsigned m, unsigned rate,
                   const void *flag, bool (*cancel)(const void *))
      : Device(false, monitor), mode(m), fps(rate) {
    if (!*wake)
      throw_last_error();
    auto interop = get_activation_factory<GraphicsCaptureItem,
                                          IGraphicsCaptureItemInterop>();
#ifdef TALKIN_WINDOW_TEST
    check_hresult(interop->CreateForWindow(
        patternWindow, guid_of<GraphicsCaptureItem>(), put_abi(item)));
#else
    check_hresult(interop->CreateForMonitor(
        monitor, guid_of<GraphicsCaptureItem>(), put_abi(item)));
#endif
    com_ptr<::IInspectable> inspectable;
    check_hresult(CreateDirect3D11DeviceFromDXGIDevice(
        device.as<IDXGIDevice>().get(), inspectable.put()));
    pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
        inspectable.as<IDirect3DDevice>(),
        DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, item.Size());
    removed =
        item.Closed([flag = closed, event = wake](auto const &, auto const &) {
          *flag = true;
          SetEvent(event->get());
        });
    arrived = pool.FrameArrived(
        [event = wake](auto const &, auto const &) { SetEvent(event->get()); });
    session = pool.CreateCaptureSession(item);
    // Pace on the worker. Request every available frame on newer Windows.
    if (auto fast = session.try_as<IGraphicsCaptureSession5>()) {
      try {
        fast.MinUpdateInterval(TimeSpan{0});
      } catch (const hresult_error &) {
        // Older runtimes can expose the interface without this capability.
      }
    }
#ifdef TALKIN_WINDOW_TEST
    session.IsCursorCaptureEnabled(false);
#else
    session.IsCursorCaptureEnabled(true);
#endif
    if (cancel(flag))
      throw 1;
    session.StartCapture();
  }
  void unmap() {
    if (mapped)
      context->Unmap(staging.get(), 0);
    mapped = false;
  }
  ~Capture() {
    unmap();
    try {
      pool.FrameArrived(arrived);
      item.Closed(removed);
    } catch (...) {
    }
    try {
      session.Close();
    } catch (...) {
    }
    try {
      pool.Close();
    } catch (...) {
    }
  }
};

extern "C" void *tk_start(uint64_t id, unsigned mode, unsigned fps,
                          const void *flag, bool (*cancel)(const void *)) {
  try {
    init_apartment(apartment_type::multi_threaded);
  } catch (...) {
    return nullptr;
  }
  try {
    return new Capture(reinterpret_cast<HMONITOR>(id), mode, fps, flag, cancel);
  } catch (...) {
    clear_factory_cache();
    uninit_apartment();
    return nullptr;
  }
}

extern "C" void tk_stop(void *handle) {
  delete static_cast<Capture *>(handle);
  // Do not retain cached WinRT factories past the last MTA worker.
  clear_factory_cache();
  uninit_apartment();
}

extern "C" int tk_poll(void *handle, const uint8_t **data, unsigned *w,
                       unsigned *h, unsigned *pitch, bool cpu) {
  try {
    auto &c = *static_cast<Capture *>(handle);
    c.unmap();
    if (*c.closed)
      return -1;
    WaitForSingleObject(c.wake->get(), 20);
    if (*c.closed)
      return -1;
    auto frame = c.pool.TryGetNextFrame();
    if (auto latest = c.pool.TryGetNextFrame()) {
      ++replaced;
      frame = std::move(latest);
    }
    if (frame)
      ++captured;
    com_ptr<ID3D11Texture2D> texture;
    D3D11_TEXTURE2D_DESC desc{};
    if (frame) {
      auto access = frame.Surface()
                        .as<::Windows::Graphics::DirectX::Direct3D11::
                                IDirect3DDxgiInterfaceAccess>();
      check_hresult(
          access->GetInterface(__uuidof(ID3D11Texture2D), texture.put_void()));
      texture->GetDesc(&desc);
      auto size = frame.ContentSize();
      if (size.Width != int(desc.Width) || size.Height != int(desc.Height))
        return -1;
    }
    if (!frame && (!c.latest || GetTickCount64() - c.last < 500))
      return 0;
    if (frame) {
      auto slot = std::find_if(c.poolSlots.begin(), c.poolSlots.end(),
                               [](auto &p) { return p.use_count() < 2; });
      if (slot == c.poolSlots.end()) {
        ++replaced;
        return 0;
      }
      if (!*slot)
        *slot = std::make_shared<PictureLease>(PictureLease{
            c.texture(desc.Width, desc.Height, DXGI_FORMAT_B8G8R8A8_UNORM,
                      D3D11_BIND_RENDER_TARGET)});
      c.context->CopyResource((*slot)->texture.get(), texture.get());
      c.latest = *slot;
    } else {
      ++repeats;
      c.latest->texture->GetDesc(&desc);
    }
    *w = desc.Width;
    *h = desc.Height;
    c.last = GetTickCount64();
    ++c.frameId;
    std::erase_if(c.viewers, [&](auto &v) {
      return cpu || v.second.last + 2 < c.frameId;
    });
    if (!cpu)
      return frame ? 2 : 3;
    if (!c.staging) {
      desc.Usage = D3D11_USAGE_STAGING;
      desc.BindFlags = desc.MiscFlags = 0;
      desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
      check_hresult(c.device->CreateTexture2D(&desc, nullptr, c.staging.put()));
    }
    c.context->CopyResource(c.staging.get(), c.latest->texture.get());
    c.last = GetTickCount64();
    D3D11_MAPPED_SUBRESOURCE mapped{};
    check_hresult(
        c.context->Map(c.staging.get(), 0, D3D11_MAP_READ, 0, &mapped));
    ++readbacks;
    c.mapped = true;
    *data = static_cast<const uint8_t *>(mapped.pData);
    *pitch = mapped.RowPitch;
    *w = desc.Width;
    *h = desc.Height;
    return 1;
  } catch (...) {
    return -1;
  }
}

// Only the capture worker mutates the viewer table. Returned compressed
// bytes stay valid until the next call for this viewer or capture teardown.
extern "C" int tk_encode_view(void *handle, uint64_t id, unsigned codec,
                              unsigned height, unsigned fps, bool submit,
                              bool key, unsigned rate, const uint8_t **data,
                              unsigned *size, unsigned *w, unsigned *h) {
  try {
    auto &c = *static_cast<Capture *>(handle);
    auto &v = c.viewers[id];
    v.last = c.frameId;
    if (!submit)
      return 0;
    if (!v.encoder || v.codec != codec || v.height != height || v.fps != fps) {
      v.encoder.reset();
      auto enc = std::make_unique<Encoder>();
      D3D11_TEXTURE2D_DESC desc{};
      c.latest->texture->GetDesc(&desc);
      enc->start(c, desc.Width, desc.Height, codec, fps, height);
      v.codec = codec;
      v.height = height;
      v.fps = fps;
      v.encoder = std::move(enc);
    }
    bool intra = v.encoder->encode(c.latest->texture.get(), key, rate);
    *data = v.encoder->bytes.data();
    *size = unsigned(v.encoder->bytes.size());
    *w = v.encoder->width;
    *h = v.encoder->height;
    return intra ? 2 : 1;
  } catch (...) {
    return -1;
  }
}
extern "C" void *tk_preview(void *handle) {
  auto &c = *static_cast<Capture *>(handle);
  return new (std::nothrow) std::shared_ptr<PictureLease>(c.latest);
}

// The child window and swap chain are confined to the Tauri UI thread.
// Hit-test through to WebView2 instead of swallowing clicks on the D3D child.
static LRESULT CALLBACK videoInput(HWND child, UINT msg, WPARAM w, LPARAM l,
                                   UINT_PTR id, DWORD_PTR) {
  if (msg == WM_NCHITTEST)
    return HTTRANSPARENT;
  if (msg == WM_NCDESTROY)
    RemoveWindowSubclass(child, videoInput, id);
  return DefSubclassProc(child, msg, w, l);
}
struct Surface : Device {
  HWND child = nullptr;
  RECT rect{};
  com_ptr<IDXGISwapChain1> chain;
  unsigned width = 0, height = 0;
  explicit Surface(HWND parent) {
    child = CreateWindowExW(WS_EX_TRANSPARENT, L"STATIC", L"",
                            WS_CHILD | WS_CLIPSIBLINGS, 0, 0, 1, 1, parent,
                            nullptr, GetModuleHandleW(nullptr), nullptr);
    if (!child)
      throw_last_error();
    if (!SetWindowSubclass(child, videoInput, 1, 0)) {
      DestroyWindow(child);
      throw_last_error();
    }
  }
  ~Surface() {
    if (IsWindow(child))
      DestroyWindow(child);
  }
  void position() {
    if (!width || !height)
      return;
    int w = rect.right, h = rect.bottom;
    double scale = std::min(double(w) / width, double(h) / height);
    int dx = int(width * scale), dy = int(height * scale);
    SetWindowPos(child, HWND_TOP, rect.left + (w - dx) / 2,
                 rect.top + (h - dy) / 2, dx, dy,
                 SWP_NOACTIVATE | SWP_SHOWWINDOW);
  }
  void present(const uint8_t *pixels, unsigned w, unsigned h,
               ID3D11Texture2D *gpu = nullptr) {
    if (gpu) {
      com_ptr<ID3D11Device> owner;
      gpu->GetDevice(owner.put());
      if (owner.get() != device.get()) {
        chain = nullptr;
        width = height = 0;
        context = nullptr;
        device = owner;
        device->GetImmediateContext(context.put());
      }
    }
    if (w != width || h != height) {
      if (chain) {
        check_hresult(chain->ResizeBuffers(0, w, h, DXGI_FORMAT_UNKNOWN, 0));
      } else {
        com_ptr<IDXGIAdapter> outputAdapter;
        check_hresult(
            device.as<IDXGIDevice>()->GetAdapter(outputAdapter.put()));
        com_ptr<IDXGIFactory2> factory;
        check_hresult(outputAdapter->GetParent(__uuidof(IDXGIFactory2),
                                               factory.put_void()));
        DXGI_SWAP_CHAIN_DESC1 desc{};
        desc.Width = w;
        desc.Height = h;
        desc.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
        desc.SampleDesc.Count = 1;
        desc.BufferUsage = DXGI_USAGE_RENDER_TARGET_OUTPUT;
        desc.BufferCount = 2;
        desc.SwapEffect = DXGI_SWAP_EFFECT_FLIP_DISCARD;
        desc.Scaling = DXGI_SCALING_STRETCH;
        check_hresult(factory->CreateSwapChainForHwnd(
            device.get(), child, &desc, nullptr, nullptr, chain.put()));
      }
      width = w;
      height = h;
      position();
    }
    com_ptr<ID3D11Texture2D> texture;
    check_hresult(
        chain->GetBuffer(0, __uuidof(ID3D11Texture2D), texture.put_void()));
    if (gpu)
      context->CopyResource(texture.get(), gpu);
    else
      context->UpdateSubresource(texture.get(), 0, nullptr, pixels, w * 4, 0);
    auto hr = chain->Present(0, DXGI_PRESENT_DO_NOT_WAIT);
    if (hr == S_OK)
      ++submitted;
    else if (hr == DXGI_ERROR_WAS_STILL_DRAWING || hr == DXGI_STATUS_OCCLUDED)
      ++missed;
    else
      check_hresult(hr);
  }
};

static std::unique_ptr<Surface> surface;
static HWND parentWindow = nullptr;
static RECT bounds{};
static Surface *currentSurface() {
  if (!surface && parentWindow && IsWindow(parentWindow)) {
    surface = std::make_unique<Surface>(parentWindow);
    surface->rect = bounds;
  }
  return surface.get();
}
extern "C" void tk_viewport(void *parent, double x, double y, double w,
                            double h) {
  try {
    if (w <= 0 || h <= 0) {
      parentWindow = nullptr;
      surface.reset();
      return;
    }
    HWND hwnd = static_cast<HWND>(parent);
    parentWindow = hwnd;
    double dpi = GetDpiForWindow(hwnd) / 96.;
    bounds = {LONG(x * dpi), LONG(y * dpi), LONG(w * dpi), LONG(h * dpi)};
    if (currentSurface()) {
      surface->rect = bounds;
      surface->position();
    }
  } catch (...) {
    ++errors;
    surface.reset();
  }
}
extern "C" void tk_render(void *, const uint8_t *pixels, unsigned w,
                          unsigned h) {
  try {
    if (currentSurface())
      surface->present(pixels, w, h);
  } catch (...) {
    ++errors;
    surface.reset();
  }
}

extern "C" void tk_render_picture(void *handle, unsigned w, unsigned h) {
  try {
    if (handle && currentSurface()) {
      auto &lease = *static_cast<std::shared_ptr<PictureLease> *>(handle);
      surface->present(nullptr, w, h, lease->texture.get());
    }
  } catch (...) {
    ++errors;
    surface.reset();
  }
}

// Rust passes two zeroed buffers. COM interfaces stay on this worker.
extern "C" int tk_network(unsigned index, char *label, char *key, size_t cap) {
  MIB_IF_ROW2 row{};
  row.InterfaceIndex = index;
  if (GetIfEntry2(&row) != NO_ERROR ||
      !row.InterfaceAndOperStatusFlags.HardwareInterface ||
      (row.Type != IF_TYPE_ETHERNET_CSMACD && row.Type != IF_TYPE_IEEE80211))
    return 0;
  auto title = to_string(row.Alias);
  const auto hr = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
  if (SUCCEEDED(hr) || hr == RPC_E_CHANGED_MODE) {
    try {
      com_ptr<INetworkListManager> manager;
      check_hresult(CoCreateInstance(CLSID_NetworkListManager, nullptr,
                                     CLSCTX_ALL, IID_PPV_ARGS(manager.put())));
      com_ptr<IEnumNetworkConnections> connections;
      check_hresult(manager->GetNetworkConnections(connections.put()));
      com_ptr<INetworkConnection> connection;
      ULONG count;
      while (connections->Next(1, connection.put(), &count) == S_OK) {
        GUID adapter{}, id{};
        com_ptr<INetwork> network;
        if (SUCCEEDED(connection->GetAdapterId(&adapter)) &&
            adapter == row.InterfaceGuid &&
            SUCCEEDED(connection->GetNetwork(network.put())) &&
            SUCCEEDED(network->GetNetworkId(&id)) && id != GUID_NULL) {
          wchar_t guid[40]{};
          StringFromGUID2(id, guid, 40);
          strcpy_s(key, cap, to_string(guid).c_str());
          BSTR name = nullptr;
          if (SUCCEEDED(network->GetName(&name)) && name) {
            title = to_string(name);
            SysFreeString(name);
          }
          break;
        }
        connection = nullptr;
      }
    } catch (...) {
    }
    if (SUCCEEDED(hr))
      CoUninitialize();
  }
  strcpy_s(label, cap, title.size() < cap ? title.c_str() : "LAN");
  MIB_IPFORWARD_TABLE2 *routes = nullptr;
  unsigned best = UINT_MAX, selected = 0;
  if (GetIpForwardTable2(AF_INET, &routes) == NO_ERROR) {
    for (ULONG i = 0; i < routes->NumEntries; i++) {
      auto &route = routes->Table[i];
      if (route.DestinationPrefix.PrefixLength)
        continue;
      MIB_IPINTERFACE_ROW nic{};
      nic.Family = AF_INET;
      nic.InterfaceIndex = route.InterfaceIndex;
      if (GetIpInterfaceEntry(&nic) != NO_ERROR)
        continue;
      auto cost = route.Metric + nic.Metric;
      if (cost < best) {
        best = cost;
        selected = route.InterfaceIndex;
      } else if (cost == best)
        selected = 0;
    }
    FreeMibTable(routes);
  }
  return selected == index ? 2 : 1;
}
extern "C" void tk_computer(char *label, size_t cap) {
  wchar_t name[MAX_COMPUTERNAME_LENGTH + 1]{};
  DWORD len = ARRAYSIZE(name);
  if (GetComputerNameW(name, &len))
    strcpy_s(label, cap, to_string(name).c_str());
}

#include <wtsapi32.h>

#include <mmsystem.h>
static std::atomic_uint suspended{0}, generation{0};
extern "C" void tk_changed();
static void suspension(unsigned bit, bool active) {
  if (active)
    suspended.fetch_or(bit | 4);
  else
    suspended.fetch_and(~bit);
  ++generation;
  tk_changed();
}
// Attached once on the thread that owns the main HWND. No borrowed pointers.
static LRESULT CALLBACK lifecycle(HWND window, UINT msg, WPARAM w, LPARAM l,
                                  UINT_PTR id, DWORD_PTR) {
  if (msg == WM_WTSSESSION_CHANGE) {
    if (w == WTS_SESSION_LOCK || w == WTS_SESSION_UNLOCK)
      suspension(1, w == WTS_SESSION_LOCK);
    if (w == WTS_CONSOLE_DISCONNECT || w == WTS_CONSOLE_CONNECT)
      suspension(8, w == WTS_CONSOLE_DISCONNECT);
  }
  if (msg == WM_POWERBROADCAST) {
    if (w == PBT_APMSUSPEND)
      suspension(2, true);
    if (w == PBT_APMRESUMEAUTOMATIC || w == PBT_APMRESUMESUSPEND)
      suspension(2, false);
  }
  if (msg == WM_NCDESTROY) {
    WTSUnRegisterSessionNotification(window);
    RemoveWindowSubclass(window, lifecycle, id);
  }
  return DefSubclassProc(window, msg, w, l);
}
static HANDLE networkEvents = nullptr;

extern "C" unsigned tk_generation() { return generation.load(); }
static void CALLBACK networkChange(void *, PMIB_UNICASTIPADDRESS_ROW,
                                   MIB_NOTIFICATION_TYPE) {
  ++generation;
  tk_changed();
}
extern "C" void tk_unwatch() {
  if (networkEvents)
    CancelMibChangeNotify2(networkEvents);
  networkEvents = nullptr;
}
extern "C" bool tk_watch(void *ptr) {
  if (NotifyUnicastIpAddressChange(AF_INET, networkChange, nullptr, FALSE,
                                   &networkEvents) != NO_ERROR)
    return false;
  HWND window = static_cast<HWND>(ptr);
  if (!SetWindowSubclass(window, lifecycle, 1, 0) ||
      !WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION))
    return false;
  LPWSTR info = nullptr;
  DWORD size = 0;
  if (WTSQuerySessionInformationW(WTS_CURRENT_SERVER_HANDLE,
                                  WTS_CURRENT_SESSION, WTSSessionInfoEx, &info,
                                  &size)) {
    auto data = reinterpret_cast<WTSINFOEXW *>(info);
    if (size >= sizeof(*data) && data->Level == 1 &&
        data->Data.WTSInfoExLevel1.SessionFlags == WTS_SESSIONSTATE_LOCK)
      suspension(1, true);
    WTSFreeMemory(info);
  }
  return true;
}
extern "C" bool tk_suspended() { return suspended.fetch_and(~4u) != 0; }
extern "C" void tk_chime(bool joined) {
  PlaySoundW(joined ? L"SystemAsterisk" : L"SystemExclamation", nullptr,
             SND_ALIAS | SND_ASYNC | SND_NODEFAULT);
}
extern "C" unsigned tk_language() {
  auto lang = PRIMARYLANGID(GetUserDefaultUILanguage());
  return lang == LANG_POLISH ? 1 : lang == LANG_JAPANESE ? 2 : 0;
}
