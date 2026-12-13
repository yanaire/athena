// No screen capture or Accessibility permission: only the launched process's
// on-screen window number. See developer.apple.com/videos/play/wwdc2019/701/
// and developer.apple.com/documentation/appkit/nsrunningapplication/terminate().
#import <AppKit/AppKit.h>
#import <CoreGraphics/CoreGraphics.h>
#include <stdio.h>

// The temporary extraction path contains Korean characters.
static NSString *normalized(NSURL *url) {
    return url.URLByResolvingSymlinksInPath.path.precomposedStringWithCanonicalMapping;
}

int main(int argc, const char **argv) {
    @autoreleasepool {
        if (argc != 4) return 2;
        int pid = [NSString stringWithUTF8String:argv[1]].intValue;
        long long closing = [NSString stringWithUTF8String:argv[3]].longLongValue;
        if (pid <= 1 || closing < 0) return 2;
        NSURL *bundle = [NSURL fileURLWithPath:[NSString stringWithUTF8String:argv[2]]];
        NSURL *exe = [bundle URLByAppendingPathComponent:@"Contents/MacOS/t3-code"];
        NSRunningApplication *app = [NSRunningApplication runningApplicationWithProcessIdentifier:pid];
        if (!app || ![app isFinishedLaunching]) return 3;
        if ([app isTerminated] || ![app.bundleIdentifier isEqualToString:@"local.t3code.rust.fixture"] ||
            ![normalized(app.bundleURL) isEqualToString:normalized(bundle)] ||
            ![normalized(app.executableURL) isEqualToString:normalized(exe)])
            return 2;

        NSArray *windows = CFBridgingRelease(CGWindowListCopyWindowInfo(
            kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements, kCGNullWindowID));
        if (!windows) return 2;
        unsigned int matched = 0;
        for (NSDictionary *window in windows) {
            if ([window[(__bridge NSString *)kCGWindowOwnerPID] intValue] != pid ||
                [window[(__bridge NSString *)kCGWindowLayer] intValue] != 0) continue;
            CGRect rect;
            if (!window[(__bridge NSString *)kCGWindowBounds] ||
                !CGRectMakeWithDictionaryRepresentation(
                    (__bridge CFDictionaryRef)window[(__bridge NSString *)kCGWindowBounds], &rect) ||
                rect.size.width < 640 || rect.size.height < 400) continue;
            if (matched) return 2;
            matched = [window[(__bridge NSString *)kCGWindowNumber] unsignedIntValue];
        }
        if (!matched) return 3;
        if (closing && (closing != matched || [app isTerminated] || ![app terminate])) return 2;
        printf("%u\n", matched);
        return 0;
    }
}
