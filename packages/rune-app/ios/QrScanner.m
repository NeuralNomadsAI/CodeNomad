#import <AVFoundation/AVFoundation.h>
#import <Foundation/Foundation.h>
#import <QuartzCore/QuartzCore.h>
#import <UIKit/UIKit.h>

typedef void (*CodeNomadQrScanCallback)(void *ctx, int32_t status, const char *payload_utf8);

static const int32_t CODENOMAD_QR_STATUS_SCANNED = 0;
static const int32_t CODENOMAD_QR_STATUS_CANCELLED = 1;
static const int32_t CODENOMAD_QR_STATUS_PERMISSION_DENIED = 2;
static const int32_t CODENOMAD_QR_STATUS_UNAVAILABLE = 3;

#if defined(__IPHONE_17_0) && __IPHONE_OS_VERSION_MAX_ALLOWED >= __IPHONE_17_0
// Avoid Clang availability syntax, which emits ___isPlatformVersionAtLeast from libclang_rt.ios.a;
// Rust links aarch64-apple-ios with -nodefaultlibs under the dist profile, omitting clang_rt.
static BOOL codenomadIsIos17OrLater(void) {
    NSOperatingSystemVersion version = { 17, 0, 0 };
    return [[NSProcessInfo processInfo] isOperatingSystemAtLeastVersion:version];
}
#endif

@interface CodeNomadQrCompletion : NSObject
@property (nonatomic, assign) void *ctx;
@property (nonatomic, assign) CodeNomadQrScanCallback callback;
@property (nonatomic, assign) BOOL finished;
- (instancetype)initWithContext:(void *)ctx callback:(CodeNomadQrScanCallback)callback;
- (void)completeWithStatus:(int32_t)status payload:(NSString *)payload;
@end

@implementation CodeNomadQrCompletion

- (instancetype)initWithContext:(void *)ctx callback:(CodeNomadQrScanCallback)callback {
    self = [super init];
    if (self) {
        _ctx = ctx;
        _callback = callback;
        _finished = NO;
    }
    return self;
}

- (void)completeWithStatus:(int32_t)status payload:(NSString *)payload {
    if (self.finished) {
        return;
    }
    self.finished = YES;
    CodeNomadQrScanCallback cb = self.callback;
    void *ctx = self.ctx;
    self.callback = NULL;
    self.ctx = NULL;
    if (cb != NULL) {
        const char *utf8 = payload ? [payload UTF8String] : NULL;
        cb(ctx, status, utf8);
    }
}

- (void)dealloc {
    if (!self.finished) {
        [self completeWithStatus:CODENOMAD_QR_STATUS_CANCELLED payload:nil];
    }
}

@end

@interface CodeNomadQrScannerController
    : UIViewController <AVCaptureMetadataOutputObjectsDelegate,
                        UIAdaptivePresentationControllerDelegate>
@property (nonatomic, strong) AVCaptureDevice *captureDevice;
@property (nonatomic, strong) AVCaptureSession *session;
@property (nonatomic, strong) AVCaptureVideoPreviewLayer *previewLayer;
@property (nonatomic, strong) id rotationCoordinator;
@property (nonatomic, strong) dispatch_queue_t sessionQueue;
@property (nonatomic, strong) CodeNomadQrCompletion *completion;
@property (nonatomic, copy) NSString *cancelTitle;
@property (nonatomic, assign) BOOL sessionConfigured;
@property (nonatomic, assign) BOOL appeared;
@property (nonatomic, assign) BOOL handled;
@property (nonatomic, assign) BOOL pendingDismiss;
@property (nonatomic, assign) int32_t pendingStatus;
@property (nonatomic, copy) NSString *pendingPayload;
- (instancetype)initWithTitle:(NSString *)title
                  cancelTitle:(NSString *)cancelTitle
                   completion:(CodeNomadQrCompletion *)completion;
- (BOOL)prepareSession;
- (void)flushPendingDismiss;
@end

