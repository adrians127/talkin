// Standalone WGC -> NVENC -> NVDEC -> Present smoke test. No network.
// The only possible source is the process-owned synthetic pattern window.
#define TALKIN_WINDOW_TEST
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <cstdio>
static HWND patternWindow = nullptr;
#include "media.cpp"
extern "C" void *tk_decoder(int);
extern "C" void tk_decoder_free(void *);
extern "C" void tk_picture_free(void *);
extern "C" int tk_decode(void *, const uint8_t *, size_t, void **, int *,
                         int *);

extern "C" void tk_changed() {}
int main() {
  setvbuf(stdout, nullptr, _IONBF, 0);
  SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
  auto makeWindow = [](int x) {
    return CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, L"STATIC", L"",
                           WS_POPUP | WS_VISIBLE, x, 40, 1280, 720, nullptr,
                           nullptr, GetModuleHandleW(nullptr), nullptr);
  };
  patternWindow = makeWindow(40);
  HWND output = makeWindow(700);
  if (!patternWindow || !output)
    return 1;
  for (int codec : {4, 2, 1}) {
    printf("Start %d\n", codec);
    auto start = submitted.load();
    std::unique_ptr<void, decltype(&tk_decoder_free)> decoder(tk_decoder(codec),
                                                              tk_decoder_free);
    std::unique_ptr<void, decltype(&tk_decoder_free)> scaledDecoder(
        tk_decoder(codec), tk_decoder_free);
    if (!decoder || !scaledDecoder)
      return 2;
    std::unique_ptr<void, decltype(&tk_stop)> capture(
        tk_start(reinterpret_cast<uint64_t>(MonitorFromWindow(
                     patternWindow, MONITOR_DEFAULTTONEAREST)),
                 0, 120, nullptr, [](const void *) { return false; }),
        tk_stop);
    if (!capture)
      return 3;
    tk_viewport(output, 0, 0, 400, 225);
    int count = 0;
    for (int i = 0; i < 100 && count < 18; i++) {
      MSG msg{};
      while (PeekMessageW(&msg, nullptr, 0, 0, PM_REMOVE)) {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
      }
      if (count < 15) {
        auto dc = GetDC(patternWindow);
        RECT rect{0, 0, 1280, 720};
        auto brush = CreateSolidBrush(RGB(32 + i, 100, 180));
        FillRect(dc, &rect, brush);
        DeleteObject(brush);
        char label[32];
        sprintf_s(label, "Talkin test %d", i);
        TextOutA(dc, i * 3, 40, label, int(strlen(label)));
        ReleaseDC(patternWindow, dc);
      }
      const uint8_t *data = nullptr;
      unsigned w = 0, h = 0, size = 0;
      int k = tk_poll(capture.get(), &data, &w, &h, &size, false);
      if (k < 0) {
        printf("poll failed %d\n", k);
        return 4;
      }
      if (!k)
        continue;
      void *pic = nullptr;
      int x = 0, y = 0;
      auto preview = tk_preview(capture.get());
      if (!preview)
        return 7;
      tk_render_picture(preview, w, h);
      tk_picture_free(preview);
      if (tk_encode_view(capture.get(), 1, codec, 360, 60, true, count == 16,
                         4000000, &data, &size, &w, &h) < 1 ||
          w != 640 || h != 360) {
        printf("encode failed %ux%u\n", w, h);
        return 8;
      }
      if (tk_decode(scaledDecoder.get(), data, size, &pic, &x, &y) != 1 ||
          x != 640 || y != 360)
        return 9;
      tk_picture_free(pic);
      pic = nullptr;
      if (tk_encode_view(capture.get(), 2, codec, 1440, 120, true, count == 16,
                         8000000, &data, &size, &w, &h) < 1 ||
          w != 1280 || h != 720)
        return 10;
      int r = tk_decode(decoder.get(), data, size, &pic, &x, &y);
      if (r != 1 || x != 1280 || y != 720) {
        printf("decode=%d %dx%d\n", r, x, y);
        return 5;
      }
      if (count == 10)
        tk_viewport(output, 0, 0, 320, 240);
      tk_render_picture(pic, w, h);
      tk_picture_free(pic);
      count++;
    }
    tk_viewport(output, 0, 0, 0, 0);
    printf("codec=%d decoded=%d submitted=%llu readbacks=%llu errors=%llu\n",
           codec, count, submitted.load() - start, readbacks.load(),
           errors.load());
    if (submitted.load() == start || errors || readbacks || count < 15)
      return 6;
  }
  DestroyWindow(patternWindow);
  DestroyWindow(output);
}
