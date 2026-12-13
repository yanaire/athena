#ifndef T3_SCREEN_MASK_H
#define T3_SCREEN_MASK_H

#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>

// Fixed reference for the single light, default-font 393 x 852 pt fixture.
// These are counts of dark pixels, not a runtime snapshot or a claimed OCR
// transcript. The bounds are relative to the top of the safe area in pixels.
// Each row includes twelve independent horizontal bins; a header/scene number
// alone cannot pass for the body. Reviewed against isolated 3x Rust/C renders.
typedef struct {
    int x0, y0, x1, y1;
    int bins[12];
} T3Region;

static inline bool t3_ink(const uint8_t *row, int x) {
    const uint8_t *rgb = row + 4*x;
    return rgb[0] + rgb[1] + rgb[2] < 600;
}

static inline bool t3_matches(const uint8_t *base, int width, int left, const T3Region *region) {
    int actual[12] = {0};
    for (int y = region->y0; y < region->y1; ++y) {
        const uint8_t *row = base + 4*width*y;
        for (int x = region->x0; x < region->x1; ++x) {
            int index = (x - region->x0)*12 / (region->x1 - region->x0);
            actual[index] += t3_ink(row,x-left);
        }
    }
    int error = 0, expected = 0;
    for (int i = 0; i < 12; ++i) {
        error += abs(actual[i] - region->bins[i]);
        expected += region->bins[i];
    }
    // Allow small rasterizer/color-space differences, not a missing line.
    return error*100 <= expected*16;
}

// Register a one-column-short capture once, before evaluating the masks.
// The fixture's folder begins at x=61 and its back arrow at x=69. Do not
// pick whichever alignment passes, or adjust individual regions separately.
typedef struct { int anchorX, left; } T3Crop;

// Pass a tightly packed, top-down RGBA screenshot of the entire display.
// Returns 0 on success; positive IDs identify a failed region, negative IDs
// distinguish geometry, the arrow's orientation, unexpected residual ink and invalid registration.
static inline int t3_screen_mask(const uint8_t *rgba, size_t bytes, int width, int height,
                                 int top, int bottom, int scene, T3Crop *crop) {
    *crop = (T3Crop){0};
    // XCUIScreen can trim one outer column from the 1179 px Simulator raster.
    // Use the exact captured stride; never stretch, shift or fill any region.
    if (!rgba || (width != 1178 && width != 1179) || height != 2556 ||
        bytes != 4u*(size_t)width*2556u ||
        top < 120 || top > 240 || bottom < 45 || bottom > 165 ||
        (scene != 1 && scene != 2)) return -1;
    const uint8_t *base = rgba + 4*width*top;
    static const T3Region home[] = {
        {42,51,300,126,   {36,284,151,249,110,197,189,212,193,254,312,61}}, // T3 Code
        {48,210,130,286,  {0,34,152,56,62,60,56,56,88,90,0,0}},           // folder
        {134,210,570,286, {273,428,286,243,260,310,402,360,221,321,316,221}},
        {134,288,500,345, {148,179,203,206,182,139,170,219,150,223,205,0}}
    };
    static const T3Region detail[] = {
        {56,54,111,120,   {0,0,4,50,70,90,90,68,18,0,0,0}}, // back
        {171,27,636,97,   {313,470,364,222,322,444,430,368,290,332,515,138}},
        {171,98,520,154,  {148,177,146,205,212,167,142,148,187,217,194,81}},
        {487,216,685,273, {0,121,133,80,124,89,93,100,108,121,123,37}}, // Read only
        // User question, assistant response, and local-fixture disclosure.
        {256,315,1100,387,{611,623,584,546,546,665,629,529,620,499,638,409}},
        {256,387,461,460, {59,128,182,149,130,156,184,160,218,164,134,44}},
        {42,507,1059,575, {593,704,741,765,579,687,706,741,653,677,674,561}},
        {42,576,877,645,  {579,472,521,572,535,511,606,610,595,494,571,422}},
        {42,700,1021,772, {589,545,634,692,680,723,610,598,633,627,649,386}},
        {42,773,500,840,  {204,285,396,364,247,194,318,301,331,282,361,207}}
    };
    const T3Region *regions = scene == 1 ? home : detail;
    size_t count = scene == 1 ? sizeof home/sizeof *home : sizeof detail/sizeof *detail;
    if (width == 1178) {
        const T3Region *icon = scene == 1 ? &home[1] : &detail[0];
        int expected = scene == 1 ? 61 : 69;
        for (int x = icon->x0-1; x < icon->x1 && !crop->anchorX; ++x) {
            for (int y = icon->y0; y < icon->y1; ++y) {
                if (t3_ink(base + 4*width*y,x)) {
                    crop->anchorX = x;
                    break;
                }
            }
        }
        crop->left = expected - crop->anchorX;
        if (crop->left != 0 && crop->left != 1) {
            crop->left = -1;
            return -4;
        }
    }
    int left = crop->left;
    for (size_t i = 0; i < count; ++i) {
        if (!t3_matches(base,width,left,&regions[i])) return (int)i+1;
    }
    if (scene == 2) {
        int chevron = 0;
        for (int y = 54; y < 120; ++y) {
            const uint8_t *row = base + 4*width*y;
            for (int x = 56; x < 111; ++x) {
                if (t3_ink(row,x-left)) chevron += (x >= 82) == (abs(y-87) > 11) ? 1 : -1;
            }
        }
        if (chevron < 185) return -2;
    }
    // No thread body on Home or keyboard/overlay below this short transcript.
    int stray = 0;
    for (int y = scene == 1 ? 362 : 864; y < height-top-bottom-18; ++y) {
        const uint8_t *row = base + 4*width*y;
        for (int x = 24; x < 1155; ++x) {
            if (t3_ink(row,x-left) && ++stray > 220) return -3;
        }
    }
    return 0;
}

#endif