@implementation CodeNomadQrScannerController

- (instancetype)initWithTitle:(NSString *)title
                  cancelTitle:(NSString *)cancelTitle
                   completion:(CodeNomadQrCompletion *)completion {
    self = [super initWithNibName:nil bundle:nil];
    if (self) {
        self.title = title;
        _cancelTitle = [cancelTitle copy];
        _completion = completion;
        _sessionQueue = dispatch_queue_create("ai.neuralnomads.codenomad.qr-session",
                                              DISPATCH_QUEUE_SERIAL);
    }
    return self;
}

- (BOOL)prepareSession {
    AVCaptureDevice *device = [AVCaptureDevice defaultDeviceWithMediaType:AVMediaTypeVideo];
    if (!device) {
        return NO;
    }
    NSError *inputError = nil;
    AVCaptureDeviceInput *input = [AVCaptureDeviceInput deviceInputWithDevice:device
                                                                        error:&inputError];
    if (!input || inputError) {
        return NO;
    }
    AVCaptureSession *session = [[AVCaptureSession alloc] init];
    [session beginConfiguration];
    if (![session canAddInput:input]) {
        [session commitConfiguration];
        return NO;
    }
    [session addInput:input];

    AVCaptureMetadataOutput *output = [[AVCaptureMetadataOutput alloc] init];
    if (![session canAddOutput:output]) {
        [session commitConfiguration];
        return NO;
    }
    [session addOutput:output];
    if (![output.availableMetadataObjectTypes containsObject:AVMetadataObjectTypeQRCode]) {
        [session commitConfiguration];
        return NO;
    }
    [output setMetadataObjectsDelegate:self queue:dispatch_get_main_queue()];
    output.metadataObjectTypes = @[ AVMetadataObjectTypeQRCode ];
    [session commitConfiguration];

    self.captureDevice = device;
    self.session = session;
    self.sessionConfigured = YES;
    return YES;
}

- (void)viewDidLoad {
    [super viewDidLoad];
    self.overrideUserInterfaceStyle = UIUserInterfaceStyleDark;
    self.view.backgroundColor = [UIColor blackColor];
    self.navigationItem.leftBarButtonItem =
        [[UIBarButtonItem alloc] initWithTitle:self.cancelTitle
                                         style:UIBarButtonItemStylePlain
                                        target:self
                                        action:@selector(cancelPressed)];

    if (self.sessionConfigured && self.session) {
        AVCaptureVideoPreviewLayer *preview =
            [AVCaptureVideoPreviewLayer layerWithSession:self.session];
        preview.videoGravity = AVLayerVideoGravityResizeAspectFill;
        preview.frame = self.view.bounds;
        [self.view.layer addSublayer:preview];
        self.previewLayer = preview;
#if defined(__IPHONE_17_0) && __IPHONE_OS_VERSION_MAX_ALLOWED >= __IPHONE_17_0
        if (codenomadIsIos17OrLater() && self.captureDevice) {
            Class coordinatorClass = NSClassFromString(@"AVCaptureDeviceRotationCoordinator");
            if (coordinatorClass) {
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wunguarded-availability-new"
                self.rotationCoordinator =
                    [(AVCaptureDeviceRotationCoordinator *)[coordinatorClass alloc]
                        initWithDevice:self.captureDevice
                          previewLayer:preview];
#pragma clang diagnostic pop
            }
        }
#endif
    }
}

- (void)viewDidAppear:(BOOL)animated {
    [super viewDidAppear:animated];
    self.appeared = YES;
    [self updatePreviewOrientation];
    if (self.pendingDismiss) {
        dispatch_async(dispatch_get_main_queue(), ^{
            [self flushPendingDismiss];
        });
        return;
    }
    if (!self.handled) {
        [self startSession];
    }
}

- (void)viewWillDisappear:(BOOL)animated {
    [super viewWillDisappear:animated];
    self.appeared = NO;
    [self stopSession];
}

