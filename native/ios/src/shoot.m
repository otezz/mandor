// The iPhone's own screen for taking a picture. `shoot.rs` opens it and gets the picture.

#import <AVFoundation/AVFoundation.h>
#import <UIKit/UIKit.h>

// Both are called on the main thread: `taken` with a JPEG file's bytes, `ended` with why there is
// none, or null when the user went back.
typedef void (*Taken)(const uint8_t *picture, size_t len);
typedef void (*Ended)(const char *why);

UIViewController *mandor_front(void);

static NSString *const REFUSED =
    @"Allow the camera for Mandor in the iPhone's settings to take pictures.";
static NSString *const NO_CAMERA = @"This iPhone has no camera.";
static NSString *const NO_PICTURE = @"The camera gave no picture.";

@interface MandorShoot
    : NSObject <UIImagePickerControllerDelegate, UINavigationControllerDelegate>
@property(nonatomic) Taken taken;
@property(nonatomic) Ended ended;
@end

// The screen doesn't keep its delegate.
static MandorShoot *shown;

@implementation MandorShoot

- (void)imagePickerController:(UIImagePickerController *)picker
    didFinishPickingMediaWithInfo:(NSDictionary<UIImagePickerControllerInfoKey, id> *)info {
    UIImage *picture = info[UIImagePickerControllerOriginalImage];
    NSData *file = picture ? UIImageJPEGRepresentation(picture, 0.9) : nil;
    if (file) {
        self.taken(file.bytes, file.length);
    } else {
        self.ended(NO_PICTURE.UTF8String);
    }
    [picker dismissViewControllerAnimated:YES completion:nil];
}

- (void)imagePickerControllerDidCancel:(UIImagePickerController *)picker {
    self.ended(NULL);
    [picker dismissViewControllerAnimated:YES completion:nil];
}

@end

static void show(Taken taken, Ended ended) {
    UIViewController *under = mandor_front();
    if ([under isKindOfClass:UIImagePickerController.class]) return;
    if (!under) return ended(NULL);
    // The simulator has none, and offers its photos instead.
    UIImagePickerControllerSourceType source = TARGET_OS_SIMULATOR
                                                   ? UIImagePickerControllerSourceTypePhotoLibrary
                                                   : UIImagePickerControllerSourceTypeCamera;
    if (![UIImagePickerController isSourceTypeAvailable:source]) {
        return ended(NO_CAMERA.UTF8String);
    }
    shown = [MandorShoot new];
    shown.taken = taken;
    shown.ended = ended;
    UIImagePickerController *camera = [UIImagePickerController new];
    camera.sourceType = source;
    camera.delegate = shown;
    // Rune's own view stays in its window underneath.
    camera.modalPresentationStyle = UIModalPresentationOverFullScreen;
    [under.view endEditing:YES];
    [under presentViewController:camera animated:YES completion:nil];
}

void mandor_shoot(Taken taken, Ended ended) {
    [AVCaptureDevice requestAccessForMediaType:AVMediaTypeVideo
                             completionHandler:^(BOOL allowed) {
                               dispatch_async(dispatch_get_main_queue(), ^{
                                 if (allowed) {
                                     show(taken, ended);
                                 } else {
                                     ended(REFUSED.UTF8String);
                                 }
                               });
                             }];
}
