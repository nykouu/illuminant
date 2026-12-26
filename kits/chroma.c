/* SPDX-License-Identifier: GPL-3.0-or-later
 * Stands in for Razer's Chroma SDK under Wine and Proton, so that the lighting
 * games made for it reaches Illuminant. Written from the public interface. */
#include "lights.h"

typedef LONG RZRESULT;
typedef void *PARAM;
#define OK 0
#define INVALID_PARAMETER 87
#define NOT_ACTIVE 1062
#define NOT_FOUND 1168
#define WM_CHROMA_EVENT (WM_APP + 0x2000)

/* Effects that were prepared to be shown later */
typedef struct Kept {
    GUID id;
    int place;
    Light light;
    struct Kept *next;
} Kept;
static Kept *kept;

static BOOL readable(const void *p, SIZE_T n) { return p && !IsBadReadPtr(p, n); }

static Light one(int kind, DWORD color, DWORD other, DWORD every) {
    Light l;
    ZeroMemory(&l, sizeof l);
    l.kind = kind, l.w = l.h = 1, l.colors[0] = color, l.colors[1] = other, l.every = every;
    return l;
}

static BOOL cells(Light *l, const void *p, int w, int h) {
    int n = w * h;
    if (!readable(p, n * 4)) return FALSE;
    ZeroMemory(l, sizeof *l);
    l->kind = PICTURE, l->w = w, l->h = h;
    CopyMemory(l->colors, p, n * 4);
    return TRUE;
}

/* Single keys on top of a picture, marked with one more bit */
static BOOL keys(Light *l, const DWORD *key) {
    int x, y;
    if (!readable(key, 6 * 22 * 4)) return FALSE;
    for (y = 0; y < 6; y++)
        for (x = 0; x < 22; x++)
            if (key[y * 22 + x] & 0x01000000) l->colors[y * l->w + x] = key[y * 22 + x];
    return TRUE;
}

static RZRESULT give(int place, const Light *l, GUID *id) {
    Kept *k;
    if (!started()) return NOT_ACTIVE;
    if (!id) {
        set(place, l);
        return OK;
    }
    k = HeapAlloc(GetProcessHeap(), 0, sizeof *k);
    if (!k) return ERROR_NOT_ENOUGH_MEMORY;
    CoCreateGuid(&k->id);
    k->place = place, k->light = *l;
    *id = k->id;
    EnterCriticalSection(&lock);
    k->next = kept, kept = k;
    LeaveCriticalSection(&lock);
    return OK;
}

RZRESULT Init(void) { return start() ? OK : NOT_ACTIVE; }
RZRESULT InitSDK(void *info) { (void)info; return Init(); }

static void forget(void) {
    EnterCriticalSection(&lock);
    while (kept) {
        Kept *k = kept;
        kept = k->next;
        HeapFree(GetProcessHeap(), 0, k);
    }
    LeaveCriticalSection(&lock);
}

RZRESULT UnInit(void) {
    if (!started()) return NOT_ACTIVE;
    stop();
    forget();
    return OK;
}

RZRESULT CreateKeyboardEffect(int effect, PARAM p, GUID *id) {
    const DWORD *d = p;
    Light l = one(NOTHING, 0, 0, 0);
    switch (effect) {
        case 0: break;
        case 1: if (!readable(d, 12)) return INVALID_PARAMETER;
            l = d[0] == 2 ? one(RAINBOW, 0, 0, 0) : one(BREATHE, d[1], d[2], 3000); break;
        case 2: if (!cells(&l, d, 22, 6)) return INVALID_PARAMETER; break;
        case 3: if (!readable(d, 8)) return INVALID_PARAMETER;
            l = one(PICTURE, dim(d[1], 60), 0, 0); break;
        case 4: if (!readable(d, 4)) return INVALID_PARAMETER;
            l = one(PICTURE, d[0], 0, 0); break;
        case 5: l = one(RAINBOW, 0, 0, 0); break;
        case 6: l = one(WAVE, 0, 0, 0); break;
        case 8: if (!cells(&l, d, 22, 6) || !keys(&l, d + 6 * 22)) return INVALID_PARAMETER; break;
        case 9: if (!cells(&l, d, 24, 8) || !keys(&l, d + 8 * 24)) return INVALID_PARAMETER; break;
        default: return INVALID_PARAMETER;
    }
    return give(KEYBOARD, &l, id);
}

