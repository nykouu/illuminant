/* SPDX-License-Identifier: GPL-3.0-or-later
 * Stands in for Alienware's LightFX under Wine and Proton, so that the lighting
 * games made for it reaches Illuminant. Written from the public interface. */
#include "lights.h"

enum { OK, FAILURE, NO_INIT, NO_DEVICE, NO_LIGHT, TOO_SMALL };
enum { MORPH = 1, PULSE = 2 };
typedef struct { BYTE r, g, b, brightness; } Color;
typedef struct { DWORD color, other; int action; } One;

/* One device with nine lights: three by three, from the top left. Games name
 * places in a cube of 27; how far back something is doesn't matter here. */
#define LIGHTS 9
static One next[LIGHTS];
static DWORD every = 1000;

static DWORD packed(BYTE r, BYTE g, BYTE b, BYTE brightness) {
    DWORD k = brightness + (brightness > 127);
    return dim(r | (DWORD)g << 8 | (DWORD)b << 16, k);
}
static DWORD of(const Color *c) { return c ? packed(c->r, c->g, c->b, c->brightness) : 0; }
static DWORD from(DWORD c) { return packed((BYTE)(c >> 16), (BYTE)(c >> 8), (BYTE)c, (BYTE)(c >> 24)); }

unsigned LFX_Initialize(void) { return start() ? OK : NO_DEVICE; }
unsigned LFX_Release(void) {
    stop();
    return OK;
}
unsigned LFX_Reset(void) {
    if (!started()) return NO_INIT;
    ZeroMemory(next, sizeof next);
    return OK;
}

unsigned LFX_Update(void) {
    Light l;
    int i, action = next[0].action;
    if (!started()) return NO_INIT;
    ZeroMemory(&l, sizeof l);
    l.kind = PICTURE, l.w = l.h = 3;
    for (i = 0; i < LIGHTS; i++) {
        l.colors[i] = next[i].color;
        if (next[i].action != action || next[i].color != next[0].color || next[i].other != next[0].other) action = 0;
    }
    /* Only all of them can move at once. */
    if (action == MORPH || action == PULSE) {
        l.kind = BREATHE, l.w = l.h = 1, l.every = every;
        l.colors[1] = action == PULSE ? next[0].color : next[0].other;
    }
    set(ROOM, &l);
    return OK;
}
unsigned LFX_UpdateDefault(void) { return LFX_Update(); }

static unsigned check(unsigned device, unsigned light) {
    return !started() ? NO_INIT : device ? NO_DEVICE : light >= LIGHTS ? NO_LIGHT : OK;
}
static unsigned words(char *to, unsigned size, const char *text) {
    if (!to) return FAILURE;
    if (size < (unsigned)lstrlenA(text) + 1) return TOO_SMALL;
    lstrcpyA(to, text);
    return OK;
}

unsigned LFX_GetNumDevices(unsigned *n) {
    if (!started()) return NO_INIT;
    if (!n) return FAILURE;
    *n = 1;
    return OK;
}
unsigned LFX_GetDeviceDescription(unsigned device, char *to, unsigned size, BYTE *type) {
    unsigned r = check(device, 0);
    if (r) return r;
    if (type) *type = 2; /* a desktop computer */
    return words(to, size, "Illuminant");
}
unsigned LFX_GetNumLights(unsigned device, unsigned *n) {
    unsigned r = check(device, 0);
    if (r) return r;
    if (!n) return FAILURE;
    *n = LIGHTS;
    return OK;
}
unsigned LFX_GetLightDescription(unsigned device, unsigned light, char *to, unsigned size) {
    static const char *names[LIGHTS] = {"Top Left", "Top", "Top Right", "Left", "Middle", "Right", "Bottom Left", "Bottom", "Bottom Right"};
    unsigned r = check(device, light);
    return r ? r : words(to, size, names[light]);
}
unsigned LFX_GetLightLocation(unsigned device, unsigned light, BYTE *xyz) {
    unsigned r = check(device, light);
    if (r) return r;
    if (!xyz) return FAILURE;
    xyz[0] = (BYTE)(light % 3 * 20), xyz[1] = (BYTE)((2 - light / 3) * 20), xyz[2] = 20;
    return OK;
}
unsigned LFX_GetLightColor(unsigned device, unsigned light, Color *c) {
    unsigned r = check(device, light);
    if (r) return r;
    if (!c) return FAILURE;
    c->r = (BYTE)next[light].color, c->g = (BYTE)(next[light].color >> 8), c->b = (BYTE)(next[light].color >> 16), c->brightness = 255;
    return OK;
}

static unsigned put(unsigned device, unsigned light, int action, DWORD color, DWORD other) {
    unsigned r = check(device, light);
    if (r) return r;
    next[light].color = color, next[light].other = other, next[light].action = action;
    return OK;
}
static unsigned put_all(unsigned places, int action, DWORD color, DWORD other) {
    unsigned i, any = 0;
    if (!started()) return NO_INIT;
    for (i = 0; i < 27; i++)
        if (places >> i & 1) any = 1, put(0, (2 - i / 3 % 3) * 3 + i % 3, action, color, other);
    return any ? OK : NO_LIGHT;
}

unsigned LFX_SetLightColor(unsigned device, unsigned light, const Color *c) { return put(device, light, 0, of(c), 0); }
unsigned LFX_Light(unsigned places, unsigned c) { return put_all(places, 0, from(c), 0); }
unsigned LFX_SetLightActionColor(unsigned device, unsigned light, unsigned action, const Color *c) { return put(device, light, action, of(c), 0); }
unsigned LFX_SetLightActionColorEx(unsigned device, unsigned light, unsigned action, const Color *c, const Color *other) {
    return put(device, light, action, of(c), of(other));
}
unsigned LFX_ActionColor(unsigned places, unsigned action, unsigned c) { return put_all(places, action, from(c), 0); }
unsigned LFX_ActionColorEx(unsigned places, unsigned action, unsigned c, unsigned other) { return put_all(places, action, from(c), from(other)); }
unsigned LFX_SetTiming(int ms) {
    every = ms < 200 ? 200 : ms > 5000 ? 5000 : (DWORD)ms;
    return OK;
}
unsigned LFX_GetVersion(char *to, unsigned size) { return words(to, size, "2.2.0.0"); }

BOOL WINAPI DllMain(HINSTANCE me, DWORD why, void *unused) {
    (void)unused;
    if (why == DLL_PROCESS_ATTACH) DisableThreadLibraryCalls(me);
    return TRUE;
}
