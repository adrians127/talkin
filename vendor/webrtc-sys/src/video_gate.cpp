// Talkin additions to LiveKit, Apache-2.0.
#include "livekit/video_gate.h"
#include "api/make_ref_counted.h"
#include "api/video_codecs/video_encoder_factory_template_open_h264_adapter.h"
#include "livekit/passthrough_video_encoder.h"
#include "livekit/video_frame_buffer.h"
#include "modules/video_coding/include/video_error_codes.h"

#ifdef __APPLE__
#include "livekit/objc_video_factory.h"
#else
extern "C" void *tk_decoder(int);
extern "C" void tk_decoder_free(void *);
extern "C" int tk_decode(void *, const uint8_t *, size_t, void **, int *,
                         int *);
extern "C" void tk_picture_free(void *);
#endif

namespace livekit_ffi {
using namespace webrtc;

std::vector<SdpVideoFormat> talkin_formats() {
#ifdef __APPLE__
  return {SdpVideoFormat("H264", {{"profile-level-id", "42e034"},
                                  {"packetization-mode", "1"},
                                  {"level-asymmetry-allowed", "1"}})};
#else
  return {SdpVideoFormat(
              "AV1", {{"profile", "0"}, {"level-idx", "14"}, {"tier", "0"}}),
          SdpVideoFormat("H265", {{"profile-id", "1"},
                                  {"tier-flag", "0"},
                                  {"level-id", "156"},
                                  {"tx-mode", "SRST"}}),
          SdpVideoFormat("H264", {{"profile-level-id", "42e034"},
                                  {"packetization-mode", "1"},
                                  {"level-asymmetry-allowed", "1"}})};
#endif
}

static int id(const SdpVideoFormat &f) {
  return f.name == "H264" ? 1 : f.name == "H265" ? 2 : f.name == "AV1" ? 4 : 0;
}

// Native access units already passed through NVENC on the capture thread.
// Only the explicit CPU epoch can construct OpenH264 or submit raw input.
class Sender final : public webrtc::VideoEncoder, private EncodedImageCallback {
public:
  std::shared_ptr<VideoGate> gate;
  Environment env;
  SdpVideoFormat fmt;
  std::weak_ptr<VideoEpoch> active;
  std::unique_ptr<webrtc::VideoEncoder> inner;
  EncodedImageCallback *cb = nullptr;
  VideoCodec codec;
  std::optional<Settings> settings;
  std::optional<RateControlParameters> rates;
  Sender(std::shared_ptr<VideoGate> g, const Environment &e,
         const SdpVideoFormat &f)
      : gate(g), env(e), fmt(f) {}
  ~Sender() override { Release(); }
  int32_t InitEncode(const VideoCodec *c, const Settings &s) override {
    Release();
    codec = *c;
    settings.emplace(s);
    return 0;
  }
  int32_t RegisterEncodeCompleteCallback(EncodedImageCallback *c) override {
    cb = c;
    return inner ? inner->RegisterEncodeCompleteCallback(c ? this : nullptr)
                 : 0;
  }
  Result OnEncodedImage(const EncodedImage &image,
                        const webrtc::CodecSpecificInfo *info) override {
    auto epoch = active.lock();
    if (!epoch || gate->load() != epoch || !cb)
      return Result(Result::OK);
    auto result = cb->OnEncodedImage(image, info);
    if (result.error == Result::OK)
      epoch->status.fetch_add(32);
    return result;
  }
  void OnFrameDropped(uint32_t ts, int layer, bool end) override {
    if (cb && active.lock() == gate->load())
      cb->OnFrameDropped(ts, layer, end);
  }
  int32_t Release() override {
    if (inner)
      inner->Release();
    inner.reset();
    active.reset();
    return 0;
  }
  void SetRates(const RateControlParameters &r) override {
    rates = r;
    if (inner)
      inner->SetRates(r);
  }
  EncoderInfo GetEncoderInfo() const override {
    EncoderInfo i;
    bool cpu = gate->load()->send == 8;
#ifdef __APPLE__
    i.implementation_name = cpu ? "OpenH264" : "VideoToolbox";
#else
    i.implementation_name = cpu ? "OpenH264" : "NVENC";
#endif
    i.is_hardware_accelerated = !cpu;
    i.supports_native_handle = true;
    i.has_trusted_rate_controller = !cpu;
    i.scaling_settings = ScalingSettings::kOff;
    i.preferred_pixel_formats = {cpu ? webrtc::VideoFrameBuffer::Type::kI420
                                     : webrtc::VideoFrameBuffer::Type::kNative};
    return i;
  }
  int32_t Encode(const webrtc::VideoFrame &f,
                 const std::vector<VideoFrameType> *types) override {
    auto epoch = gate->load();
    bool cpu = epoch->send == 8;
    if (f.timestamp_us() < epoch->since || !epoch->send ||
        !((cpu ? 1 : epoch->send) & id(fmt)) || !settings || !cb ||
        (cpu ? f.width() > 1920 || f.height() > 1080 ||
#ifdef _WIN32
                   f.video_frame_buffer()->type() !=
                       webrtc::VideoFrameBuffer::Type::kI420
#else
                   false
#endif
             : f.video_frame_buffer()->type() !=
                   webrtc::VideoFrameBuffer::Type::kNative))
      return 0;
    if (active.lock() != epoch) {
      Release();
      inner = cpu ? OpenH264EncoderTemplateAdapter::CreateEncoder(env, fmt)
#ifdef __APPLE__
                  : CreateObjCVideoEncoderFactory()->Create(env, fmt);
#else
                  : PassthroughVideoEncoderFactory().Create(env, fmt);
#endif
      if (!inner || inner->InitEncode(&codec, *settings) != 0) {
        epoch->status |= 1;
        return 0;
      }
      inner->RegisterEncodeCompleteCallback(this);
      if (rates)
        inner->SetRates(*rates);
      active = epoch;
    }
    if (inner->Encode(f, types) < 0)
      epoch->status |= 1;

    return 0;
  }
};

#ifdef _WIN32
class Picture : public webrtc::VideoFrameBuffer {
public:
  void *handle;
  int w, h;
  std::weak_ptr<VideoEpoch> epoch;
  bool preview = false;
  Picture(void *p, int x, int y, const std::shared_ptr<VideoEpoch> &e)
      : handle(p), w(x), h(y), epoch(e) {}
  ~Picture() override { tk_picture_free(handle); }
  Type type() const override { return Type::kNative; }
  int width() const override { return w; }
  int height() const override { return h; }
  scoped_refptr<I420BufferInterface> ToI420() override {
    if (auto e = epoch.lock())
      e->status |= 16;
    return nullptr;
  }
};

extern "C" void tk_picture_size(void *, int *, int *);
std::unique_ptr<VideoFrameBuffer>
new_native_buffer_from_platform_image_buffer(void *p) {
  int w = 0, h = 0;
  tk_picture_size(p, &w, &h);
  auto image = make_ref_counted<Picture>(p, w, h, nullptr);
  image->preview = true;
  return std::make_unique<VideoFrameBuffer>(std::move(image));
}
void *native_buffer_to_platform_image_buffer(
    const std::unique_ptr<VideoFrameBuffer> &) {
  return nullptr;
}

extern "C" void *tk_picture(const livekit_ffi::VideoFrameBuffer *buffer) {
  auto p = dynamic_cast<Picture *>(buffer->get().get());
  return p && (p->preview || !p->epoch.expired()) ? p->handle : nullptr;
}

#endif
class Receiver final : public webrtc::VideoDecoder,
                       private DecodedImageCallback {
public:
  std::shared_ptr<VideoGate> gate;
  int codec;
  Settings settings;
  DecodedImageCallback *cb = nullptr;
  std::weak_ptr<VideoEpoch> active;
  std::weak_ptr<void> hardware;
  std::unique_ptr<webrtc::VideoDecoder> cpu;
  Environment env;
  SdpVideoFormat fmt;
  Receiver(std::shared_ptr<VideoGate> g, const Environment &env,
           const SdpVideoFormat &f)
      : gate(g), codec(id(f)), env(env), fmt(f) {}
  int32_t Decoded(webrtc::VideoFrame &f) override {
    auto e = active.lock();
    if (!e || gate->load() != e || !cb)
      return 0;
    if (e->receive == 8 && (f.width() > 1920 || f.height() > 1080)) {
      e->status |= 2;
      return 0;
    }
    e->status.fetch_add(32);
    return cb->Decoded(f);
  }
  void Decoded(webrtc::VideoFrame &f, std::optional<int32_t>,
               std::optional<uint8_t>) override {
    Decoded(f);
  }
  ~Receiver() override { Release(); }
  bool Configure(const Settings &s) override {
    settings = s;
    return true;
  }
  int32_t RegisterDecodeCompleteCallback(DecodedImageCallback *c) override {
    cb = c;
    return 0;
  }
  int32_t Release() override {
    if (cpu)
      cpu->Release();
    cpu.reset();
    hardware.reset();
    active.reset();
    return 0;
  }
  DecoderInfo GetDecoderInfo() const override {
    bool hw = gate->load()->receive != 8;
#ifdef __APPLE__
    return {hw ? "VideoToolbox" : "FFmpeg", hw};
#else
    return {hw ? "NVDEC" : "FFmpeg", hw};
#endif
  }
  int32_t Decode(const EncodedImage &image, int64_t time) override {
    auto e = gate->load();
    bool software = e->receive == 8;
    if (e->ssrc && (image.PacketInfos().empty() ||
                    image.PacketInfos().begin()->ssrc() != e->ssrc))
      return WEBRTC_VIDEO_CODEC_NO_OUTPUT;
    if (!cb || !e->receive || !((software ? 1 : e->receive) & codec) ||
        (e->status & 2))
      return WEBRTC_VIDEO_CODEC_NO_OUTPUT;
    if (software &&
        (image._encodedWidth > 1920 || image._encodedHeight > 1080 ||
         (image.IsKey() && (!image._encodedWidth || !image._encodedHeight))))
      return WEBRTC_VIDEO_CODEC_ERROR;
    if (active.lock() != e) {
      if (!image.IsKey())
        return WEBRTC_VIDEO_CODEC_ERROR;
      Release();
      if (software) {
        cpu = H264Decoder::Create();
      } else {
#ifdef __APPLE__
        cpu = CreateObjCVideoDecoderFactory()->Create(env, fmt);
#else
        std::lock_guard guard(e->lock);
        void *decoder = tk_decoder(codec);
        if (!decoder) {
          e->status |= 2;
          return WEBRTC_VIDEO_CODEC_ERROR;
        }
        e->decoder = std::shared_ptr<void>(decoder, tk_decoder_free);
        hardware = e->decoder;
#endif
      }
      if (hardware.expired() && (!cpu || !cpu->Configure(settings))) {
        e->status |= 2;
        return WEBRTC_VIDEO_CODEC_ERROR;
      }
      if (cpu)
        cpu->RegisterDecodeCompleteCallback(this);
      active = e;
    }
    if (cpu)
      return cpu->Decode(image, time);
#ifdef _WIN32
    int w = 0, h = 0;
    void *p = nullptr;
    auto lease = hardware.lock();
    if (!lease) {
      active.reset();
      return WEBRTC_VIDEO_CODEC_ERROR;
    }
    auto r = tk_decode(lease.get(), image.data(), image.size(), &p, &w, &h);
    if (r < 0) {
      e->status |= 2;
      return WEBRTC_VIDEO_CODEC_ERROR;
    }
    if (!p)
      return WEBRTC_VIDEO_CODEC_NO_OUTPUT;
    auto frame =
        webrtc::VideoFrame::Builder()
            .set_video_frame_buffer(make_ref_counted<Picture>(p, w, h, e))
            .set_rtp_timestamp(image.RtpTimestamp())
            .build();
    if (gate->load() == e) {
      e->status.fetch_add(32);
      cb->Decoded(frame);
    }
#endif
    return 0;
  }
};
std::unique_ptr<webrtc::VideoEncoder>
talkin_encoder(std::shared_ptr<VideoGate> g, const Environment &env,
               const SdpVideoFormat &f) {
  return std::make_unique<Sender>(g, env, f);
}
std::unique_ptr<webrtc::VideoDecoder>
talkin_decoder(std::shared_ptr<VideoGate> g, const Environment &env,
               const SdpVideoFormat &f) {
  return std::make_unique<Receiver>(g, env, f);
}
} // namespace livekit_ffi