RZRESULT CreateMouseEffect(int effect, PARAM p, GUID *id) {
    const DWORD *d = p;
    Light l = one(NOTHING, 0, 0, 0);
    switch (effect) {
        case 0: break;
        case 1: if (!readable(d, 8)) return INVALID_PARAMETER;
            l = one(BLINK, d[1], 0, 1000); break;
        case 2: if (!readable(d, 16)) return INVALID_PARAMETER;
            l = d[1] == 3 ? one(RAINBOW, 0, 0, 0) : one(BREATHE, d[2], d[1] == 2 ? d[3] : d[2], 3000); break;
        case 3: if (!cells(&l, d, 30, 1)) return INVALID_PARAMETER;
            /* Wheel, logo and backlight come first; the rest are rare strips. */
            { DWORD a = l.colors[1], b = l.colors[2], c = l.colors[3];
              l.w = 1, l.h = 3, l.colors[0] = a, l.colors[1] = c ? c : b, l.colors[2] = b; }
            break;
        case 4: if (!readable(d, 12)) return INVALID_PARAMETER;
            l = one(PICTURE, dim(d[2], 60), 0, 0); break;
        case 5: l = one(RAINBOW, 0, 0, 0); break;
        case 6: if (!readable(d, 8)) return INVALID_PARAMETER;
            l = one(PICTURE, d[1], 0, 0); break;
        case 7: l = one(WAVE, 0, 0, 0); break;
        case 8: if (!cells(&l, d, 7, 9)) return INVALID_PARAMETER; break;
        default: return INVALID_PARAMETER;
    }
    return give(MOUSE, &l, id);
}

RZRESULT CreateHeadsetEffect(int effect, PARAM p, GUID *id) {
    const DWORD *d = p;
    Light l = one(NOTHING, 0, 0, 0);
    if ((effect == 1 || effect == 2) && !readable(d, 4)) return INVALID_PARAMETER;
    switch (effect) {
        case 0: break;
        case 1: l = one(PICTURE, d[0], 0, 0); break;
        case 2: l = one(BREATHE, d[0], d[0], 3000); break;
        case 3: l = one(RAINBOW, 0, 0, 0); break;
        case 4: if (!cells(&l, d, 5, 1)) return INVALID_PARAMETER; break;
        default: return INVALID_PARAMETER;
    }
    return give(HEADSET, &l, id);
}

RZRESULT CreateMousepadEffect(int effect, PARAM p, GUID *id) {
    const DWORD *d = p;
    Light l = one(NOTHING, 0, 0, 0);
    switch (effect) {
        case 0: break;
        case 1: if (!readable(d, 12)) return INVALID_PARAMETER;
            l = d[0] == 2 ? one(RAINBOW, 0, 0, 0) : one(BREATHE, d[1], d[2], 3000); break;
        case 2: if (!cells(&l, d, 15, 1)) return INVALID_PARAMETER; break;
        case 3: l = one(RAINBOW, 0, 0, 0); break;
        case 4: if (!readable(d, 4)) return INVALID_PARAMETER;
            l = one(PICTURE, d[0], 0, 0); break;
        case 5: l = one(WAVE, 0, 0, 0); break;
        case 6: if (!cells(&l, d, 20, 1)) return INVALID_PARAMETER; break;
        default: return INVALID_PARAMETER;
    }
    return give(MOUSEPAD, &l, id);
}

RZRESULT CreateKeypadEffect(int effect, PARAM p, GUID *id) {
    const DWORD *d = p;
    Light l = one(NOTHING, 0, 0, 0);
    switch (effect) {
        case 0: break;
        case 1: if (!readable(d, 12)) return INVALID_PARAMETER;
            l = d[0] == 2 ? one(RAINBOW, 0, 0, 0) : one(BREATHE, d[1], d[2], 3000); break;
        case 2: if (!cells(&l, d, 5, 4)) return INVALID_PARAMETER; break;
        case 3: if (!readable(d, 8)) return INVALID_PARAMETER;
            l = one(PICTURE, dim(d[1], 60), 0, 0); break;
        case 4: l = one(RAINBOW, 0, 0, 0); break;
        case 5: if (!readable(d, 4)) return INVALID_PARAMETER;
            l = one(PICTURE, d[0], 0, 0); break;
        case 6: l = one(WAVE, 0, 0, 0); break;
        default: return INVALID_PARAMETER;
    }
    return give(KEYPAD, &l, id);
}

