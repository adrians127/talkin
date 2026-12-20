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
    BOOL failed, dirty;
    CFTimeInterval delivered;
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
        dirty = YES;
    }
}
- (void)stream:(SCStream *)s didStopWithError:(NSError *)error {
    @synchronized(self) { failed = YES; }
}
- (void)dealloc {
    if (latest) CVPixelBufferRelease(latest);
}
@end

// A rebuilt ad hoc bundle may no longer match the persistent recording grant.
// The system picker grants access only to the display the user selects now.
@interface TalkinPicker : NSObject <SCContentSharingPickerObserver> {
@public
    dispatch_semaphore_t ready;
    SCContentFilter *selection;
    BOOL finished, cancelled;
}
@end

@implementation TalkinPicker
- (void)complete:(SCContentFilter *)filter cancelled:(BOOL)didCancel {
    @synchronized(self) {
        if (finished) return;
        finished = YES;
        selection = filter;
        cancelled = didCancel;
        dispatch_semaphore_signal(ready);
    }
}
- (void)contentSharingPicker:(SCContentSharingPicker *)picker
        didUpdateWithFilter:(SCContentFilter *)filter forStream:(SCStream *)stream {
    if (!stream)
        [self complete:filter.style == SCShareableContentStyleDisplay ? filter : nil cancelled:NO];
}
- (void)contentSharingPicker:(SCContentSharingPicker *)picker didCancelForStream:(SCStream *)stream {
    if (!stream) [self complete:nil cancelled:YES];
}
- (void)contentSharingPickerStartDidFailWithError:(NSError *)error {
    [self complete:nil cancelled:NO];
}
@end

// Confine the singleton and its observer list to the main queue. A superseded
// request must never receive a later share's selection or dismiss its picker.
static TalkinPicker *activePicker;
// Keep the picker active through stream startup, including error paths.
struct PickerScope {
    TalkinPicker *request = nil;
    ~PickerScope() {
        TalkinPicker *owner = request;
        if (!owner) return;
        dispatch_sync(dispatch_get_main_queue(), ^{
            if (activePicker != owner) return;
            SCContentSharingPicker *picker = SCContentSharingPicker.sharedPicker;
            [picker removeObserver:owner];
            picker.active = NO;
            activePicker = nil;
        });
    }
};

static SCContentFilter *pickDisplay(PickerScope &scope, bool (*stopped)(void *), void *context, bool *cancelled) {
    TalkinPicker *request = scope.request = [TalkinPicker new];
    request->ready = dispatch_semaphore_create(0);
    dispatch_sync(dispatch_get_main_queue(), ^{
        SCContentSharingPicker *picker = SCContentSharingPicker.sharedPicker;
        if (activePicker) {
            [picker removeObserver:activePicker];
            [activePicker complete:nil cancelled:YES];
            picker.active = NO;
        }
        activePicker = request;
        SCContentSharingPickerConfiguration *config = [SCContentSharingPickerConfiguration new];
        config.allowedPickerModes = SCContentSharingPickerModeSingleDisplay;
        config.allowsChangingSelectedContent = NO;
        picker.defaultConfiguration = config;
        [picker addObserver:request];
        picker.active = YES;
        [picker presentPickerUsingContentStyle:SCShareableContentStyleDisplay];
    });
    // The Rust context is borrowed synchronously on the capture worker only.
    while (dispatch_semaphore_wait(request->ready, dispatch_time(DISPATCH_TIME_NOW, 100*NSEC_PER_MSEC))) {
        if (stopped(context)) {
            [request complete:nil cancelled:YES];
            break;
        }
    }
    @synchronized(request) {
        *cancelled = request->cancelled || stopped(context);
        return *cancelled ? nil : request->selection;
    }
}

extern "C" bool tk_screen_access() {
    return CGPreflightScreenCaptureAccess();
}

