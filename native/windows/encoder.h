#pragma once
#include "device.h"

#include "../../vendor/ffnvcodec/nvEncodeAPI.h"

struct Encoder {
  Driver driver{L"nvEncodeAPI64.dll"};
  NV_ENCODE_API_FUNCTION_LIST api{NV_ENCODE_API_FUNCTION_LIST_VER};
  NV_ENC_INITIALIZE_PARAMS init{NV_ENC_INITIALIZE_PARAMS_VER};
  NV_ENC_CONFIG config{NV_ENC_CONFIG_VER};
  void *session = nullptr;
  void *registered = nullptr;
  void *output = nullptr;
  com_ptr<ID3D11VideoDevice> device;
  com_ptr<ID3D11VideoContext> context;
  com_ptr<ID3D11VideoProcessorEnumerator> formats;
  com_ptr<ID3D11VideoProcessor> processor;
  com_ptr<ID3D11Texture2D> nv12;
  com_ptr<ID3D11VideoProcessorOutputView> view;
  std::vector<uint8_t> bytes;
  UINT width = 0, height = 0;
  uint64_t index = 0;
  static void check(NVENCSTATUS status) {
    if (status != NV_ENC_SUCCESS)
      throw int(status);
  }
  // The single registered slot is reused only after synchronous lock,
  // unlock and unmap. No outstanding work can outlive the capture device.
  ~Encoder() {
    if (output)
      api.nvEncDestroyBitstreamBuffer(session, output);
    if (registered)
      api.nvEncUnregisterResource(session, registered);
    if (session)
      api.nvEncDestroyEncoder(session);
  }
  void start(Device &gpu, UINT w, UINT h, int codec, UINT fps,
             UINT target = 1440) {
    double scale =
        std::min({1., double(target) * 16. / 9. / w, double(target) / h});
    width = UINT(w * scale) & ~1u;
    height = UINT(h * scale) & ~1u;
    device = gpu.device.as<ID3D11VideoDevice>();
    context = gpu.context.as<ID3D11VideoContext>();
    D3D11_VIDEO_PROCESSOR_CONTENT_DESC desc{};
    desc.InputFrameFormat = D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE;
    desc.InputFrameRate = desc.OutputFrameRate = {fps, 1};
    desc.InputWidth = w;
    desc.InputHeight = h;
    desc.OutputWidth = width;
    desc.OutputHeight = height;
    desc.Usage = D3D11_VIDEO_USAGE_PLAYBACK_NORMAL;
    check_hresult(device->CreateVideoProcessorEnumerator(&desc, formats.put()));
    check_hresult(
        device->CreateVideoProcessor(formats.get(), 0, processor.put()));
    context->VideoProcessorSetStreamAutoProcessingMode(processor.get(), 0,
                                                       FALSE);
    context->VideoProcessorSetStreamFrameFormat(
        processor.get(), 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
    auto v = context.as<ID3D11VideoContext1>();
    v->VideoProcessorSetStreamColorSpace1(
        processor.get(), 0, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709);
    v->VideoProcessorSetOutputColorSpace1(
        processor.get(), DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709);
    nv12 =
        gpu.texture(width, height, DXGI_FORMAT_NV12, D3D11_BIND_RENDER_TARGET);
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC out{};
    out.ViewDimension = D3D11_VPOV_DIMENSION_TEXTURE2D;
    check_hresult(device->CreateVideoProcessorOutputView(
        nv12.get(), formats.get(), &out, view.put()));
    check(driver.get<decltype(NvEncodeAPICreateInstance)>(
        "NvEncodeAPICreateInstance")(&api));
    NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS open{
        NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS_VER};
    open.device = gpu.device.get();
    open.deviceType = NV_ENC_DEVICE_TYPE_DIRECTX;
    open.apiVersion = NVENCAPI_VERSION;
    check(api.nvEncOpenEncodeSessionEx(&open, &session));
    init.encodeGUID = codec == 1   ? NV_ENC_CODEC_H264_GUID
                      : codec == 2 ? NV_ENC_CODEC_HEVC_GUID
                                   : NV_ENC_CODEC_AV1_GUID;
    init.presetGUID = NV_ENC_PRESET_P2_GUID;
    init.tuningInfo = NV_ENC_TUNING_INFO_ULTRA_LOW_LATENCY;
    init.encodeWidth = init.darWidth = width;
    init.encodeHeight = init.darHeight = height;
    init.frameRateNum = fps;
    init.frameRateDen = 1;
    init.enablePTD = 1;
    NV_ENC_PRESET_CONFIG preset{NV_ENC_PRESET_CONFIG_VER};
    preset.presetCfg.version = NV_ENC_CONFIG_VER;
    check(api.nvEncGetEncodePresetConfigEx(
        session, init.encodeGUID, init.presetGUID, init.tuningInfo, &preset));
    config = preset.presetCfg;
    init.encodeConfig = &config;
    config.gopLength = fps * 2;
    config.frameIntervalP = 1;
    auto &rc = config.rcParams;
    rc.rateControlMode = NV_ENC_PARAMS_RC_CBR;
    rc.averageBitRate = 20000000;
    rc.enableLookahead = 0;
    rc.zeroReorderDelay = 1;
    auto vui = [](auto &v) {
      v.videoSignalTypePresentFlag = v.colourDescriptionPresentFlag = 1;
      v.colourPrimaries = NV_ENC_VUI_COLOR_PRIMARIES_BT709;
      v.transferCharacteristics = NV_ENC_VUI_TRANSFER_CHARACTERISTIC_BT709;
      v.colourMatrix = NV_ENC_VUI_MATRIX_COEFFS_BT709;
    };
    auto &c = config.encodeCodecConfig;
    if (codec == 1) {
      config.profileGUID = NV_ENC_H264_PROFILE_BASELINE_GUID;
      auto &p = c.h264Config;
      p.repeatSPSPPS = 1;
      p.idrPeriod = config.gopLength;
      p.level = 52;
      p.entropyCodingMode = NV_ENC_H264_ENTROPY_CODING_MODE_CAVLC;
      vui(p.h264VUIParameters);
    } else if (codec == 2) {
      config.profileGUID = NV_ENC_HEVC_PROFILE_MAIN_GUID;
      auto &p = c.hevcConfig;
      p.repeatSPSPPS = 1;
      p.idrPeriod = config.gopLength;
      p.level = 156;
      vui(p.hevcVUIParameters);
    } else {
      config.profileGUID = NV_ENC_AV1_PROFILE_MAIN_GUID;
      auto &p = c.av1Config;
      p.repeatSeqHdr = 1;
      p.idrPeriod = config.gopLength;
      p.level = NV_ENC_LEVEL_AV1_AUTOSELECT;
      p.colorPrimaries = NV_ENC_VUI_COLOR_PRIMARIES_BT709;
      p.transferCharacteristics = NV_ENC_VUI_TRANSFER_CHARACTERISTIC_BT709;
      p.matrixCoefficients = NV_ENC_VUI_MATRIX_COEFFS_BT709;
    }
    check(api.nvEncInitializeEncoder(session, &init));
    NV_ENC_REGISTER_RESOURCE reg{NV_ENC_REGISTER_RESOURCE_VER};
    reg.resourceType = NV_ENC_INPUT_RESOURCE_TYPE_DIRECTX;
    reg.resourceToRegister = nv12.get();
    reg.width = width;
    reg.height = height;
    reg.bufferFormat = NV_ENC_BUFFER_FORMAT_NV12;
    check(api.nvEncRegisterResource(session, &reg));
    registered = reg.registeredResource;
    NV_ENC_CREATE_BITSTREAM_BUFFER bs{NV_ENC_CREATE_BITSTREAM_BUFFER_VER};
    check(api.nvEncCreateBitstreamBuffer(session, &bs));
    output = bs.bitstreamBuffer;
  }
  bool encode(ID3D11Texture2D *source, bool key, UINT bitrate) {
    if (bitrate && bitrate != config.rcParams.averageBitRate) {
      config.rcParams.averageBitRate = std::clamp(bitrate, 100000u, 40000000u);
      NV_ENC_RECONFIGURE_PARAMS change{NV_ENC_RECONFIGURE_PARAMS_VER};
      change.reInitEncodeParams = init;
      check(api.nvEncReconfigureEncoder(session, &change));
    }
    if (source) {
      D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC desc{};
      desc.ViewDimension = D3D11_VPIV_DIMENSION_TEXTURE2D;
      com_ptr<ID3D11VideoProcessorInputView> in;
      check_hresult(device->CreateVideoProcessorInputView(source, formats.get(),
                                                          &desc, in.put()));
      D3D11_VIDEO_PROCESSOR_STREAM stream{};
      stream.Enable = TRUE;
      stream.pInputSurface = in.get();
      check_hresult(context->VideoProcessorBlt(processor.get(), view.get(), 0,
                                               1, &stream));
    }
    NV_ENC_MAP_INPUT_RESOURCE map{NV_ENC_MAP_INPUT_RESOURCE_VER};
    map.registeredResource = registered;
    check(api.nvEncMapInputResource(session, &map));
    struct Unmap {
      Encoder &e;
      void *resource;
      ~Unmap() { e.api.nvEncUnmapInputResource(e.session, resource); }
    } unmap{*this, map.mappedResource};
    NV_ENC_PIC_PARAMS pic{NV_ENC_PIC_PARAMS_VER};
    pic.inputBuffer = map.mappedResource;
    pic.bufferFmt = map.mappedBufferFmt;
    pic.inputWidth = width;
    pic.inputHeight = height;
    pic.outputBitstream = output;
    pic.pictureStruct = NV_ENC_PIC_STRUCT_FRAME;
    pic.inputTimeStamp = index++;
    // HEVC startup can lose the delta chain while the receiver initializes.
    // Send one recovery IDR after a quarter second of motion, before the
    // normal two-second GOP boundary. Static refreshes already force IDRs.
    const bool refresh = init.encodeGUID == NV_ENC_CODEC_HEVC_GUID &&
                         index == init.frameRateNum / 4;
    if (key || index == 1 || refresh)
      pic.encodePicFlags =
          NV_ENC_PIC_FLAG_FORCEIDR | NV_ENC_PIC_FLAG_OUTPUT_SPSPPS;
    check(api.nvEncEncodePicture(session, &pic));
    NV_ENC_LOCK_BITSTREAM lock{NV_ENC_LOCK_BITSTREAM_VER};
    lock.outputBitstream = output;
    check(api.nvEncLockBitstream(session, &lock));
    struct Unlock {
      Encoder &e;
      ~Unlock() { e.api.nvEncUnlockBitstream(e.session, e.output); }
    } unlock{*this};
    auto data = static_cast<uint8_t *>(lock.bitstreamBufferPtr);
    bytes.assign(data, data + lock.bitstreamSizeInBytes);
    return lock.pictureType == NV_ENC_PIC_TYPE_IDR ||
           lock.pictureType == NV_ENC_PIC_TYPE_I;
  }
};
