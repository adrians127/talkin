#pragma once
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <algorithm>
#include <array>
#include <d3d11_4.h>
#include <dxgi1_2.h>
#include <memory>
#include <vector>
#include <windows.h>
#include <winrt/base.h>
using winrt::check_hresult;
using winrt::com_ptr;

struct Driver {
  HMODULE dll;
  explicit Driver(const wchar_t *name)
      : dll(LoadLibraryExW(name, nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32)) {
    if (!dll)
      winrt::throw_last_error();
  }
  Driver(const Driver &) = delete;
  ~Driver() { FreeLibrary(dll); }
  template <class T> T *get(const char *name) {
    auto fn = GetProcAddress(dll, name);
    if (!fn)
      winrt::throw_last_error();
    return reinterpret_cast<T *>(fn);
  }
};
struct Device {
  com_ptr<IDXGIAdapter1> adapter;
  com_ptr<ID3D11Device> device;
  com_ptr<ID3D11DeviceContext> context;
  LUID luid{};
  explicit Device(bool nvidia = false, HMONITOR monitor = nullptr) {
    if (nvidia || monitor) {
      com_ptr<IDXGIFactory1> factory;
      check_hresult(
          CreateDXGIFactory1(__uuidof(IDXGIFactory1), factory.put_void()));
      for (UINT i = 0;; i++) {
        com_ptr<IDXGIAdapter1> a;
        check_hresult(factory->EnumAdapters1(i, a.put()));
        DXGI_ADAPTER_DESC1 desc{};
        check_hresult(a->GetDesc1(&desc));
        if (nvidia && desc.VendorId != 0x10de)
          continue;
        bool found = !monitor;
        for (UINT j = 0; !found; j++) {
          com_ptr<IDXGIOutput> out;
          if (FAILED(a->EnumOutputs(j, out.put())))
            break;
          DXGI_OUTPUT_DESC d{};
          check_hresult(out->GetDesc(&d));
          found = d.Monitor == monitor;
        }
        if (found) {
          adapter = a;
          luid = desc.AdapterLuid;
          break;
        }
      }
    }
    check_hresult(D3D11CreateDevice(
        adapter.get(),
        adapter ? D3D_DRIVER_TYPE_UNKNOWN : D3D_DRIVER_TYPE_HARDWARE, nullptr,
        D3D11_CREATE_DEVICE_BGRA_SUPPORT |
            (nvidia || monitor ? D3D11_CREATE_DEVICE_VIDEO_SUPPORT : 0),
        nullptr, 0, D3D11_SDK_VERSION, device.put(), nullptr, context.put()));
    if (nvidia || monitor)
      context.as<ID3D11Multithread>()->SetMultithreadProtected(true);
  }
  com_ptr<ID3D11Texture2D> texture(UINT w, UINT h, DXGI_FORMAT format,
                                   UINT bind) {
    D3D11_TEXTURE2D_DESC desc{};
    desc.Width = w;
    desc.Height = h;
    desc.Format = format;
    desc.ArraySize = desc.MipLevels = desc.SampleDesc.Count = 1;
    desc.BindFlags = bind;
    com_ptr<ID3D11Texture2D> t;
    check_hresult(device->CreateTexture2D(&desc, nullptr, t.put()));
    return t;
  }
};
struct PictureLease {
  com_ptr<ID3D11Texture2D> texture;
};
