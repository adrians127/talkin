#include "encoder.h"
#include <cstdio>
extern "C" void *tk_decoder(int);
extern "C" void tk_decoder_free(void *);
extern "C" void tk_picture_free(void *);
extern "C" int tk_decode(void *, const uint8_t *, size_t, void **, int *,
                         int *);

// Synthetic input only. Never open a display or an audio device.
struct Pattern : Device {
  Encoder encoder;
  com_ptr<ID3D11Texture2D> input;
  com_ptr<ID3D11RenderTargetView> view;
  com_ptr<ID3D11DeviceContext1> draw;
  Pattern(int codec, UINT fps, HMONITOR monitor = nullptr) : Device(true, monitor) {
    input = texture(2560, 1440, DXGI_FORMAT_B8G8R8A8_UNORM,
                    D3D11_BIND_RENDER_TARGET);
    check_hresult(
        device->CreateRenderTargetView(input.get(), nullptr, view.put()));
    draw = context.as<ID3D11DeviceContext1>();
    encoder.start(*this, 2560, 1440, codec, fps);
  }
  bool next(bool key, UINT bitrate) {
    // Match the eight-phase luma stripe used by the v1 CPU loopback.
    constexpr float gray = (200.f - 16.f) / 219.f;
    const float black[] = {0, 0, 0, 1};
    const float color[] = {gray, gray, gray, 1};
    LONG y = LONG(encoder.index % 8) * 180;
    D3D11_RECT stripe{0, y, 2560, y + 180};
    context->ClearRenderTargetView(view.get(), black);
    draw->ClearView(view.get(), color, &stripe, 1);
    return encoder.encode(input.get(), key, bitrate);
  }
};
extern "C" void *tk_pattern(int codec, unsigned fps) {
  try {
    return new Pattern(codec, fps);
  } catch (...) {
    return nullptr;
  }
}
extern "C" void tk_pattern_free(void *handle) {
  delete static_cast<Pattern *>(handle);
}
extern "C" int tk_pattern_frame(void *handle, bool key, unsigned rate,
                                const uint8_t **bytes, unsigned *size) {
  try {
    auto &p = *static_cast<Pattern *>(handle);
    auto k = p.next(key, rate);
    *bytes = p.encoder.bytes.data();
    *size = unsigned(p.encoder.bytes.size());
    return k ? 2 : 1;
  } catch (...) {
    return -1;
  }
}
extern "C" unsigned tk_gpu_probe(unsigned codec, uint64_t monitor) {
  unsigned result = 0;
  try {
    std::unique_ptr<void, decltype(&tk_decoder_free)> d(tk_decoder(codec),
                                                        tk_decoder_free);
    // A card can decode a codec without being able to encode it.
    // Validate decode-only candidates again on the first received keyframe.
    result = d ? 2 : 0;
    Pattern p(codec, 120, reinterpret_cast<HMONITOR>(monitor));
    for (int i = 0; i < 4; i++) {
      bool key = p.next(i == 2, i < 2 ? 20000000 : 16000000);
      auto &b = p.encoder.bytes;
      if ((i % 2 == 0 && !key) || b.empty())
        return 0;
      result = 1;
      if (!d)
        return result;
      void *pic = nullptr;
      int w = 0, h = 0;
      auto r = tk_decode(d.get(), b.data(), b.size(), &pic, &w, &h);
      tk_picture_free(pic);
      if (r != 1 || w != 2560 || h != 1440)
        return result;
    }
    return 3;
  } catch (...) {
    return result;
  }
}
#ifdef TALKIN_PROBE
int main() {
  for (int id : {1, 2, 4}) {
    printf("Codec %d\n", id);
    try {
      Pattern p(id, 120);
      auto d = tk_decoder(id);
      if (!d) {
        puts("Decoder init failed");
        continue;
      }
      for (int i = 0; i < 4; i++) {
        auto k = p.next(i == 2, i < 2 ? 20000000 : 16000000);
        auto &b = p.encoder.bytes;
        void *pic = nullptr;
        int w = 0, h = 0;
        int r = tk_decode(d, b.data(), b.size(), &pic, &w, &h);
        printf("key=%d bytes=%zu decode=%d %dx%d\n", k, b.size(), r, w, h);
        tk_picture_free(pic);
      }
      tk_decoder_free(d);
    } catch (int e) {
      printf("NV error %d\n", e);
    } catch (winrt::hresult_error &e) {
      printf("HRESULT %x\n", int(e.code()));
    }
  }
}
#endif
