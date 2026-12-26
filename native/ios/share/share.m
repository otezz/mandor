// Mandor in the share sheet: puts what it gets where the app finds it (`src/shared.rs` reads it),
// and opens the app, which asks for the session.

#import <ImageIO/ImageIO.h>
#import <UIKit/UIKit.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>

static NSString *const GROUP = @"group.com.otezz.mandor-native.trial";
static NSString *const FAILED = @"Mandor can't take this";
static NSString *const OPEN_IT = @"Open Mandor to choose a session for it";
// More than Mandor sends of a picture.
static const int LONGEST_SIDE = 3000;

@interface MandorShare : UIViewController
@end

@implementation MandorShare {
    BOOL _begun;
    // The folder is only named so that the app takes it once everything is in it.
    NSURL *_filling;
    NSURL *_ready;
    dispatch_group_t _loading;
    NSMutableArray<NSString *> *_texts;
    BOOL _failed;
}

- (void)viewDidAppear:(BOOL)animated {
    [super viewDidAppear:animated];
    if (_begun) {
        return;
    }
    _begun = YES;
    NSFileManager *files = NSFileManager.defaultManager;
    NSURL *shared = [[files containerURLForSecurityApplicationGroupIdentifier:GROUP]
        URLByAppendingPathComponent:@"Shared"];
    NSString *name = NSUUID.UUID.UUIDString;
    _ready = [shared URLByAppendingPathComponent:name];
    _filling = [_ready URLByAppendingPathExtension:@"part"];
    if (!shared || ![files createDirectoryAtURL:_filling
                       withIntermediateDirectories:YES
                                        attributes:nil
                                             error:nil]) {
        return [self say:FAILED];
    }
    _loading = dispatch_group_create();
    _texts = [NSMutableArray new];
    NSUInteger number = 0;
    for (NSExtensionItem *item in self.extensionContext.inputItems) {
        NSString *title = item.attributedTitle.string ?: item.attributedContentText.string;
        if (title.length) {
            [self write:title as:@"title"];
        }
        for (NSItemProvider *one in item.attachments) {
            [self load:one number:number++];
        }
    }
    dispatch_group_notify(_loading, dispatch_get_main_queue(), ^{
        [self finish];
    });
}

- (void)write:(NSString *)text as:(NSString *)name {
    [text writeToURL:[_filling URLByAppendingPathComponent:name]
          atomically:NO
            encoding:NSUTF8StringEncoding
               error:nil];
}

- (void)load:(NSItemProvider *)one number:(NSUInteger)number {
    BOOL file = [one hasItemConformingToTypeIdentifier:UTTypeFileURL.identifier];
    for (UTType *type in @[ UTTypeURL, UTTypePlainText ]) {
        if (!file && [one hasItemConformingToTypeIdentifier:type.identifier]) {
            return [self loadText:one type:type.identifier];
        }
    }
    NSString *best = nil;
    for (NSString *name in one.registeredTypeIdentifiers) {
        UTType *type = [UTType typeWithIdentifier:name];
        BOOL data = [type conformsToType:UTTypeData] && ![type conformsToType:UTTypeURL];
        if (data && (!best || [type conformsToType:UTTypeJPEG])) {
            best = name;
        }
    }
    if (!best) {
        _failed = YES;
        return;
    }
    NSURL *folder =
        [_filling URLByAppendingPathComponent:[NSString stringWithFormat:@"files/%03lu", number]];
    dispatch_group_enter(_loading);
    [one loadFileRepresentationForTypeIdentifier:best
                               completionHandler:^(NSURL *from, NSError *error) {
                                   // The file is gone when this returns.
                                   BOOL kept = from && [self keep:from in:folder type:best];
                                   dispatch_async(dispatch_get_main_queue(), ^{
                                       self->_failed |= !kept;
                                       dispatch_group_leave(self->_loading);
                                   });
                               }];
}

- (void)loadText:(NSItemProvider *)one type:(NSString *)type {
    dispatch_group_enter(_loading);
    [one loadItemForTypeIdentifier:type
                           options:nil
                 completionHandler:^(id<NSSecureCoding> given, NSError *error) {
                     id item = given;
                     NSString *text = nil;
                     if ([item isKindOfClass:NSURL.class]) {
                         text = [item absoluteString];
                     } else if ([item isKindOfClass:NSString.class]) {
                         text = item;
                     } else if ([item isKindOfClass:NSAttributedString.class]) {
                         text = [item string];
                     } else if ([item isKindOfClass:NSData.class]) {
                         text = [[NSString alloc] initWithData:item encoding:NSUTF8StringEncoding];
                     }
                     dispatch_async(dispatch_get_main_queue(), ^{
                         if (text.length && ![self->_texts containsObject:text]) {
                             [self->_texts addObject:text];
                         }
                         self->_failed |= !text;
                         dispatch_group_leave(self->_loading);
                     });
                 }];
}

