// What the camera sees, until a code of Mandor's is in it. `scan.rs` opens it and knows the codes.

#import <AVFoundation/AVFoundation.h>
#import <UIKit/UIKit.h>

// Both are called on the main thread. `seen` tells whether the code is Mandor's; `ended` gets why
// there is none, or null when the user went back.
typedef bool (*Seen)(const char *code);
typedef void (*Ended)(const char *why);

// What is in front in the app, also for `shoot.m`.
UIViewController *mandor_front(void);

static NSString *const HINT = @"Point the camera at the code that mandor status shows";
static NSString *const OTHER =
    @"This isn't Mandor's code. Run mandor status on the computer to see it";
static NSString *const REFUSED = @"Allow the camera for Mandor in the iPhone's settings to scan.";
static NSString *const NO_CAMERA = @"This iPhone has no camera.";
static NSString *const BUSY = @"The camera doesn't start. Is another app using it?";

@interface MandorScan : UIViewController <AVCaptureMetadataOutputObjectsDelegate>
@end

@implementation MandorScan {
    Seen _seen;
    Ended _ended;
    BOOL _done;
    UILabel *_words;
    // None in the simulator.
    AVCaptureSession *_session;
    AVCaptureVideoPreviewLayer *_picture;
    // Starting and stopping the camera block for a while, and have to stay in order.
    dispatch_queue_t _queue;
}

- (instancetype)initWithSession:(AVCaptureSession *)session seen:(Seen)seen ended:(Ended)ended {
    self = [super initWithNibName:nil bundle:nil];
    _session = session;
    _seen = seen;
    _ended = ended;
    _queue = dispatch_queue_create("mandor.scan", DISPATCH_QUEUE_SERIAL);
    // Rune's own view stays in its window underneath.
    self.modalPresentationStyle = UIModalPresentationOverFullScreen;
    self.modalPresentationCapturesStatusBarAppearance = YES;
    return self;
}

- (UIStatusBarStyle)preferredStatusBarStyle {
    return UIStatusBarStyleLightContent;
}

static UILabel *label(NSString *text) {
    UILabel *label = [UILabel new];
    label.text = text;
    label.textColor = UIColor.whiteColor;
    label.textAlignment = NSTextAlignmentCenter;
    label.numberOfLines = 0;
    label.font = [UIFont preferredFontForTextStyle:UIFontTextStyleCallout];
    label.adjustsFontForContentSizeCategory = YES;
    label.translatesAutoresizingMaskIntoConstraints = NO;
    return label;
}

- (UIView *)box:(UILabel *)words in:(UIView *)box {
    const CGFloat pad = 14;
    box.backgroundColor = [UIColor colorWithWhite:0 alpha:0.75];
    box.layer.cornerRadius = 10;
    box.translatesAutoresizingMaskIntoConstraints = NO;
    [box addSubview:words];
    [self.view addSubview:box];
    [NSLayoutConstraint activateConstraints:@[
        [words.topAnchor constraintEqualToAnchor:box.topAnchor constant:pad],
        [words.bottomAnchor constraintEqualToAnchor:box.bottomAnchor constant:-pad],
        [words.leadingAnchor constraintEqualToAnchor:box.leadingAnchor constant:pad],
        [words.trailingAnchor constraintEqualToAnchor:box.trailingAnchor constant:-pad],
    ]];
    return box;
}

- (void)viewDidLoad {
    [super viewDidLoad];
    self.view.backgroundColor = UIColor.blackColor;
    self.view.accessibilityViewIsModal = YES;
    if (_session) {
        _picture = [AVCaptureVideoPreviewLayer layerWithSession:_session];
        _picture.videoGravity = AVLayerVideoGravityResizeAspectFill;
        [self.view.layer addSublayer:_picture];
    }

    _words = label(HINT);
    UIView *top = [self box:_words in:[UIView new]];
    UIControl *cancel = [UIControl new];
    [cancel addTarget:self action:@selector(cancel) forControlEvents:UIControlEventTouchUpInside];
    cancel.isAccessibilityElement = YES;
    cancel.accessibilityLabel = @"Cancel";
    cancel.accessibilityTraits = UIAccessibilityTraitButton;
    UIView *bottom = [self box:label(@"Cancel") in:cancel];

    UILayoutGuide *safe = self.view.safeAreaLayoutGuide;
    const CGFloat edge = 24;
    [NSLayoutConstraint activateConstraints:@[
        [top.topAnchor constraintEqualToAnchor:safe.topAnchor constant:edge],
        [top.centerXAnchor constraintEqualToAnchor:safe.centerXAnchor],
        [top.leadingAnchor constraintGreaterThanOrEqualToAnchor:safe.leadingAnchor constant:edge],
        [bottom.bottomAnchor constraintEqualToAnchor:safe.bottomAnchor constant:-edge],
        [bottom.leadingAnchor constraintEqualToAnchor:safe.leadingAnchor constant:edge],
        [bottom.trailingAnchor constraintEqualToAnchor:safe.trailingAnchor constant:-edge],
    ]];

    [NSNotificationCenter.defaultCenter addObserver:self
                                           selector:@selector(broke)
                                               name:AVCaptureSessionRuntimeErrorNotification
                                             object:_session];
}