- (void)viewDidLayoutSubviews {
    [super viewDidLayoutSubviews];
    if (!self.previewLayer) {
        return;
    }
    self.previewLayer.frame = self.view.bounds;
    [self updatePreviewOrientation];
}

- (void)viewWillTransitionToSize:(CGSize)size
       withTransitionCoordinator:(id<UIViewControllerTransitionCoordinator>)coordinator {
    [super viewWillTransitionToSize:size withTransitionCoordinator:coordinator];
    [coordinator
        animateAlongsideTransition:^(id<UIViewControllerTransitionCoordinatorContext> ctx) {
            (void)ctx;
            if (self.previewLayer) {
                self.previewLayer.frame = self.view.bounds;
                [self updatePreviewOrientation];
            }
        }
        completion:^(id<UIViewControllerTransitionCoordinatorContext> ctx) {
            (void)ctx;
            [self updatePreviewOrientation];
        }];
}

- (void)updatePreviewOrientation {
    if (!self.previewLayer) {
        return;
    }
    AVCaptureConnection *connection = self.previewLayer.connection;
    if (!connection) {
        return;
    }
#if defined(__IPHONE_17_0) && __IPHONE_OS_VERSION_MAX_ALLOWED >= __IPHONE_17_0
    if (codenomadIsIos17OrLater()) {
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wunguarded-availability-new"
        AVCaptureDeviceRotationCoordinator *coordinator =
            (AVCaptureDeviceRotationCoordinator *)self.rotationCoordinator;
        if (coordinator) {
            CGFloat angle = coordinator.videoRotationAngleForHorizonLevelPreview;
            if ([connection isVideoRotationAngleSupported:angle]) {
                connection.videoRotationAngle = angle;
            }
            return;
        }
#pragma clang diagnostic pop
    }
#endif
    UIWindowScene *scene = self.view.window.windowScene;
    if (!scene) {
        return;
    }
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
    if (!connection.isVideoOrientationSupported) {
        return;
    }
    switch (scene.interfaceOrientation) {
        case UIInterfaceOrientationPortrait:
            connection.videoOrientation = AVCaptureVideoOrientationPortrait;
            break;
        case UIInterfaceOrientationPortraitUpsideDown:
            connection.videoOrientation = AVCaptureVideoOrientationPortraitUpsideDown;
            break;
        case UIInterfaceOrientationLandscapeLeft:
            connection.videoOrientation = AVCaptureVideoOrientationLandscapeLeft;
            break;
        case UIInterfaceOrientationLandscapeRight:
            connection.videoOrientation = AVCaptureVideoOrientationLandscapeRight;
            break;
        default:
            break;
    }
#pragma clang diagnostic pop
}

- (void)startSession {
    AVCaptureSession *session = self.session;
    if (!session) {
        return;
    }
    dispatch_async(self.sessionQueue, ^{
        if (!session.isRunning) {
            [session startRunning];
        }
    });
}

- (void)stopSession {
    AVCaptureSession *session = self.session;
    if (!session) {
        return;
    }
    dispatch_async(self.sessionQueue, ^{
        if (session.isRunning) {
            [session stopRunning];
        }
    });
}

- (void)dismissNowWithStatus:(int32_t)status payload:(NSString *)payload {
    CodeNomadQrCompletion *completion = self.completion;
    UIViewController *presenter =
        self.navigationController.presentingViewController ?: self.presentingViewController;
    if (presenter) {
        [presenter dismissViewControllerAnimated:YES
                                      completion:^{
                                          [completion completeWithStatus:status payload:payload];
                                      }];
    } else {
        [completion completeWithStatus:status payload:payload];
    }
}

- (void)flushPendingDismiss {
    if (!self.pendingDismiss) {
        return;
    }
    if (self.isBeingPresented || self.navigationController.isBeingPresented ||
        self.navigationController.transitionCoordinator != nil ||
        self.transitionCoordinator != nil) {
        return;
    }
    self.pendingDismiss = NO;
    int32_t status = self.pendingStatus;
    NSString *payload = self.pendingPayload;
    self.pendingPayload = nil;
    [self dismissNowWithStatus:status payload:payload];
}

