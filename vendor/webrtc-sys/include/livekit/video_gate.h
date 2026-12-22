#pragma once
#include "api/environment/environment.h"
#include "api/video_codecs/sdp_video_format.h"
#include "api/video_codecs/video_decoder.h"
#include "api/video_codecs/video_encoder.h"
#include "rtc_base/time_utils.h"
#include <atomic>
#include <memory>
#include <mutex>

namespace livekit_ffi {
// Replacing the epoch revokes both directions. A decode already in flight
// holds the old resources only until its callback returns.
struct VideoEpoch {
  const int64_t since = webrtc::TimeMicros();
  uint8_t send = 0, receive = 0;
  // Bits 0/1 indicate send/receive failure, bit 4 flags ToI420.
  // The upper 27 bits count successful frames in this epoch.
  std::atomic_uint32_t status{0};
  uint32_t ssrc = 0;
  std::mutex lock;
  std::shared_ptr<void> decoder;
};
struct VideoGate {
  std::shared_ptr<VideoEpoch> current = std::make_shared<VideoEpoch>();
  std::shared_ptr<VideoEpoch> load() const {
    return std::atomic_load(&current);
  }
  void reset(uint8_t send, uint8_t receive, uint32_t ssrc) {
    auto epoch = std::make_shared<VideoEpoch>();
    epoch->send = send;
    epoch->ssrc = ssrc;
    epoch->receive = receive;
    std::atomic_store(&current, epoch);
  }
};
#ifdef _WIN32
std::vector<webrtc::SdpVideoFormat> talkin_formats();
std::unique_ptr<webrtc::VideoEncoder>
talkin_encoder(std::shared_ptr<VideoGate>, const webrtc::Environment &,
               const webrtc::SdpVideoFormat &);
std::unique_ptr<webrtc::VideoDecoder>
talkin_decoder(std::shared_ptr<VideoGate>, const webrtc::Environment &,
               const webrtc::SdpVideoFormat &);
#endif
} // namespace livekit_ffi
