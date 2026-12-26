/* SPDX-License-Identifier: GPL-3.0-or-later
 * Stands in for Logitech's LED library under Wine and Proton, so that the
 * lighting games made for it reaches Illuminant. Written from the public
 * interface. */
#include "lights.h"

#define W 21
#define H 6

typedef struct { DWORD all, keys[W * H]; } Look;
static Look now, saved;
/* A flash or pulse on top, for all keys */
static Light over;

static DWORD percent(int r, int g, int b) {
    int c[3] = {r, g, b}, i;
    for (i = 0; i < 3; i++) c[i] = c[i] < 0 ? 0 : c[i] > 100 ? 255 : c[i] * 255 / 100;
    return c[0] | c[1] << 8 | c[2] << 16;
}

static void show(void) {
    Light l;
    if (over.kind) {
        set(KEYBOARD, &over);
        set(ALL, &over);
        return;
    }
    ZeroMemory(&l, sizeof l);
    l.kind = PICTURE, l.w = l.h = 1, l.colors[0] = now.all;
    set(ALL, &l);
    l.w = W, l.h = H;
    CopyMemory(l.colors, now.keys, sizeof now.keys);
    set(KEYBOARD, &l);
}

/* Where a key is, by its scan code; 0x100 marks the second kind. */
static int spot(int code) {
    static const struct { short first, last, at; } runs[] = {
        {0x01, 0x01, 0}, {0x3B, 0x44, 1}, {0x57, 0x58, 11}, {0x137, 0x137, 13}, {0x46, 0x46, 14}, {0x145, 0x145, 15},
        {0x29, 0x29, 21}, {0x02, 0x0E, 22}, {0x152, 0x152, 35}, {0x147, 0x147, 36}, {0x149, 0x149, 37}, {0x45, 0x45, 38},
        {0x135, 0x135, 39}, {0x37, 0x37, 40}, {0x4A, 0x4A, 41}, {0x0F, 0x1B, 42}, {0x2B, 0x2B, 55}, {0x153, 0x153, 56},
        {0x14F, 0x14F, 57}, {0x151, 0x151, 58}, {0x47, 0x49, 59}, {0x4E, 0x4E, 62}, {0x3A, 0x3A, 63}, {0x1E, 0x28, 64},
        {0x1C, 0x1C, 76}, {0x4B, 0x4D, 80}, {0x2A, 0x2A, 84}, {0x56, 0x56, 85}, {0x2C, 0x35, 86}, {0x36, 0x36, 97},
        {0x148, 0x148, 99}, {0x4F, 0x51, 101}, {0x11C, 0x11C, 104}, {0x1D, 0x1D, 105}, {0x15B, 0x15B, 106}, {0x38, 0x38, 107},
        {0x39, 0x39, 110}, {0x138, 0x138, 116}, {0x15C, 0x15C, 117}, {0x15D, 0x15D, 118}, {0x11D, 0x11D, 119},
        {0x14B, 0x14B, 120}, {0x150, 0x150, 121}, {0x14D, 0x14D, 122}, {0x52, 0x53, 123},
    };
    int i;
    for (i = 0; i < (int)(sizeof runs / sizeof *runs); i++)
        if (code >= runs[i].first && code <= runs[i].last) return runs[i].at + code - runs[i].first;
    return -1;
}