- (void)finishWithStatus:(int32_t)status payload:(NSString *)payload dismiss:(BOOL)dismiss {
    if (self.handled || self.completion.finished) {
        return;
    }
    self.handled = YES;
    [self stopSession];
    if (!dismiss) {
        [self.completion completeWithStatus:status payload:payload];
        return;
    }
    id<UIViewControllerTransitionCoordinator> coordinator =
        self.navigationController.transitionCoordinator ?: self.transitionCoordinator;
    if (!self.appeared || self.isBeingPresented || self.navigationController.isBeingPresented ||
        coordinator != nil) {
        self.pendingDismiss = YES;
        self.pendingStatus = status;
        self.pendingPayload = payload;
        if (coordinator != nil) {
            [coordinator
                animateAlongsideTransition:nil
                                completion:^(id<UIViewControllerTransitionCoordinatorContext> ctx) {
                                    (void)ctx;
                                    dispatch_async(dispatch_get_main_queue(), ^{
                                        [self flushPendingDismiss];
                                    });
                                }];
        }
        return;
    }
    [self dismissNowWithStatus:status payload:payload];
}

- (void)cancelPressed {
    [self finishWithStatus:CODENOMAD_QR_STATUS_CANCELLED payload:nil dismiss:YES];
}

- (void)presentationControllerDidDismiss:(UIPresentationController *)presentationController {
    (void)presentationController;
    [self finishWithStatus:CODENOMAD_QR_STATUS_CANCELLED payload:nil dismiss:NO];
}

- (void)captureOutput:(AVCaptureOutput *)output
    didOutputMetadataObjects:(NSArray<__kindof AVMetadataObject *> *)metadataObjects
              fromConnection:(AVCaptureConnection *)connection {
    (void)output;
    (void)connection;
    if (self.handled || self.completion.finished) {
        return;
    }
    for (AVMetadataObject *obj in metadataObjects) {
        if (![obj isKindOfClass:[AVMetadataMachineReadableCodeObject class]]) {
            continue;
        }
        AVMetadataMachineReadableCodeObject *code = (AVMetadataMachineReadableCodeObject *)obj;
        if (![code.type isEqualToString:AVMetadataObjectTypeQRCode]) {
            continue;
        }
        NSString *value = code.stringValue;
        if (value.length > 0) {
            [self finishWithStatus:CODENOMAD_QR_STATUS_SCANNED payload:value dismiss:YES];
            return;
        }
    }
}

@end

static UIViewController *codenomad_top_view_controller(void) {
    UIWindow *activeKey = nil;
    UIWindow *activeAny = nil;
    UIWindow *fallbackKey = nil;
    UIWindow *fallbackAny = nil;
    for (UIScene *scene in UIApplication.sharedApplication.connectedScenes) {
        if (![scene isKindOfClass:[UIWindowScene class]]) {
            continue;
        }
        UIWindowScene *windowScene = (UIWindowScene *)scene;
        BOOL isActive = (windowScene.activationState == UISceneActivationStateForegroundActive);
        for (UIWindow *window in windowScene.windows) {
            if (window.hidden || !window.rootViewController) {
                continue;
            }
            if (isActive) {
                if (window.isKeyWindow) {
                    activeKey = window;
                    break;
                }
                if (!activeAny) {
                    activeAny = window;
                }
            } else {
                if (window.isKeyWindow && !fallbackKey) {
                    fallbackKey = window;
                }
                if (!fallbackAny) {
                    fallbackAny = window;
                }
            }
        }
        if (activeKey) {
            break;
        }
    }
    UIWindow *targetWindow = activeKey ?: activeAny ?: fallbackKey ?: fallbackAny;
    UIViewController *top = targetWindow.rootViewController;
    while (top.presentedViewController) {
        top = top.presentedViewController;
    }
    return top;
}