RZRESULT CreateChromaLinkEffect(int effect, PARAM p, GUID *id) {
    const DWORD *d = p;
    Light l = one(NOTHING, 0, 0, 0);
    switch (effect) {
        case 0: break;
        case 1: if (!cells(&l, d, 5, 1)) return INVALID_PARAMETER; break;
        case 2: if (!readable(d, 4)) return INVALID_PARAMETER;
            l = one(PICTURE, d[0], 0, 0); break;
        default: return INVALID_PARAMETER;
    }
    return give(ROOM, &l, id);
}

/* The oldest way: for one device, with a size in front of the rest */
RZRESULT CreateEffect(GUID device, int effect, PARAM p, GUID *id) {
    const DWORD *d = p ? (const DWORD *)((const BYTE *)p + sizeof(SIZE_T) + 4) : 0;
    Light l = one(NOTHING, 0, 0, 0);
    (void)device;
    switch (effect) {
        case 0: break;
        case 1: l = one(WAVE, 0, 0, 0); break;
        case 2: l = one(RAINBOW, 0, 0, 0); break;
        case 3: if (!readable(d, 12)) return INVALID_PARAMETER;
            l = d[0] == 3 ? one(RAINBOW, 0, 0, 0) : one(BREATHE, d[1], d[0] == 2 ? d[2] : d[1], 3000); break;
        case 4: if (!readable(d, 4)) return INVALID_PARAMETER;
            l = one(BLINK, d[0], 0, 1000); break;
        case 5: if (!readable(d, 8)) return INVALID_PARAMETER;
            l = one(PICTURE, dim(d[1], 60), 0, 0); break;
        case 6: if (!readable(d, 4)) return INVALID_PARAMETER;
            l = one(PICTURE, d[0], 0, 0); break;
        case 7: { /* 30 by 30, of which keyboards have 22 by 6 */
            int x, y;
            if (!readable(d, 30 * 30 * 4)) return INVALID_PARAMETER;
            l.kind = PICTURE, l.w = 22, l.h = 6;
            for (y = 0; y < 6; y++)
                for (x = 0; x < 22; x++) l.colors[y * 22 + x] = d[y * 30 + x];
            break;
        }
        default: return INVALID_PARAMETER;
    }
    return give(ALL, &l, id);
}

RZRESULT SetEffect(GUID id) {
    Kept *k;
    RZRESULT r = NOT_FOUND;
    if (!started()) return NOT_ACTIVE;
    EnterCriticalSection(&lock);
    for (k = kept; k; k = k->next)
        if (IsEqualGUID(&k->id, &id)) {
            shown[k->place] = k->light, dirty[k->place] = TRUE, r = OK;
            break;
        }
    LeaveCriticalSection(&lock);
    SetEvent(wake);
    return r;
}

RZRESULT DeleteEffect(GUID id) {
    Kept **k;
    RZRESULT r = NOT_FOUND;
    if (!started()) return NOT_ACTIVE;
    EnterCriticalSection(&lock);
    for (k = &kept; *k; k = &(*k)->next)
        if (IsEqualGUID(&(*k)->id, &id)) {
            Kept *old = *k;
            *k = old->next, r = OK;
            HeapFree(GetProcessHeap(), 0, old);
            break;
        }
    LeaveCriticalSection(&lock);
    return r;
}

RZRESULT RegisterEventNotification(HWND w) {
    if (!started()) return NOT_ACTIVE;
    PostMessageA(w, WM_CHROMA_EVENT, 1, 1); /* Chroma is there, … */
    PostMessageA(w, WM_CHROMA_EVENT, 2, 1); /* … and it's this game's turn. */
    return OK;
}
RZRESULT UnregisterEventNotification(void) { return started() ? OK : NOT_ACTIVE; }

RZRESULT QueryDevice(GUID device, DWORD *info) {
    (void)device;
    if (!info) return INVALID_PARAMETER;
    info[0] = 1; /* a keyboard */
    info[1] = 1; /* that is connected */
    return OK;
}

BOOL WINAPI DllMain(HINSTANCE me, DWORD why, void *unused) {
    (void)unused;
    if (why == DLL_PROCESS_ATTACH) DisableThreadLibraryCalls(me);
    return TRUE;
}