/* USB's numbers for keys, as scan codes */
static int from_hid(int hid) {
    static const short code[] = {
        0x1E, 0x30, 0x2E, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32, 0x31, 0x18, 0x19, 0x10, 0x13, 0x1F, 0x14, 0x16,
        0x2F, 0x11, 0x2D, 0x15, 0x2C, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0x1C, 0x01, 0x0E, 0x0F, 0x39, 0x0C,
        0x0D, 0x1A, 0x1B, 0x2B, 0x2B, 0x27, 0x28, 0x29, 0x33, 0x34, 0x35, 0x3A, 0x3B, 0x3C, 0x3D, 0x3E, 0x3F, 0x40, 0x41, 0x42, 0x43,
        0x44, 0x57, 0x58, 0x137, 0x46, 0x145, 0x152, 0x147, 0x149, 0x153, 0x14F, 0x151, 0x14D, 0x14B, 0x150, 0x148, 0x45, 0x135, 0x37,
        0x4A, 0x4E, 0x11C, 0x4F, 0x50, 0x51, 0x4B, 0x4C, 0x4D, 0x47, 0x48, 0x49, 0x52, 0x53, 0x56, 0x15D,
    };
    static const short extra[] = {0x1D, 0x2A, 0x38, 0x15B, 0x11D, 0x36, 0x138, 0x15C};
    if (hid >= 4 && hid < 4 + (int)(sizeof code / sizeof *code)) return code[hid - 4];
    if (hid >= 0xE0 && hid <= 0xE7) return extra[hid - 0xE0];
    return -1;
}

static BYTE key(int code, DWORD color) {
    int i = spot(code);
    if (!started()) return FALSE;
    /* (Macro keys and logos have no place on it) */
    if (i < 0) return TRUE;
    now.keys[i] = color;
    show();
    return TRUE;
}

static void fill(DWORD color) {
    int i;
    now.all = color;
    for (i = 0; i < W * H; i++) now.keys[i] = color;
}

BYTE LogiLedInit(void) {
    BOOL was = started();
    if (!start()) return FALSE;
    if (!was) ZeroMemory(&now, sizeof now), ZeroMemory(&over, sizeof over);
    return TRUE;
}
BYTE LogiLedInitWithName(const char *name) { (void)name; return LogiLedInit(); }
void LogiLedShutdown(void) { stop(); }

BYTE LogiLedGetSdkVersion(int *major, int *minor, int *build) {
    if (!started()) return FALSE;
    if (major) *major = 9;
    if (minor) *minor = 0;
    if (build) *build = 0;
    return TRUE;
}

/* The user's own choices in Logitech's software: the game's stay. */
BYTE LogiLedGetConfigOptionNumber(const WCHAR *path, double *v) { (void)path, (void)v; return started(); }
BYTE LogiLedGetConfigOptionBool(const WCHAR *path, BYTE *v) { (void)path, (void)v; return started(); }
BYTE LogiLedGetConfigOptionColor(const WCHAR *path, int *r, int *g, int *b) { (void)path, (void)r, (void)g, (void)b; return started(); }
BYTE LogiLedGetConfigOptionKeyInput(const WCHAR *path, WCHAR *v, int n) { (void)path, (void)v, (void)n; return started(); }
BYTE LogiLedGetConfigOptionRange(const WCHAR *path, int *v, int a, int b) { (void)path, (void)v, (void)a, (void)b; return started(); }
BYTE LogiLedGetConfigOptionSelect(const WCHAR *path, WCHAR *v, int *n, const WCHAR *all, int size) {
    (void)path, (void)v, (void)n, (void)all, (void)size;
    return started();
}
BYTE LogiLedSetConfigOptionLabel(const WCHAR *path, WCHAR *label) { (void)path, (void)label; return started(); }

BYTE LogiLedSetTargetDevice(int device) { (void)device; return started(); }

BYTE LogiLedSaveCurrentLighting(void) {
    if (!started()) return FALSE;
    saved = now;
    return TRUE;
}
BYTE LogiLedRestoreLighting(void) {
    if (!started()) return FALSE;
    now = saved;
    show();
    return TRUE;
}

BYTE LogiLedSetLighting(int r, int g, int b) {
    if (!started()) return FALSE;
    fill(percent(r, g, b));
    show();
    return TRUE;
}

BYTE LogiLedSetLightingForTargetZone(int device, int zone, int r, int g, int b) {
    Light l;
    int place = device == 0 ? KEYBOARD : device == 3 ? MOUSE : device == 4 ? MOUSEPAD : device == 8 ? HEADSET : ROOM;
    if (!started()) return FALSE;
    if (place == KEYBOARD) return LogiLedSetLighting(r, g, b);
    (void)zone;
    ZeroMemory(&l, sizeof l);
    l.kind = PICTURE, l.w = l.h = 1, l.colors[0] = percent(r, g, b);
    set(place, &l);
    return TRUE;
}

