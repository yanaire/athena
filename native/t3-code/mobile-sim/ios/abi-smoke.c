// Portable 64-bit C caller exercising the same by-value ABI used by UIKit.
// It does not use UIKit, simctl, a live account, or a macOS/iOS image.
#include "T3Sim.h"
#include <assert.h>
#include <inttypes.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static const T3Size phone = {320,568,1,44,0,34,0};

static T3Frame send_frame(T3Size size, uint32_t phase, float x, float y, uint32_t scene) {
    T3Frame frame = t3_sim_frame(size, phase, x, y);
    assert(frame.scene == scene);
    if (scene == 0) {
        assert(!frame.rgba && !frame.length && !frame.width && !frame.height);
        return frame;
    }
    assert(frame.rgba && frame.width == (uint32_t)ceilf(size.width * size.scale));
    assert(frame.height == (uint32_t)ceilf(size.height * size.scale));
    assert(frame.length == (size_t)frame.width * frame.height * 4);
    size_t dark = 0;
    for (size_t i = 0; i < frame.length; i += 4) {
        assert(frame.rgba[i + 3] == 255);
        dark += frame.rgba[i] < 150;
    }
    assert(dark > 100);
    return frame;
}

static size_t changed(const uint8_t *a, T3Frame frame) {
    size_t result = 0;
    for (size_t i = 0; i < frame.length; ++i) {
        result += abs((int)a[i] - frame.rgba[i]) > 5;
    }
    return result;
}

int main(void) {
    t3_sim_reset();
    T3Frame start = send_frame(phone,T3Draw,0,0,1);
    uint8_t *home = malloc(start.length);
    assert(home);
    memcpy(home,start.rgba,start.length);
    const float x = phone.width/2, y = phone.top+96;
    send_frame(phone,T3Down,x,y,1);
    T3Frame chat = send_frame(phone,T3Up,x,y,2);
    const size_t entered = changed(home, chat);
    assert(entered > 1000);
    send_frame(phone,T3Down,28,phone.top+29,2);
    T3Frame back = send_frame(phone,T3Up,28,phone.top+29,1);
    const size_t returned = changed(home, back);
    assert(returned < 100);
    printf("Home -> Thread -> Home: %zu bytes, %zu changed channels, %zu after Back\n",
           back.length, entered, returned);
    free(home);

    send_frame(phone,T3Down,x,y,1);
    send_frame(phone,T3Cancel,0,0,1);
    send_frame(phone,T3Up,x,y,1);
    send_frame(phone,T3Down,x,y,1);
    T3Size resized = phone;
    resized.top = 56;
    send_frame(resized,T3Draw,0,0,1);
    send_frame(resized,T3Up,x,y,1);
    send_frame(phone,T3Down,x,y,1);
    send_frame(phone,T3Up,-1,y,1);
    send_frame(phone,T3Move,NAN,0,0);
    send_frame(phone,UINT32_MAX,0,0,0);
    T3Size oversized = {2048,2048,4,0,0,0,0};
    send_frame(oversized,T3Draw,0,0,0);
    send_frame(phone,T3Draw,0,0,1);
    t3_sim_reset();
    puts("C ABI: cancel, resize, outside, nonfinite, bad phase, oversized, clean restart OK");
    return 0;
}
