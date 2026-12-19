#import <AppKit/AppKit.h>
#import <AVFoundation/AVFoundation.h>
#import <CoreImage/CoreImage.h>
#import <Metal/Metal.h>
#import <QuartzCore/CAMetalLayer.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <VideoToolbox/VideoToolbox.h>

extern "C" bool tk_microphone() {
    @autoreleasepool {
        auto access = [AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio];
        if (access != AVAuthorizationStatusNotDetermined)
            return access == AVAuthorizationStatusAuthorized;
        auto ready = dispatch_semaphore_create(0);
        __block bool granted = false;
        [AVCaptureDevice requestAccessForMediaType:AVMediaTypeAudio completionHandler:^(BOOL ok) {
            granted = ok;
            dispatch_semaphore_signal(ready);
        }];
        return !dispatch_semaphore_wait(ready, dispatch_time(DISPATCH_TIME_NOW, 90*NSEC_PER_SEC)) && granted;
    }
}

extern "C" unsigned tk_codecs() {
    const CMVideoCodecType types[] = { kCMVideoCodecType_H264, kCMVideoCodecType_VP9, kCMVideoCodecType_AV1 };
    unsigned flags = 0;
    @autoreleasepool {
        for (int i = 0; i < 3; ++i) {
            if (VTIsHardwareDecodeSupported(types[i])) flags |= 2 << (i*2);
            VTCompressionSessionRef session = nullptr;
            NSDictionary *spec = @{(__bridge NSString*)kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder: @YES};
            if (VTCompressionSessionCreate(nullptr, 2560, 1440, types[i], (__bridge CFDictionaryRef)spec,
                    nullptr, nullptr, nullptr, nullptr, &session) == noErr) {
                flags |= 1 << (i*2);
                VTCompressionSessionInvalidate(session);
                CFRelease(session);
            }
        }
    }
    return flags;
}

extern "C" unsigned tk_displays(uint64_t *ids, unsigned cap) {
    CGDirectDisplayID screens[32];
    uint32_t count = 0;
    if (CGGetActiveDisplayList(MIN(32u, cap), screens, &count)) return 0;
    for (unsigned i = 0; i < count; ++i) ids[i] = screens[i];
    return count;
}

// Keep at most one waiting frame. The capture worker takes its +1 reference.
@interface Screen : NSObject <SCStreamOutput, SCStreamDelegate> {
@public
    CVPixelBufferRef latest;
    BOOL failed;
    SCStream *stream;
}
@end

@implementation Screen
- (void)stream:(SCStream *)s didOutputSampleBuffer:(CMSampleBufferRef)sample ofType:(SCStreamOutputType)type {
    if (!CMSampleBufferIsValid(sample)) return;
    NSArray *info = (__bridge NSArray *)CMSampleBufferGetSampleAttachmentsArray(sample, false);
    NSNumber *status = info.firstObject[SCStreamFrameInfoStatus];
    if (!status || status.integerValue != SCFrameStatusComplete) return;
    CVPixelBufferRef image = CMSampleBufferGetImageBuffer(sample);
    if (!image) return;
    @synchronized(self) {
        if (latest) CVPixelBufferRelease(latest);
        latest = CVPixelBufferRetain(image);
    }
}
- (void)stream:(SCStream *)s didStopWithError:(NSError *)error {
    @synchronized(self) { failed = YES; }
}
- (void)dealloc {
    if (latest) CVPixelBufferRelease(latest);
}
@end

