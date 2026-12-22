#include "../../vendor/ffnvcodec/dynlink_cuda.h"
#include "../../vendor/ffnvcodec/dynlink_nvcuvid.h"
#include "device.h"
#include <d3dcompiler.h>

namespace {
void check(CUresult r) {
  if (r != CUDA_SUCCESS)
    throw int(r);
}

struct Decoder : Device {
  Driver cuda{L"nvcuda.dll"}, video{L"nvcuvid.dll"};
#define LOAD(lib, fn) t##fn *fn = lib.get<t##fn>(#fn)
  LOAD(cuda, cuInit);
  LOAD(cuda, cuD3D11GetDevice);
  LOAD(cuda, cuCtxCreate_v2);
  LOAD(cuda, cuCtxPushCurrent_v2);
  LOAD(cuda, cuCtxPopCurrent_v2);
  LOAD(cuda, cuCtxDestroy_v2);
  LOAD(cuda, cuGraphicsD3D11RegisterResource);
  LOAD(cuda, cuGraphicsMapResources);
  LOAD(cuda, cuGraphicsUnmapResources);
  LOAD(cuda, cuGraphicsSubResourceGetMappedArray);
  LOAD(cuda, cuGraphicsUnregisterResource);
  LOAD(cuda, cuMemcpy2D_v2);
  LOAD(video, cuvidCreateVideoParser);
  LOAD(video, cuvidDestroyVideoParser);
  LOAD(video, cuvidParseVideoData);
  LOAD(video, cuvidCreateDecoder);
  LOAD(video, cuvidDestroyDecoder);
  LOAD(video, cuvidDecodePicture);
  LOAD(video, cuvidMapVideoFrame64);
  LOAD(video, cuvidUnmapVideoFrame64);
#undef LOAD
  CUcontext ctx = nullptr;
  CUvideoparser parser = nullptr;
  CUvideodecoder decoder = nullptr;
  CUgraphicsResource planes[2]{};
  com_ptr<ID3D11ShaderResourceView> views[2];
  com_ptr<ID3D11VertexShader> vs;
  com_ptr<ID3D11PixelShader> ps;
  std::array<std::shared_ptr<PictureLease>, 4> pool;
  std::shared_ptr<PictureLease> ready;
  unsigned w = 0, h = 0;
  cudaVideoCodec codec{};
  Decoder() : Device(true) {}
  struct Pop {
    Decoder &d;
    ~Pop() {
      CUcontext old;
      d.cuCtxPopCurrent_v2(&old);
    }
  };
  ~Decoder() {
    if (!ctx)
      return;
    if (cuCtxPushCurrent_v2(ctx) == CUDA_SUCCESS) {
      Pop pop{*this};
      if (parser)
        cuvidDestroyVideoParser(parser);
      clear();
    }
    cuCtxDestroy_v2(ctx);
  }
  void clear() {
    if (decoder)
      cuvidDestroyDecoder(decoder);
    decoder = nullptr;
    for (auto &p : planes) {
      if (p)
        cuGraphicsUnregisterResource(p);
      p = nullptr;
    }
    for (auto &v : views)
      v = nullptr;
    pool = {};
  }
  void start(int id) {
    CUdevice dev;
    check(cuInit(0));
    check(cuD3D11GetDevice(&dev, adapter.get()));
    check(cuCtxCreate_v2(&ctx, CU_CTX_SCHED_BLOCKING_SYNC, dev));
    Pop pop{*this};
    // Input is studio range NV12, output is full range SDR BGRA.
    const char *shader = R"(
        float4 vertex(uint i:SV_VertexID):SV_Position {
            return float4(i==1?3:-1,i==2?3:-1,0,1);
        }
        Texture2D<float> y:register(t0);
        Texture2D<float2> uv:register(t1);
        float4 pixel(float4 p:SV_Position):SV_Target {
            int2 pos=int2(p.xy);
            float l=(255*y.Load(int3(pos,0))-16)/219;
            float2 c=(255*uv.Load(int3(pos/2,0))-128)/224;
            return float4(l+1.5748*c.y,l-.187324*c.x-.468124*c.y,l+1.8556*c.x,1);
        })";
    com_ptr<ID3DBlob> vert, pix;
    check_hresult(D3DCompile(shader, strlen(shader), nullptr, nullptr, nullptr,
                             "vertex", "vs_5_0", 0, 0, vert.put(), nullptr));
    check_hresult(D3DCompile(shader, strlen(shader), nullptr, nullptr, nullptr,
                             "pixel", "ps_5_0", 0, 0, pix.put(), nullptr));
    check_hresult(device->CreateVertexShader(
        vert->GetBufferPointer(), vert->GetBufferSize(), nullptr, vs.put()));
    check_hresult(device->CreatePixelShader(
        pix->GetBufferPointer(), pix->GetBufferSize(), nullptr, ps.put()));
    CUVIDPARSERPARAMS p{};
    codec = p.CodecType = id == 1   ? cudaVideoCodec_H264
                          : id == 2 ? cudaVideoCodec_HEVC
                                    : cudaVideoCodec_AV1;
    CUVIDDECODECAPS caps{};
    caps.eCodecType = codec;
    caps.eChromaFormat = cudaVideoChromaFormat_420;
    check(video.get<tcuvidGetDecoderCaps>("cuvidGetDecoderCaps")(&caps));
    if (!caps.bIsSupported || caps.nMaxWidth < 2560 || caps.nMaxHeight < 1440 ||
        caps.nMaxMBCount < 14400)
      throw 1;
    p.ulMaxNumDecodeSurfaces = 1;
    p.ulMaxDisplayDelay = 0;
    p.pUserData = this;
    // CUVID callbacks are synchronous inside ParseVideoData. No exception
    // or borrowed parser pointer may escape the invocation.
    p.pfnSequenceCallback = [](void *self, CUVIDEOFORMAT *f) -> int {
      try {
        return static_cast<Decoder *>(self)->sequence(*f);
      } catch (...) {
        return 0;
      }
    };
    p.pfnDecodePicture = [](void *self, CUVIDPICPARAMS *pic) -> int {
      auto &d = *static_cast<Decoder *>(self);
      return d.decoder && d.cuvidDecodePicture(d.decoder, pic) == CUDA_SUCCESS;
    };
    p.pfnDisplayPicture = [](void *self, CUVIDPARSERDISPINFO *info) -> int {
      try {
        if (info)
          static_cast<Decoder *>(self)->display(*info);
        return 1;
      } catch (...) {
        return 0;
      }
    };
    check(cuvidCreateVideoParser(&parser, &p));
  }
  int sequence(const CUVIDEOFORMAT &f) {
    auto a = f.display_area;
    if (f.codec != codec || f.chroma_format != cudaVideoChromaFormat_420 ||
        f.bit_depth_luma_minus8 || f.bit_depth_chroma_minus8 ||
        !f.progressive_sequence || f.coded_width > 2560 ||
        f.coded_height > 1472 || a.left || a.top || a.right <= 0 ||
        a.bottom <= 0 || unsigned(a.right) > f.coded_width ||
        unsigned(a.bottom) > f.coded_height || a.bottom > 1440 ||
        ((a.right | a.bottom) & 1) || f.min_num_decode_surfaces > 24)
      return 0;
    clear();
    w = a.right;
    h = a.bottom;
    CUVIDDECODECREATEINFO d{};
    d.CodecType = codec;
    d.ChromaFormat = f.chroma_format;
    d.ulWidth = f.coded_width;
    d.ulHeight = f.coded_height;
    d.ulNumDecodeSurfaces = std::max(2u, unsigned(f.min_num_decode_surfaces));
    d.ulNumOutputSurfaces = 1;
    d.ulTargetWidth = w;
    d.ulTargetHeight = h;
    d.display_area.right = short(w);
    d.display_area.bottom = short(h);
    d.OutputFormat = cudaVideoSurfaceFormat_NV12;
    d.DeinterlaceMode = cudaVideoDeinterlaceMode_Weave;
    check(cuvidCreateDecoder(&decoder, &d));
    for (int i = 0; i < 2; ++i) {
      auto t = texture(w >> i, h >> i,
                       i ? DXGI_FORMAT_R8G8_UNORM : DXGI_FORMAT_R8_UNORM,
                       D3D11_BIND_SHADER_RESOURCE);
      check_hresult(
          device->CreateShaderResourceView(t.get(), nullptr, views[i].put()));
      check(cuGraphicsD3D11RegisterResource(&planes[i], t.get(), 0));
    }
    return int(d.ulNumDecodeSurfaces);
  }
  void display(const CUVIDPARSERDISPINFO &info) {
    auto slot = std::find_if(pool.begin(), pool.end(),
                             [](auto &p) { return p.use_count() < 2; });
    if (slot == pool.end())
      return;
    if (!*slot)
      *slot = std::make_shared<PictureLease>(PictureLease{
          texture(w, h, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET)});
    CUVIDPROCPARAMS params{};
    params.progressive_frame = 1;
    CUdeviceptr ptr;
    unsigned pitch;
    check(cuvidMapVideoFrame64(decoder, info.picture_index, &ptr, &pitch,
                               &params));
    struct Frame {
      Decoder &d;
      CUdeviceptr ptr;
      ~Frame() { d.cuvidUnmapVideoFrame64(d.decoder, ptr); }
    } frame{*this, ptr};
    {
      check(cuGraphicsMapResources(2, planes, nullptr));
      struct Resources {
        Decoder &d;
        ~Resources() { d.cuGraphicsUnmapResources(2, d.planes, nullptr); }
      } resources{*this};
      for (int i = 0; i < 2; ++i) {
        CUDA_MEMCPY2D copy{};
        copy.srcMemoryType = CU_MEMORYTYPE_DEVICE;
        copy.srcDevice = ptr + uint64_t(i) * pitch * h;
        copy.srcPitch = pitch;
        copy.dstMemoryType = CU_MEMORYTYPE_ARRAY;
        check(cuGraphicsSubResourceGetMappedArray(&copy.dstArray, planes[i], 0,
                                                  0));
        copy.WidthInBytes = w;
        copy.Height = h >> i;
        check(cuMemcpy2D_v2(&copy));
      }
    }
    com_ptr<ID3D11RenderTargetView> target;
    check_hresult(device->CreateRenderTargetView((*slot)->texture.get(),
                                                 nullptr, target.put()));
    auto dst = target.get();
    ID3D11ShaderResourceView *src[] = {views[0].get(), views[1].get()};
    D3D11_VIEWPORT viewport{0, 0, float(w), float(h), 0, 1};
    context->OMSetRenderTargets(1, &dst, nullptr);
    context->RSSetViewports(1, &viewport);
    context->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    context->VSSetShader(vs.get(), nullptr, 0);
    context->PSSetShader(ps.get(), nullptr, 0);
    context->PSSetShaderResources(0, 2, src);
    context->Draw(3, 0);
    ID3D11ShaderResourceView *empty[2]{};
    context->PSSetShaderResources(0, 2, empty);
    context->OMSetRenderTargets(0, nullptr, nullptr);
    ready = *slot;
  }
  void parse(const uint8_t *data, size_t size) {
    check(cuCtxPushCurrent_v2(ctx));
    Pop pop{*this};
    CUVIDSOURCEDATAPACKET pkt{};
    pkt.payload = data;
    pkt.payload_size = static_cast<unsigned long>(size);
    pkt.flags = CUVID_PKT_ENDOFPICTURE;
    check(cuvidParseVideoData(parser, &pkt));
  }
};
} // namespace
using Lease = std::shared_ptr<PictureLease>;
extern "C" void *tk_decoder(int codec) {
  try {
    auto d = std::make_unique<Decoder>();
    d->start(codec);
    return d.release();
  } catch (...) {
    return nullptr;
  }
}
extern "C" void tk_decoder_free(void *d) { delete static_cast<Decoder *>(d); }
extern "C" void tk_picture_free(void *p) { delete static_cast<Lease *>(p); }
extern "C" int tk_decode(void *handle, const uint8_t *data, size_t size,
                         void **out, int *w, int *h) {
  try {
    if (!size || size > 16 * 1024 * 1024)
      return -1;
    auto &d = *static_cast<Decoder *>(handle);
    d.parse(data, size);
    if (!d.ready)
      return 0;
    *w = d.w;
    *h = d.h;
    *out = new Lease(std::move(d.ready));
    return 1;
  } catch (...) {
    return -1;
  }
}

extern "C" void tk_picture_size(void *p, int *w, int *h) {
  D3D11_TEXTURE2D_DESC desc{};
  (*static_cast<Lease *>(p))->texture->GetDesc(&desc);
  *w = int(desc.Width);
  *h = int(desc.Height);
}