- (BOOL)keep:(NSURL *)from in:(NSURL *)folder type:(NSString *)name {
    NSFileManager *files = NSFileManager.defaultManager;
    [files createDirectoryAtURL:folder withIntermediateDirectories:YES attributes:nil error:nil];
    NSURL *to = [folder URLByAppendingPathComponent:from.lastPathComponent];
    UTType *type = [UTType typeWithIdentifier:name];
    BOOL known = NO;
    for (UTType *one in @[ UTTypeJPEG, UTTypePNG, UTTypeGIF, UTTypeWebP ]) {
        known |= [type conformsToType:one];
    }
    if ([type conformsToType:UTTypeImage] && !known && [self convert:from beside:to]) {
        return YES;
    }
    return [files copyItemAtURL:from toURL:to error:nil];
}

// The camera's own kind of picture is one that Mandor can't show or send as a picture.
- (BOOL)convert:(NSURL *)from beside:(NSURL *)to {
    NSURL *jpeg = [to.URLByDeletingPathExtension URLByAppendingPathExtension:@"jpg"];
    CGImageSourceRef source = CGImageSourceCreateWithURL((__bridge CFURLRef)from, NULL);
    if (!source) {
        return NO;
    }
    // Never the whole picture in memory, of which an extension gets little.
    NSDictionary *options = @{
        (id)kCGImageSourceCreateThumbnailFromImageAlways : @YES,
        (id)kCGImageSourceCreateThumbnailWithTransform : @YES,
        (id)kCGImageSourceThumbnailMaxPixelSize : @(LONGEST_SIDE),
    };
    CGImageRef picture =
        CGImageSourceCreateThumbnailAtIndex(source, 0, (__bridge CFDictionaryRef)options);
    CFRelease(source);
    if (!picture) {
        return NO;
    }
    CGImageDestinationRef made = CGImageDestinationCreateWithURL(
        (__bridge CFURLRef)jpeg, (__bridge CFStringRef)UTTypeJPEG.identifier, 1, NULL);
    BOOL written = NO;
    if (made) {
        NSDictionary *quality = @{(id)kCGImageDestinationLossyCompressionQuality : @0.9};
        CGImageDestinationAddImage(made, picture, (__bridge CFDictionaryRef)quality);
        written = CGImageDestinationFinalize(made);
        CFRelease(made);
    }
    CGImageRelease(picture);
    return written;
}

- (void)finish {
    NSFileManager *files = NSFileManager.defaultManager;
    if (_texts.count) {
        [self write:[_texts componentsJoinedByString:@"\n"] as:@"text"];
    }
    BOOL any = [files contentsOfDirectoryAtURL:_filling
                    includingPropertiesForKeys:nil
                                       options:0
                                         error:nil]
                   .count > 0;
    if (_failed || !any || ![files moveItemAtURL:_filling toURL:_ready error:nil]) {
        [files removeItemAtURL:_filling error:nil];
        return [self say:FAILED];
    }
    [self openMandor];
}

// An extension has no call of its own for this, but the application is among its responders.
- (void)openMandor {
    SEL open = @selector(openURL:options:completionHandler:);
    UIResponder *one = self;
    while (one && !([one isKindOfClass:NSClassFromString(@"UIApplication")] &&
                    [one respondsToSelector:open])) {
        one = one.nextResponder;
    }
    if (!one) {
        return [self say:OPEN_IT];
    }
    void (*call)(id, SEL, NSURL *, NSDictionary *, void (^)(BOOL)) =
        (void *)[one methodForSelector:open];
    call(one, open, [NSURL URLWithString:@"mandor://shared"], @{}, ^(BOOL opened) {
        opened ? [self close] : [self say:OPEN_IT];
    });
}

- (void)say:(NSString *)words {
    UIAlertController *alert =
        [UIAlertController alertControllerWithTitle:words
                                            message:nil
                                     preferredStyle:UIAlertControllerStyleAlert];
    [alert addAction:[UIAlertAction actionWithTitle:@"OK"
                                              style:UIAlertActionStyleDefault
                                            handler:^(UIAlertAction *action) {
                                                [self close];
                                            }]];
    [self presentViewController:alert animated:YES completion:nil];
}

- (void)close {
    [self.extensionContext completeRequestReturningItems:@[] completionHandler:nil];
}

@end