extern "C" void *tk_start(uint64_t screenID, bool (*stopped)(void *), void *context, bool *cancelled) {
    @autoreleasepool {
        auto ready = dispatch_semaphore_create(0);
        SCContentFilter *filter = nil;
        if (screenID && tk_screen_access()) {
            __block SCDisplay *display = nil;
            __block BOOL denied = NO;
            [SCShareableContent getShareableContentExcludingDesktopWindows:NO onScreenWindowsOnly:YES
              completionHandler:^(SCShareableContent *content, NSError *error) {
                denied = error.code == SCStreamErrorUserDeclined;
                for (SCDisplay *d in content.displays) {
                    if (d.displayID == screenID) display = d;
                }
                dispatch_semaphore_signal(ready);
            }];
            if (dispatch_semaphore_wait(ready, dispatch_time(DISPATCH_TIME_NOW, 60*NSEC_PER_SEC)))
                return nullptr;
            if (display)
                filter = [[SCContentFilter alloc] initWithDisplay:display excludingWindows:@[]];
            else if (!denied)
                return nullptr;
        }
        if (stopped(context)) return nullptr;
        PickerScope scope;
        if (!filter) filter = pickDisplay(scope, stopped, context, cancelled);
        if (!filter) return nullptr;

        Screen *screen = [Screen new];
        SCStreamConfiguration *config = [SCStreamConfiguration new];
        CGFloat width = filter.contentRect.size.width * filter.pointPixelScale;
        CGFloat height = filter.contentRect.size.height * filter.pointPixelScale;
        if (!width || !height) return nullptr;
        CGFloat scale = MIN(1., MIN(2560./width,1440./height));
        config.width = (size_t)(width * scale) & ~1u;
        config.height = (size_t)(height * scale) & ~1u;
        config.minimumFrameInterval = CMTimeMake(1,120);
        config.queueDepth = 3;
        config.showsCursor = YES;
        config.capturesAudio = NO;
        config.pixelFormat = kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange;

        SCStream *stream = [[SCStream alloc] initWithFilter:filter configuration:config delegate:screen];
        auto queue = dispatch_queue_create("local.talkin.capture", DISPATCH_QUEUE_SERIAL);
        if (![stream addStreamOutput:screen type:SCStreamOutputTypeScreen sampleHandlerQueue:queue error:nil])
            return nullptr;
        __block BOOL ok = NO;
        __block BOOL accessDenied = NO;
        [stream startCaptureWithCompletionHandler:^(NSError *err) {
            accessDenied = err.code == SCStreamErrorUserDeclined;
            ok = err == nil;
            dispatch_semaphore_signal(ready);
        }];
        bool timedOut = dispatch_semaphore_wait(ready, dispatch_time(DISPATCH_TIME_NOW, 10*NSEC_PER_SEC));
        if (timedOut || !ok) {
            [stream stopCaptureWithCompletionHandler:nil];
            // Access can be revoked between enumeration and stream startup.
            // Retry once through the picker, never after picker cancellation.
            if (!timedOut && accessDenied && !scope.request && !stopped(context))
                return tk_start(0, stopped, context, cancelled);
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
        // Repeat a static screen for late subscribers, retaining just one frame.
        auto now = CACurrentMediaTime();
        if (!screen->latest || (!screen->dirty && now - screen->delivered < 0.5)) return 0;
        screen->dirty = NO;
        screen->delivered = now;
        *image = CVPixelBufferRetain(screen->latest);
        return 1;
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
// Let WebKit receive pointer movement and double clicks below Metal.
@interface PresentationView : NSView
@end
@implementation PresentationView
- (NSView *)hitTest:(NSPoint)point { return nil; }
@end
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
        surface = [PresentationView new];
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

#import <SystemConfiguration/SystemConfiguration.h>
#import <net/if.h>

// Copy only physical service metadata. A service UUID identifies an adapter
// configuration, so it must never be used on its own as network identity.
extern "C" int tk_network(unsigned index, char *label, char *key, size_t cap) {
    @autoreleasepool {
        char device[IF_NAMESIZE];
        if (!if_indextoname(index, device)) return 0;
        NSString *name = @(device);
        NSArray *all = CFBridgingRelease(SCNetworkInterfaceCopyAll());
        for (id object in all) {
            SCNetworkInterfaceRef nic = (__bridge SCNetworkInterfaceRef)object;
            if (![name isEqual:(__bridge NSString *)SCNetworkInterfaceGetBSDName(nic)]) continue;
            CFStringRef kind = SCNetworkInterfaceGetInterfaceType(nic);
            if (!kind || !(CFEqual(kind,kSCNetworkInterfaceTypeEthernet) ||
                          CFEqual(kind,kSCNetworkInterfaceTypeIEEE80211))) continue;
            NSString *title = (__bridge NSString *)SCNetworkInterfaceGetLocalizedDisplayName(nic);
            NSDictionary *global = CFBridgingRelease(SCDynamicStoreCopyValue(NULL, CFSTR("State:/Network/Global/IPv4")));
            NSArray *paths = CFBridgingRelease(SCDynamicStoreCopyKeyList(NULL,
                CFSTR("State:/Network/Service/[^/]+/IPv4")));
            for (NSString *path in paths) {
                NSDictionary *info = CFBridgingRelease(SCDynamicStoreCopyValue(NULL, (__bridge CFStringRef)path));
                if (![name isEqual:info[@"InterfaceName"]]) continue;
                NSString *signature = info[@"NetworkSignature"];
                NSString *mac = info[@"ARPResolvedHardwareAddress"];
                if (![signature isKindOfClass:NSString.class] || ![mac isKindOfClass:NSString.class] ||
                    ![info[@"ARPResolvedIPAddress"] isEqual:info[@"Router"]] ||
                    ![signature.lowercaseString containsString:
                        [@"ipv4.routerhardwareaddress=" stringByAppendingString:mac.lowercaseString]] ||
                    [mac rangeOfString:@"^([0-9a-fA-F]{2}:){5}[0-9a-fA-F]{2}$"
                               options:NSRegularExpressionSearch].location == NSNotFound ||
                    [mac isEqual:@"00:00:00:00:00:00"] ||
                    [signature lengthOfBytesUsingEncoding:NSUTF8StringEncoding] >= cap) continue;
                strlcpy(key, signature.UTF8String, cap);
                break;
            }
            strlcpy(label, (title ?: name).UTF8String, cap);
            return [global[@"PrimaryInterface"] isEqual:name] ? 2 : 1;
        }
        return 0;
    }
}

extern "C" void tk_computer(char *label, size_t cap) {
    @autoreleasepool {
        NSString *name = CFBridgingRelease(SCDynamicStoreCopyComputerName(NULL,NULL));
        strlcpy(label, (name ?: @"Mac").UTF8String, cap);
    }
}

// Observers have process lifetime and capture no window or Rust references.
// Latch even a short sleep until the session owner has observed it.
#include <atomic>
static std::atomic_uint suspended{0}, generation{0};
extern "C" void tk_changed();
static void suspension(unsigned bit, bool active) {
    if (active) suspended.fetch_or(bit | 4);
    else suspended.fetch_and(~bit);
    ++generation;
    tk_changed();
}

extern "C" unsigned tk_generation() { return generation.load(); }
static SCDynamicStoreRef store;
extern "C" bool tk_watch(void *) {
    store = SCDynamicStoreCreate(NULL,CFSTR("talkin"),[](SCDynamicStoreRef,CFArrayRef,void *) {
        ++generation;
        tk_changed();
    },NULL);
    NSArray *patterns = @[@"State:/Network/Service/[^/]+/IPv4", @"State:/Network/Interface/[^/]+/Link",
                          @"State:/Network/Interface/[^/]+/AirPort"];
    if (!store || !SCDynamicStoreSetNotificationKeys(store,NULL,(__bridge CFArrayRef)patterns) ||
        !SCDynamicStoreSetDispatchQueue(store,dispatch_get_main_queue())) return false;
    auto workspace = NSWorkspace.sharedWorkspace.notificationCenter;
    auto distributed = NSDistributedNotificationCenter.defaultCenter;
    NSDictionary *session = CFBridgingRelease(CGSessionCopyCurrentDictionary());
    if ([session[@"CGSSessionScreenIsLocked"] boolValue]) suspension(1,true);
    [distributed addObserverForName:@"com.apple.screenIsLocked" object:nil queue:nil
        usingBlock:^(NSNotification *) { suspension(1,true); }];
    [distributed addObserverForName:@"com.apple.screenIsUnlocked" object:nil queue:nil
        usingBlock:^(NSNotification *) { suspension(1,false); }];
    [workspace addObserverForName:NSWorkspaceWillSleepNotification object:nil queue:nil
        usingBlock:^(NSNotification *) { suspension(2,true); }];
    [workspace addObserverForName:NSWorkspaceDidWakeNotification object:nil queue:nil
        usingBlock:^(NSNotification *) { suspension(2,false); }];
    [workspace addObserverForName:NSWorkspaceSessionDidResignActiveNotification object:nil queue:nil
        usingBlock:^(NSNotification *) { suspension(8,true); }];
    [workspace addObserverForName:NSWorkspaceSessionDidBecomeActiveNotification object:nil queue:nil
        usingBlock:^(NSNotification *) { suspension(8,false); }];
    return true;
}
extern "C" bool tk_suspended() { return suspended.fetch_and(~4u) != 0; }
extern "C" void tk_chime(bool joined) {
    dispatch_async(dispatch_get_main_queue(), ^{
        [[NSSound soundNamed:joined ? @"Pop" : @"Tink"] play];
    });
}
extern "C" unsigned tk_language() {
    @autoreleasepool {
        NSString *lang = NSLocale.preferredLanguages.firstObject;
        return [lang hasPrefix:@"pl"] ? 1 : [lang hasPrefix:@"ja"] ? 2 : 0;
    }
}

extern "C" void tk_unwatch() {
    if (store) {
        SCDynamicStoreSetDispatchQueue(store,NULL);
        CFRelease(store);
        store = nullptr;
    }
}