static BYTE cover(int kind, int r, int g, int b, int length, int every) {
    if (!started()) return FALSE;
    ZeroMemory(&over, sizeof over);
    over.kind = kind, over.w = over.h = 1, over.colors[0] = over.colors[1] = percent(r, g, b);
    over.every = every > 30 ? every * 2 : 60;
    show();
    /* The end is ours to notice: `lights.h` only knows how to go dark. */
    over.until = length > 0 ? (GetTickCount() + length) | 1 : 0;
    return TRUE;
}

static HANDLE watcher;
static DWORD WINAPI watch(void *unused) {
    (void)unused;
    for (;;) {
        DWORD end = over.until;
        if (!end || !over.kind) break;
        if ((LONG)(GetTickCount() - end) >= 0) {
            ZeroMemory(&over, sizeof over);
            if (started()) show();
            break;
        }
        Sleep(20);
    }
    return 0;
}
static BYTE covered(BYTE done) {
    if (done && over.until) {
        if (watcher) CloseHandle(watcher);
        watcher = CreateThread(0, 0, watch, 0, 0, 0);
    }
    return done;
}

BYTE LogiLedFlashLighting(int r, int g, int b, int length, int every) { return covered(cover(BLINK, r, g, b, length, every)); }
BYTE LogiLedPulseLighting(int r, int g, int b, int length, int every) { return covered(cover(BREATHE, r, g, b, length, every)); }
BYTE LogiLedStopEffects(void) {
    if (!started()) return FALSE;
    ZeroMemory(&over, sizeof over);
    show();
    return TRUE;
}

BYTE LogiLedSetLightingFromBitmap(const BYTE *bgra) {
    int i;
    if (!started() || !bgra) return FALSE;
    for (i = 0; i < W * H; i++, bgra += 4) now.keys[i] = bgra[2] | bgra[1] << 8 | bgra[0] << 16;
    /* The keyboard says it now. */
    now.all = 0;
    show();
    return TRUE;
}
BYTE LogiLedExcludeKeysFromBitmap(int *keys, int n) { (void)keys, (void)n; return started(); }

BYTE LogiLedSetLightingForKeyWithScanCode(int code, int r, int g, int b) { return key(code, percent(r, g, b)); }
BYTE LogiLedSetLightingForKeyWithHidCode(int code, int r, int g, int b) { return key(from_hid(code), percent(r, g, b)); }
BYTE LogiLedSetLightingForKeyWithQuartzCode(int code, int r, int g, int b) { (void)code, (void)r, (void)g, (void)b; return started(); }
BYTE LogiLedSetLightingForKeyWithKeyName(int name, int r, int g, int b) { return key(name, percent(r, g, b)); }

BYTE LogiLedSaveLightingForKey(int name) {
    int i = spot(name);
    if (started() && i >= 0) saved.keys[i] = now.keys[i];
    return started();
}
BYTE LogiLedRestoreLightingForKey(int name) {
    int i = spot(name);
    return i >= 0 ? key(name, saved.keys[i]) : started();
}
/* Single keys don't flash here: too small to notice on anything else. */
BYTE LogiLedFlashSingleKey(int name, int r, int g, int b, int length, int every) {
    (void)length, (void)every;
    return key(name, percent(r, g, b));
}
BYTE LogiLedPulseSingleKey(int name, int r, int g, int b, int r2, int g2, int b2, int length, BYTE forever) {
    (void)r, (void)g, (void)b, (void)length, (void)forever;
    return key(name, percent(r2, g2, b2));
}
BYTE LogiLedStopEffectsOnKey(int name) { (void)name; return started(); }

BOOL WINAPI DllMain(HINSTANCE me, DWORD why, void *unused) {
    (void)unused;
    if (why == DLL_PROCESS_ATTACH) DisableThreadLibraryCalls(me);
    return TRUE;
}
