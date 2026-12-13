// Compiled into the standalone UI-test runner, never the app. There is no
// import of the Rust bridge or access to the target's in-memory state.
#import <XCTest/XCTest.h>
#import <UIKit/UIKit.h>
#import <CommonCrypto/CommonDigest.h>
#import <math.h>
#import "ScreenMask.h"

#if !TARGET_OS_SIMULATOR || !TARGET_OS_IOS || !defined(__arm64__)
#error This test requires an arm64 iOS Simulator.
#endif

static double tick(void) {
    return NSProcessInfo.processInfo.systemUptime;
}

static NSString *digest(NSData *data) {
    unsigned char hash[CC_SHA256_DIGEST_LENGTH];
    CC_SHA256(data.bytes, (CC_LONG)data.length, hash);
    NSMutableString *text = [NSMutableString string];
    for (size_t i = 0; i < sizeof hash; ++i) [text appendFormat:@"%02x", hash[i]];
    return text;
}

static NSDictionary *observation(XCUIElement *element) {
    if (!element.exists) return nil;
    id value = element.value;
    if (![value isKindOfClass:NSString.class]) return nil;
    NSData *data = [value dataUsingEncoding:NSUTF8StringEncoding];
    id result = [NSJSONSerialization JSONObjectWithData:data options:0 error:NULL];
    return [result isKindOfClass:NSDictionary.class] ? result : nil;
}

static int compareScreen(XCUIScreenshot *shot, NSDictionary *trace, int scene) {
    CGImageRef image = shot.image.CGImage;
    if (!image || CGImageGetWidth(image) != 1179 || CGImageGetHeight(image) != 2556)
        return -10;
    NSMutableData *buffer = [NSMutableData dataWithLength:4*1179*2556];
    CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    if (!space) return -11;
    CGContextRef context = CGBitmapContextCreate(buffer.mutableBytes, 1179, 2556, 8, 4*1179,
        space, (CGBitmapInfo)kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big);
    CGColorSpaceRelease(space);
    if (!context) return -12;
    CGContextDrawImage(context, CGRectMake(0,0,1179,2556), image);
    CGContextRelease(context);
    return t3_screen_mask(buffer.bytes, buffer.length, 1179, 2556,
        (int)lround(3*[trace[@"top"] doubleValue]),
        (int)lround(3*[trace[@"bottom"] doubleValue]), scene);
}

@interface T3NavigationTests : XCTestCase
@end

@implementation T3NavigationTests

- (void)keep:(NSData *)data type:(NSString *)type name:(NSString *)name {
    XCTAttachment *file = [XCTAttachment attachmentWithData:data uniformTypeIdentifier:type];
    file.name = name;
    file.lifetime = XCTAttachmentLifetimeKeepAlways;
    [self addAttachment:file];
}