extern "C" void *tk_start(uint64_t screenID) {
    @autoreleasepool {
        auto ready = dispatch_semaphore_create(0);
        __block SCDisplay *display = nil;
        [SCShareableContent getShareableContentExcludingDesktopWindows:NO onScreenWindowsOnly:YES
          completionHandler:^(SCShareableContent *content, NSError *) {
            for (SCDisplay *d in content.displays) {
                if (d.displayID == screenID) display = d;
            }
            dispatch_semaphore_signal(ready);
        }];
        if (dispatch_semaphore_wait(ready, dispatch_time(DISPATCH_TIME_NOW, 60*NSEC_PER_SEC)) || !display)
            return nullptr;

        Screen *screen = [Screen new];
        SCContentFilter *filter = [[SCContentFilter alloc] initWithDisplay:display excludingWindows:@[]];
        SCStreamConfiguration *config = [SCStreamConfiguration new];
        CGFloat width = filter.contentRect.size.width * filter.pointPixelScale;
        CGFloat height = filter.contentRect.size.height * filter.pointPixelScale;
        if (!width || !height) return nullptr;
        CGFloat scale = MIN(1., MIN(2560./width,1440./height));
        config.width = (size_t)(width * scale) & ~1u;
        config.height = (size_t)(height * scale) & ~1u;
        config.minimumFrameInterval = CMTimeMake(1,60);
        config.queueDepth = 3;
        config.showsCursor = YES;
        config.capturesAudio = NO;
        config.pixelFormat = kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange;

        SCStream *stream = [[SCStream alloc] initWithFilter:filter configuration:config delegate:screen];
        auto queue = dispatch_queue_create("local.talkin.capture", DISPATCH_QUEUE_SERIAL);
        if (![stream addStreamOutput:screen type:SCStreamOutputTypeScreen sampleHandlerQueue:queue error:nil])
            return nullptr;
        __block BOOL ok = NO;
        [stream startCaptureWithCompletionHandler:^(NSError *err) {
            ok = err == nil;
            dispatch_semaphore_signal(ready);
        }];
        if (dispatch_semaphore_wait(ready, dispatch_time(DISPATCH_TIME_NOW, 10*NSEC_PER_SEC)) || !ok) {
            [stream stopCaptureWithCompletionHandler:nil];
            return nullptr;
        }
        screen->stream = stream;
        return (__bridge_retained void *)screen;
    }
}

extern "C" int tk_poll(void *ptr, void **image) {
    Screen *screen = (__bridge Screen *)ptr;
    @synchronized(screen) {
        if (screen->failed) return -1;
        *image = screen->latest;
        screen->latest = nullptr;
        return *image ? 1 : 0;
    }
}

extern "C" void tk_stop(void *ptr) {
    @autoreleasepool {
        Screen *screen = (__bridge_transfer Screen *)ptr;
        [screen->stream stopCaptureWithCompletionHandler:nil];
        screen->stream = nil;
    }
}

// Single main window. AppKit operations run only on its main thread.
static NSView *surface;
static CAMetalLayer *metal;
static CIContext *context;
static id<MTLCommandQueue> commands;

extern "C" void tk_viewport(void *window, double x, double y, double w, double h) {
    NSWindow *host = (__bridge NSWindow *)window;
    if (w <= 0 || h <= 0) {
        [surface removeFromSuperview];
        surface = nil;
        metal = nil;
        return;
    }
    NSView *parent = host.contentView;
    if (!surface) {
        surface = [NSView new];
        metal = [CAMetalLayer layer];
        metal.device = MTLCreateSystemDefaultDevice();
        metal.framebufferOnly = NO;
        metal.pixelFormat = MTLPixelFormatBGRA8Unorm;
        surface.layer = metal;
        surface.wantsLayer = YES;
        [parent addSubview:surface positioned:NSWindowAbove relativeTo:nil];
        if (!context) {
            context = [CIContext contextWithMTLDevice:metal.device];
            commands = [metal.device newCommandQueue];
        }
    }
    surface.frame = NSMakeRect(x, parent.isFlipped ? y : NSHeight(parent.bounds)-y-h, w,h);
    metal.drawableSize = CGSizeMake(w*host.backingScaleFactor,h*host.backingScaleFactor);
}

extern "C" void tk_render(void *cv, const uint8_t *bgra, unsigned w, unsigned h) {
    if (!metal) return;
    @autoreleasepool {
        auto drawable = [metal nextDrawable];
        if (!drawable) return;
        CGColorSpaceRef rgb = CGColorSpaceCreateDeviceRGB();
        CIImage *image = cv ? [CIImage imageWithCVPixelBuffer:(CVPixelBufferRef)cv] :
            [CIImage imageWithBitmapData:[NSData dataWithBytes:bgra length:w*h*4]
                bytesPerRow:w*4 size:CGSizeMake(w,h) format:kCIFormatBGRA8 colorSpace:rgb];
        CGSize size = metal.drawableSize;
        CGRect bounds = {CGPointZero,size};
        CGFloat scale = MIN(size.width/w, size.height/h);
        auto transform = CGAffineTransformMake(scale,0,0,scale,(size.width-w*scale)/2,(size.height-h*scale)/2);
        CIImage *background = [[CIImage imageWithColor:CIColor.blackColor] imageByCroppingToRect:bounds];
        image = [[image imageByApplyingTransform:transform] imageByCompositingOverImage:background];
        auto buffer = [commands commandBuffer];
        [context render:image toMTLTexture:drawable.texture commandBuffer:buffer bounds:bounds colorSpace:rgb];
        [buffer presentDrawable:drawable];
        [buffer commit];
        CGColorSpaceRelease(rgb);
    }
}
