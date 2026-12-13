// Simulator-only display/input bridge. The Rust crate owns every screen,
// hit test and navigation transition; this file knows no thread IDs or rows.
#import <UIKit/UIKit.h>
#import <TargetConditionals.h>
#import "T3Sim.h"

#if !TARGET_OS_SIMULATOR || !TARGET_OS_IOS || !defined(__arm64__)
#error This fixture requires the arm64 iOS Simulator.
#endif

@interface T3Surface : UIView
@property(nonatomic, strong) UIImage *frameImage;
@property(nonatomic, weak) UITouch *finger;
#if T3_SIM_FRAME_TRACE
@property(nonatomic) uint32_t frameScene;
#endif
@end

@implementation T3Surface

- (void)present:(uint32_t)phase point:(CGPoint)point {
    if (!self.window || CGRectIsEmpty(self.bounds)) return;
    CGSize size = self.bounds.size;
    UIEdgeInsets inset = self.safeAreaInsets;
    CGFloat scale = self.traitCollection.displayScale;
    T3Size metrics = {
        (float)size.width, (float)size.height, (float)scale,
        (float)inset.top, (float)inset.left, (float)inset.bottom, (float)inset.right
    };
    T3Frame frame = t3_sim_frame(metrics, phase, (float)point.x, (float)point.y);
    self.frameImage = nil;
    [self setNeedsDisplay];
    if (!frame.rgba || !frame.width || !frame.height || frame.width > 8192 ||
        frame.height > 8192 || (uint64_t)frame.width * frame.height > 4194304 ||
        frame.length != (size_t)frame.width * frame.height * 4) return;

    // The Rust buffer is borrowed. The synchronous copy is owned by UIKit.
    NSData *copy = [NSData dataWithBytes:frame.rgba length:frame.length];
    CGDataProviderRef provider = CGDataProviderCreateWithCFData((__bridge CFDataRef)copy);
    if (!provider) return;
    CGColorSpaceRef color = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    if (!color) {
        CGDataProviderRelease(provider);
        return;
    }
    CGImageRef image = CGImageCreate(frame.width, frame.height, 8, 32, frame.width * 4,
        color, (CGBitmapInfo)kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big,
        provider, NULL, false, kCGRenderingIntentDefault);
    CGColorSpaceRelease(color);
    CGDataProviderRelease(provider);
    if (!image) return;
    self.frameImage = [UIImage imageWithCGImage:image scale:scale orientation:UIImageOrientationUp];
    CGImageRelease(image);
#if T3_SIM_FRAME_TRACE
    self.frameScene = frame.scene;
#endif
}

- (void)layoutSubviews {
    [super layoutSubviews];
    [self present:T3Draw point:CGPointZero];
}

- (void)safeAreaInsetsDidChange {
    [super safeAreaInsetsDidChange];
    [self setNeedsLayout];
}

- (void)drawRect:(CGRect)rect {
    [UIColor.whiteColor setFill];
    UIRectFill(self.bounds);
    if (!self.frameImage) return;
    [self.frameImage drawInRect:self.bounds];
#if T3_SIM_FRAME_TRACE
    // A local draw diagnostic, not a screen map or proof of a real tap.
    UIEdgeInsets edge = self.safeAreaInsets;
    CGImageRef image = self.frameImage.CGImage;
    NSLog(@"T3Sim draw scene=%u view=%.1fx%.1f scale=%.1f safe=%.1f,%.1f,%.1f,%.1f pixels=%zux%zu",
          (unsigned)self.frameScene, self.bounds.size.width, self.bounds.size.height,
          self.frameImage.scale, edge.top, edge.left, edge.bottom, edge.right,
          CGImageGetWidth(image), CGImageGetHeight(image));
#endif
}

- (void)touchesBegan:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
    UITouch *touch = touches.anyObject;
    if (self.finger || !touch) return;
    self.finger = touch;
    [self present:T3Down point:[touch locationInView:self]];
}

- (void)touchesMoved:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
    UITouch *touch = self.finger;
    if (touch && [touches containsObject:touch]) {
        [self present:T3Move point:[touch locationInView:self]];
    }
}

- (void)touchesEnded:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
    UITouch *touch = self.finger;
    if (touch && [touches containsObject:touch]) {
        self.finger = nil;
        [self present:T3Up point:[touch locationInView:self]];
    }
}

- (void)cancelInput {
    self.finger = nil;
    [self present:T3Cancel point:CGPointZero];
}

- (void)touchesCancelled:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
    [self cancelInput];
}

@end

@interface T3Window : UIResponder <UIWindowSceneDelegate>
@property(nonatomic, strong) UIWindow *window;
@property(nonatomic, strong) T3Surface *surface;
@end

@implementation T3Window

- (void)scene:(UIScene *)scene willConnectToSession:(UISceneSession *)session
      options:(UISceneConnectionOptions *)options {
    if (![scene isKindOfClass:[UIWindowScene class]]) return;
    t3_sim_reset();
    self.window = [[UIWindow alloc] initWithWindowScene:(UIWindowScene *)scene];
    self.surface = [[T3Surface alloc] initWithFrame:self.window.bounds];
    self.surface.backgroundColor = UIColor.whiteColor;
    self.surface.multipleTouchEnabled = NO;
    UIViewController *controller = [UIViewController new];
    controller.view = self.surface;
    self.window.rootViewController = controller;
    [self.window makeKeyAndVisible];
    [self.surface setNeedsLayout];
}

- (void)sceneWillResignActive:(UIScene *)scene {
    [self.surface cancelInput];
}

- (void)sceneDidBecomeActive:(UIScene *)scene {
    [self.surface setNeedsLayout];
}

- (void)sceneDidDisconnect:(UIScene *)scene {
    self.surface.frameImage = nil;
    self.surface = nil;
    self.window = nil;
    t3_sim_reset();
}

@end

@interface T3Application : UIResponder <UIApplicationDelegate>
@end
@implementation T3Application
@end

int main(int argc, char **argv) {
    @autoreleasepool {
        return UIApplicationMain(argc, argv, nil, NSStringFromClass(T3Application.class));
    }
}
