#ifndef T3_SIM_H
#define T3_SIM_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef struct {
    float width, height, scale, top, left, bottom, right;
} T3Size;

typedef struct {
    const uint8_t *rgba;
    size_t length;
    uint32_t width, height, scene;
} T3Frame;

enum { T3Draw = 0, T3Down = 1, T3Move = 2, T3Up = 3, T3Cancel = 4 };

_Static_assert(sizeof(T3Size) == 28 && offsetof(T3Size, right) == 24, "size ABI");
_Static_assert(sizeof(T3Frame) == 32 && offsetof(T3Frame, length) == 8 &&
               offsetof(T3Frame, width) == 16 && offsetof(T3Frame, scene) == 24, "frame ABI");

// One simulator window, main thread only; no concurrent or re-entrant access.
// View and touch coordinates are points, dimensions returned are pixels.
// Copy the premultiplied RGBA8 buffer BEFORE the next call, reset or thread
// exit. Never retain, write, free or hand its address to an async consumer.
// Null and all zeroes on failure. Scene 1 = Home, 2 = read-only conversation.
T3Frame t3_sim_frame(T3Size size, uint32_t phase, float x, float y);
void t3_sim_reset(void);

#endif