- (void)viewDidLayoutSubviews {
    [super viewDidLayoutSubviews];
    _picture.frame = self.view.bounds;
    // The two enums name the same directions with the same numbers.
    UIInterfaceOrientation way = self.view.window.windowScene.interfaceOrientation;
    if (way != UIInterfaceOrientationUnknown && _picture.connection.supportsVideoOrientation) {
        _picture.connection.videoOrientation = (AVCaptureVideoOrientation)way;
    }
}

- (void)viewWillAppear:(BOOL)animated {
    [super viewWillAppear:animated];
    AVCaptureSession *session = _session;
    dispatch_async(_queue, ^{
      [session startRunning];
    });
}

- (void)viewDidAppear:(BOOL)animated {
    [super viewDidAppear:animated];
#if TARGET_OS_SIMULATOR
    // There is no camera to hold a code in front of: these are seen instead, one every 2 seconds.
    NSString *codes = NSProcessInfo.processInfo.environment[@"MANDOR_SCAN"];
    int64_t wait = 0;
    for (NSString *code in [codes componentsSeparatedByString:@" "]) {
        wait += 2 * NSEC_PER_SEC;
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, wait), dispatch_get_main_queue(), ^{
          [self saw:@[ code ]];
        });
    }
#endif
}

- (void)captureOutput:(AVCaptureOutput *)output
    didOutputMetadataObjects:(NSArray<__kindof AVMetadataObject *> *)objects
              fromConnection:(AVCaptureConnection *)connection {
    NSMutableArray<NSString *> *codes = [NSMutableArray array];
    for (AVMetadataObject *object in objects) {
        if (![object isKindOfClass:AVMetadataMachineReadableCodeObject.class]) continue;
        NSString *code = ((AVMetadataMachineReadableCodeObject *)object).stringValue;
        if (code) [codes addObject:code];
    }
    [self saw:codes];
}

- (void)saw:(NSArray<NSString *> *)codes {
    if (_done || codes.count == 0) return;
    for (NSString *code in codes) {
        const char *text = code.UTF8String;
        if (text && _seen(text)) return [self close];
    }
    if ([_words.text isEqualToString:OTHER]) return;
    _words.text = OTHER;
    UIAccessibilityPostNotification(UIAccessibilityAnnouncementNotification, OTHER);
}

- (void)broke {
    dispatch_async(dispatch_get_main_queue(), ^{
      [self end:BUSY];
    });
}

- (void)cancel {
    [self end:nil];
}

- (BOOL)accessibilityPerformEscape {
    [self cancel];
    return YES;
}

- (void)end:(NSString *)why {
    if (_done) return;
    _ended(why.UTF8String);
    [self close];
}

- (void)close {
    _done = YES;
    AVCaptureSession *session = _session;
    dispatch_async(_queue, ^{
      [session stopRunning];
    });
    [self dismissViewControllerAnimated:YES completion:nil];
}

@end

UIViewController *mandor_front(void) {
    for (UIScene *scene in UIApplication.sharedApplication.connectedScenes) {
        if (![scene isKindOfClass:UIWindowScene.class]) continue;
        for (UIWindow *window in ((UIWindowScene *)scene).windows) {
            if (!window.isKeyWindow) continue;
            UIViewController *front = window.rootViewController;
            while (front.presentedViewController) front = front.presentedViewController;
            return front;
        }
    }
    return nil;
}

static void show(Seen seen, Ended ended) {
    UIViewController *under = mandor_front();
    if ([under isKindOfClass:MandorScan.class]) return;
    if (!under) return ended(BUSY.UTF8String);

    AVCaptureDevice *camera = [AVCaptureDevice defaultDeviceWithMediaType:AVMediaTypeVideo];
    AVCaptureSession *session = camera ? [AVCaptureSession new] : nil;
    MandorScan *scan = [[MandorScan alloc] initWithSession:session seen:seen ended:ended];
    if (camera) {
        AVCaptureDeviceInput *input = [AVCaptureDeviceInput deviceInputWithDevice:camera error:nil];
        AVCaptureMetadataOutput *output = [AVCaptureMetadataOutput new];
        if (!input || ![session canAddInput:input]) return ended(BUSY.UTF8String);
        [session addInput:input];
        if (![session canAddOutput:output]) return ended(BUSY.UTF8String);
        [session addOutput:output];
        // Asking for a type that it doesn't have throws.
        if (![output.availableMetadataObjectTypes containsObject:AVMetadataObjectTypeQRCode]) {
            return ended(BUSY.UTF8String);
        }
        output.metadataObjectTypes = @[ AVMetadataObjectTypeQRCode ];
        [output setMetadataObjectsDelegate:scan queue:dispatch_get_main_queue()];
    } else if (!TARGET_OS_SIMULATOR || !NSProcessInfo.processInfo.environment[@"MANDOR_SCAN"]) {
        return ended(NO_CAMERA.UTF8String);
    }
    [under.view endEditing:YES];
    [under presentViewController:scan animated:YES completion:nil];
}

void mandor_scan(Seen seen, Ended ended) {
    [AVCaptureDevice requestAccessForMediaType:AVMediaTypeVideo
                             completionHandler:^(BOOL allowed) {
                               dispatch_async(dispatch_get_main_queue(), ^{
                                 if (allowed) {
                                     show(seen, ended);
                                 } else {
                                     ended(REFUSED.UTF8String);
                                 }
                               });
                             }];
}