static void codenomad_present_scanner(NSString *title,
                                      NSString *cancelTitle,
                                      CodeNomadQrCompletion *completion) {
    UIViewController *presenter = codenomad_top_view_controller();
    if (!presenter || presenter.isBeingDismissed || presenter.isBeingPresented) {
        [completion completeWithStatus:CODENOMAD_QR_STATUS_UNAVAILABLE payload:nil];
        return;
    }
    CodeNomadQrScannerController *scanner =
        [[CodeNomadQrScannerController alloc] initWithTitle:title
                                                cancelTitle:cancelTitle
                                                 completion:completion];
    if (![scanner prepareSession]) {
        [completion completeWithStatus:CODENOMAD_QR_STATUS_UNAVAILABLE payload:nil];
        return;
    }
    UINavigationController *nav =
        [[UINavigationController alloc] initWithRootViewController:scanner];
    nav.overrideUserInterfaceStyle = UIUserInterfaceStyleDark;
    UINavigationBarAppearance *appearance = [[UINavigationBarAppearance alloc] init];
    [appearance configureWithOpaqueBackground];
    appearance.backgroundColor = [UIColor blackColor];
    appearance.titleTextAttributes = @{ NSForegroundColorAttributeName : [UIColor whiteColor] };
    nav.navigationBar.standardAppearance = appearance;
    nav.navigationBar.scrollEdgeAppearance = appearance;
    nav.navigationBar.compactAppearance = appearance;
    nav.navigationBar.tintColor = [UIColor whiteColor];
    nav.modalPresentationStyle = UIModalPresentationPageSheet;
    nav.presentationController.delegate = scanner;
    [presenter presentViewController:nav
                            animated:YES
                          completion:^{
                              [scanner flushPendingDismiss];
                          }];
}

void codenomad_ios_start_qr_scan(const char *title_utf8,
                                 const char *cancel_utf8,
                                 void *ctx,
                                 CodeNomadQrScanCallback callback) {
    @autoreleasepool {
        NSString *title =
            title_utf8 ? [NSString stringWithUTF8String:title_utf8] : @"";
        NSString *cancelTitle =
            cancel_utf8 ? [NSString stringWithUTF8String:cancel_utf8] : @"Cancel";
        if (!title) {
            title = @"";
        }
        if (!cancelTitle || cancelTitle.length == 0) {
            cancelTitle = @"Cancel";
        }
        CodeNomadQrCompletion *completion =
            [[CodeNomadQrCompletion alloc] initWithContext:ctx callback:callback];

        dispatch_async(dispatch_get_main_queue(), ^{
            if (![AVCaptureDevice defaultDeviceWithMediaType:AVMediaTypeVideo]) {
                [completion completeWithStatus:CODENOMAD_QR_STATUS_UNAVAILABLE payload:nil];
                return;
            }
            AVAuthorizationStatus status =
                [AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeVideo];
            switch (status) {
                case AVAuthorizationStatusAuthorized:
                    codenomad_present_scanner(title, cancelTitle, completion);
                    break;
                case AVAuthorizationStatusNotDetermined: {
                    [AVCaptureDevice requestAccessForMediaType:AVMediaTypeVideo
                                             completionHandler:^(BOOL granted) {
                                                 dispatch_async(dispatch_get_main_queue(), ^{
                                                     if (granted) {
                                                         codenomad_present_scanner(
                                                             title, cancelTitle, completion);
                                                     } else {
                                                         [completion
                                                             completeWithStatus:
                                                                 CODENOMAD_QR_STATUS_PERMISSION_DENIED
                                                                        payload:nil];
                                                     }
                                                 });
                                             }];
                    break;
                }
                case AVAuthorizationStatusDenied:
                case AVAuthorizationStatusRestricted:
                default:
                    [completion completeWithStatus:CODENOMAD_QR_STATUS_PERMISSION_DENIED
                                           payload:nil];
                    break;
            }
        });
    }
}
