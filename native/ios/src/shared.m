// The folder that the app has together with its part in the share sheet, `share/share.m`.

#import <Foundation/Foundation.h>

static NSString *const GROUP = @"group.com.otezz.mandor-native.trial";

bool mandor_shared_folder(char *path, size_t size) {
    @autoreleasepool {
        NSURL *folder = [NSFileManager.defaultManager
            containerURLForSecurityApplicationGroupIdentifier:GROUP];
        folder = [folder URLByAppendingPathComponent:@"Shared"];
        return [folder getFileSystemRepresentation:path maxLength:size];
    }
}