- (void)testHomeThreadHome {
    self.continueAfterFailure = NO;
    XCUIApplication *app = [XCUIApplication new];
    [app launch];
    XCTAssertTrue([app waitForState:XCUIApplicationStateRunningForeground timeout:15]);
    XCUIElement *surface = [[[app descendantsMatchingType:XCUIElementTypeAny]
         matchingIdentifier:@"t3.sim.fixture.surface"] firstMatch];

    NSArray *names = @[@"01-home", @"02-thread", @"03-return"];
    NSDictionary *first = nil;
    CGPoint target = CGPointZero;
    NSInteger lastDraw = 0;
    double sent = 0;

    for (int step = 0; step < 3; ++step) {
        const int scene = step == 1 ? 2 : 1;
        NSString *name = names[step];
        NSDictionary *trace = nil;
        XCUIScreenshot *shot = nil;
        double deadline = tick() + (step == 0 ? 12.0 : 8.0);
        int stable = 0, mask = -99;
        while (tick() < deadline && stable < 2) {
            @autoreleasepool {
                XCTAssertEqual(app.state, XCUIApplicationStateRunningForeground);
                XCTAssertEqual(app.alerts.count, 0U);
                trace = observation(surface);
                if (trace && [trace[@"scene"] intValue] == scene &&
                    [trace[@"frame"] integerValue] > lastDraw &&
                    [trace[@"downs"] intValue] == step && [trace[@"ups"] intValue] == step &&
                    [trace[@"top"] doubleValue] > 0 && [trace[@"bottom"] doubleValue] > 0) {
                    shot = XCUIScreen.mainScreen.screenshot;
                    mask = compareScreen(shot, trace, scene);
                    stable = mask == 0 ? stable+1 : 0;
                } else {
                    stable = 0;
                }
                if (stable < 2) [NSThread sleepForTimeInterval:0.12];
            }
        }
        if (stable != 2) {
            if (app.state == XCUIApplicationStateRunningForeground && app.alerts.count == 0) {
                [self keep:XCUIScreen.mainScreen.screenshot.PNGRepresentation
                      type:@"public.png" name:[@"failed-" stringByAppendingString:name]];
            }
            XCTFail(@"%@ missing stable OS frame; mask=%d, trace=%@",name,mask,trace);
            return;
        }
        NSData *png = shot.PNGRepresentation;
        [self keep:png type:@"public.png" name:name];
        XCTAssertGreaterThan(png.length, 0U);
        if (step == 0) first = trace;
        XCTAssertGreaterThan([trace[@"visit"] length], 0U);
        XCTAssertGreaterThan([trace[@"pid"] intValue], 0);
        for (NSString *key in @[@"pid",@"visit",@"width",@"height",@"scale",@"top",@"bottom",
                                @"left",@"right",@"pixelsX",@"pixelsY"]) {
            XCTAssertNotNil(trace[key]);
            XCTAssertEqualObjects(trace[key],first[key]);
        }
        XCTAssertEqual([trace[@"width"] doubleValue],393.0);
        XCTAssertEqual([trace[@"height"] doubleValue],852.0);
        XCTAssertEqual([trace[@"scale"] doubleValue],3.0);
        XCTAssertEqual([trace[@"left"] doubleValue],0.0);
        XCTAssertEqual([trace[@"right"] doubleValue],0.0);
        XCTAssertEqual([trace[@"pixelsX"] intValue],1179);
        XCTAssertEqual([trace[@"pixelsY"] intValue],2556);
        XCTAssertTrue(CGRectEqualToRect(app.frame,CGRectMake(0,0,393,852)));
        XCTAssertTrue(CGRectEqualToRect(surface.frame,app.frame));
        XCTAssertEqual([trace[@"cancels"] intValue],0);
        lastDraw = [trace[@"frame"] integerValue];
        if (step > 0) {
            // The scene must still have been the old one on the press.
            XCTAssertEqual([trace[@"downScene"] intValue],step);
            for (NSString *prefix in @[@"down",@"up"]) {
                XCTAssertEqualWithAccuracy([trace[[prefix stringByAppendingString:@"X"]] doubleValue],target.x,1.0);
                XCTAssertEqualWithAccuracy([trace[[prefix stringByAppendingString:@"Y"]] doubleValue],target.y,1.0);
            }
        }

        NSDictionary *event = @{
            @"kind":@"t3-navigation-v1", @"stage":name, @"draw":trace,
            @"tapTime":@(sent), @"observedTime":@(tick()), @"tapX":@(target.x), @"tapY":@(target.y),
            @"screenSHA256":digest(png), @"matches":@(stable), @"mask":@(mask)
        };
        [self keep:[NSJSONSerialization dataWithJSONObject:event options:0 error:NULL]
              type:@"public.json" name:[name stringByAppendingString:@"-trace"]];
        NSLog(@"T3Navigation %@ pid=%@ draw=%@ scene=%@ (%@,%@) mask=%d",name,
              trace[@"pid"],trace[@"frame"],trace[@"scene"],trace[@"upX"],trace[@"upY"],mask);

        if (step == 2) break;
        double top = [trace[@"top"] doubleValue];
        // Full-window origin, safe-area inset applied exactly once, in pt.
        target = step == 0 ? CGPointMake(393.0/2,top+96) : CGPointMake(28,top+29);
        XCTAssertTrue(surface.isHittable);
        XCTAssertEqual(app.alerts.count,0U);
        XCUICoordinate *origin = [app coordinateWithNormalizedOffset:CGVectorMake(0,0)];
        sent = tick();
        [[origin coordinateWithOffset:CGVectorMake(target.x,target.y)] tap];
    }
}
@end
