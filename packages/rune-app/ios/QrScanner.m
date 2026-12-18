#import <AVFoundation/AVFoundation.h>
#import <Foundation/Foundation.h>
#import <QuartzCore/QuartzCore.h>
#import <UIKit/UIKit.h>

typedef void (*CodeNomadQrScanCallback)(void *ctx, int32_t status, const char *payload_utf8);

static const int32_t CODENOMAD_QR_STATUS_SCANNED = 0;
static const int32_t CODENOMAD_QR_STATUS_CANCELLED = 1;
static const int32_t CODENOMAD_QR_STATUS_PERMISSION_DENIED = 2;
static const int32_t CODENOMAD_QR_STATUS_UNAVAILABLE = 3;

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
@property (nonatomic, strong) AVCaptureSession *session;
@property (nonatomic, strong) AVCaptureVideoPreviewLayer *previewLayer;
@property (nonatomic, strong) dispatch_queue_t sessionQueue;
@property (nonatomic, strong) CodeNomadQrCompletion *completion;
@property (nonatomic, copy) NSString *cancelTitle;
@property (nonatomic, assign) BOOL sessionConfigured;
@property (nonatomic, assign) BOOL handled;
- (instancetype)initWithTitle:(NSString *)title
                  cancelTitle:(NSString *)cancelTitle
                   completion:(CodeNomadQrCompletion *)completion;
- (BOOL)prepareSession;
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
    if (![session canAddInput:input]) {
        return NO;
    }
    [session addInput:input];

    AVCaptureMetadataOutput *output = [[AVCaptureMetadataOutput alloc] init];
    if (![session canAddOutput:output]) {
        return NO;
    }
    [session addOutput:output];
    if (![output.availableMetadataObjectTypes containsObject:AVMetadataObjectTypeQRCode]) {
        return NO;
    }
    [output setMetadataObjectsDelegate:self queue:dispatch_get_main_queue()];
    output.metadataObjectTypes = @[ AVMetadataObjectTypeQRCode ];

    self.session = session;
    self.sessionConfigured = YES;
    return YES;
}

- (void)viewDidLoad {
    [super viewDidLoad];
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
    }
}

- (void)viewWillAppear:(BOOL)animated {
    [super viewWillAppear:animated];
    [self startSession];
}

- (void)viewWillDisappear:(BOOL)animated {
    [super viewWillDisappear:animated];
    [self stopSession];
}

- (void)viewDidLayoutSubviews {
    [super viewDidLayoutSubviews];
    if (!self.previewLayer) {
        return;
    }
    self.previewLayer.frame = self.view.bounds;
    AVCaptureConnection *connection = self.previewLayer.connection;
    UIWindowScene *scene = self.view.window.windowScene;
    if (!connection || !scene) {
        return;
    }
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
#if defined(__IPHONE_17_0) && __IPHONE_OS_VERSION_MAX_ALLOWED >= __IPHONE_17_0
    if (@available(iOS 17.0, *)) {
        CGFloat angle = 90.0;
        switch (scene.interfaceOrientation) {
            case UIInterfaceOrientationPortrait:
                angle = 90.0;
                break;
            case UIInterfaceOrientationPortraitUpsideDown:
                angle = 270.0;
                break;
            case UIInterfaceOrientationLandscapeLeft:
                angle = 180.0;
                break;
            case UIInterfaceOrientationLandscapeRight:
                angle = 0.0;
                break;
            default:
                return;
        }
        if ([connection isVideoRotationAngleSupported:angle]) {
            connection.videoRotationAngle = angle;
        }
        return;
    }
#endif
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

- (void)finishWithStatus:(int32_t)status payload:(NSString *)payload dismiss:(BOOL)dismiss {
    if (self.handled || self.completion.finished) {
        return;
    }
    self.handled = YES;
    [self stopSession];
    CodeNomadQrCompletion *completion = self.completion;
    if (dismiss && self.presentingViewController) {
        [self dismissViewControllerAnimated:YES
                                 completion:^{
                                     [completion completeWithStatus:status payload:payload];
                                 }];
    } else {
        [completion completeWithStatus:status payload:payload];
    }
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
    UIWindow *targetWindow = nil;
    for (UIScene *scene in UIApplication.sharedApplication.connectedScenes) {
        if (![scene isKindOfClass:[UIWindowScene class]]) {
            continue;
        }
        UIWindowScene *windowScene = (UIWindowScene *)scene;
        for (UIWindow *window in windowScene.windows) {
            if (window.isKeyWindow) {
                targetWindow = window;
                break;
            }
            if (!targetWindow) {
                targetWindow = window;
            }
        }
        if (targetWindow && windowScene.activationState == UISceneActivationStateForegroundActive) {
            break;
        }
    }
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
    if (!presenter || presenter.isBeingDismissed) {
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
    nav.modalPresentationStyle = UIModalPresentationPageSheet;
    nav.presentationController.delegate = scanner;
    [presenter presentViewController:nav animated:YES completion:nil];
}

void codenomad_ios_start_qr_scan(const char *title_utf8,
                                 const char *cancel_utf8,
                                 void *ctx,
                                 CodeNomadQrScanCallback callback) {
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
        AVAuthorizationStatus status =
            [AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeVideo];
        switch (status) {
            case AVAuthorizationStatusAuthorized:
                codenomad_present_scanner(title, cancelTitle, completion);
                break;
            case AVAuthorizationStatusNotDetermined:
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
            case AVAuthorizationStatusDenied:
            case AVAuthorizationStatusRestricted:
            default:
                [completion completeWithStatus:CODENOMAD_QR_STATUS_PERMISSION_DENIED payload:nil];
                break;
        }
    });
}
