/* SPDX-License-Identifier: GPL-3.0-or-later
 * What the stand-ins share: a picture for each kind of device, sent to
 * Illuminant on this computer whenever it changes and once a second. */
#define WIN32_LEAN_AND_MEAN
#include <winsock2.h>
#include <windows.h>
#include <objbase.h>

#define PORT 27656
#define CELLS (8 * 24)

enum { KEYBOARD, MOUSE, HEADSET, MOUSEPAD, KEYPAD, ROOM, ALL, PLACES };
enum { NOTHING, PICTURE, BREATHE, BLINK, RAINBOW, WAVE };

typedef struct {
    int kind;
    int w, h;
    DWORD colors[CELLS]; /* 0x00BBGGRR, as Windows has them */
    DWORD every;         /* milliseconds */
    DWORD until;         /* when it ends, or 0 */
} Light;

/* How Illuminant recognizes its own files when it takes them away. */
__attribute__((used)) static const char mark[] = "Illuminant stand-in";

static Light shown[PLACES];
static BOOL dirty[PLACES];
static CRITICAL_SECTION lock;
static LONG ready;
static BOOL running;
static HANDLE wake, worker;
static SOCKET out = INVALID_SOCKET;
static struct sockaddr_in home;

static void post(BYTE place, int w, int h, const BYTE *rgb) {
    BYTE b[16 + CELLS * 3] = "ILUMKIT1";
    DWORD id = GetCurrentProcessId();
    int n = w * h * 3;
    CopyMemory(b + 8, &id, 4);
    b[12] = place, b[13] = (BYTE)w, b[14] = (BYTE)h, b[15] = 0;
    if (n) CopyMemory(b + 16, rgb, n);
    sendto(out, (const char *)b, 16 + n, 0, (struct sockaddr *)&home, sizeof home);
}

static DWORD dim(DWORD c, DWORD k) { /* k is of 256 */
    return (((c & 0xFF) * k) >> 8) | ((((c >> 8) & 0xFF) * k) >> 8) << 8 | ((((c >> 16) & 0xFF) * k) >> 8) << 16;
}

static DWORD hue(DWORD u) { /* u is of 1536 */
    DWORD part = u / 256 % 6, up = u % 256, down = 255 - up;
    switch (part) {
        case 0: return 255 | up << 8;
        case 1: return down | 255 << 8;
        case 2: return 255 << 8 | up << 16;
        case 3: return down << 8 | 255 << 16;
        case 4: return up | 255 << 16;
        default: return 255 | down << 16;
    }
}

static BOOL moves(const Light *l) { return l->kind > PICTURE; }

static void draw(BYTE place, const Light *l, DWORD now) {
    BYTE rgb[CELLS * 3];
    DWORD every = l->every ? l->every : 1000, at = now % every, k;
    int i, w = l->w, h = l->h;
    if (l->kind == NOTHING) {
        post(place, 0, 0, 0);
        return;
    }
    if (l->kind == RAINBOW || l->kind == WAVE) w = l->kind == WAVE ? 12 : 1, h = 1;
    k = at < every / 2 ? at * 512 / every : (every - at) * 512 / every;
    for (i = 0; i < w * h; i++) {
        DWORD c;
        switch (l->kind) {
            case BREATHE: c = dim(l->colors[now / every % 2], k > 256 ? 256 : k); break;
            case BLINK: c = at < every / 2 ? l->colors[0] : 0; break;
            case RAINBOW: c = hue(now / 4 % 1536); break;
            case WAVE: c = hue((now / 2 + 1536 - i * 128) % 1536); break;
            default: c = l->colors[i];
        }
        rgb[i * 3] = (BYTE)c, rgb[i * 3 + 1] = (BYTE)(c >> 8), rgb[i * 3 + 2] = (BYTE)(c >> 16);
    }
    post(place, w, h, rgb);
}

static DWORD WINAPI work(void *unused) {
    DWORD last = GetTickCount() - 1000;
    BOOL go = TRUE;
    (void)unused;
    while (go) {
        BOOL any = FALSE, all;
        DWORD now = GetTickCount();
        int i;
        all = now - last >= 1000;
        if (all) last = now, post(254, 0, 0, 0);
        EnterCriticalSection(&lock);
        for (i = 0; i < PLACES; i++) {
            Light *l = &shown[i];
            if (l->until && (LONG)(now - l->until) >= 0) l->until = 0, l->kind = NOTHING, dirty[i] = TRUE;
            if (dirty[i] || moves(l) || (all && l->kind)) draw((BYTE)i, l, now);
            dirty[i] = FALSE;
            any |= moves(l) || l->until;
        }
        go = running;
        LeaveCriticalSection(&lock);
        if (!go) break;
        /* Games may change single keys one by one: don't send each of them. */
        if (WaitForSingleObject(wake, any ? 30 : 1000 - (GetTickCount() - last) % 1000) == WAIT_OBJECT_0) Sleep(8);
    }
    post(255, 0, 0, 0);
    return 0;
}

static BOOL start(void) {
    WSADATA data;
    HMODULE me;
    BOOL ok = TRUE;
    /* Not in DllMain: starting threads and sockets there can hang a game. */
    if (InterlockedCompareExchange(&ready, 1, 0) == 0) {
        InitializeCriticalSection(&lock);
        wake = CreateEventA(0, FALSE, FALSE, 0);
        /* Games may let go of this library while the thread still runs. */
        GetModuleHandleExA(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN, (LPCSTR)start, &me);
        if (WSAStartup(MAKEWORD(2, 2), &data) == 0) out = socket(AF_INET, SOCK_DGRAM, 0);
        home.sin_family = AF_INET;
        home.sin_port = htons(PORT);
        home.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
        InterlockedExchange(&ready, 2);
    }
    while (InterlockedCompareExchange(&ready, 2, 2) != 2) Sleep(1);
    if (out == INVALID_SOCKET) return FALSE;
    EnterCriticalSection(&lock);
    if (!running) {
        if (worker) {
            HANDLE old = worker;
            LeaveCriticalSection(&lock);
            WaitForSingleObject(old, 2000);
            EnterCriticalSection(&lock);
            if (worker == old) CloseHandle(old), worker = 0;
        }
        if (!worker) {
            ZeroMemory(shown, sizeof shown);
            running = TRUE;
            worker = CreateThread(0, 0, work, 0, 0, 0);
            ok = running = worker != 0;
        }
    }
    LeaveCriticalSection(&lock);
    return ok;
}

static BOOL started(void) { return InterlockedCompareExchange(&ready, 2, 2) == 2 && running; }

static void stop(void) {
    HANDLE t;
    if (!started()) return;
    EnterCriticalSection(&lock);
    running = FALSE;
    t = worker;
    LeaveCriticalSection(&lock);
    SetEvent(wake);
    WaitForSingleObject(t, 1000);
}

static void set(int place, const Light *l) {
    EnterCriticalSection(&lock);
    shown[place] = *l;
    dirty[place] = TRUE;
    LeaveCriticalSection(&lock);
    SetEvent(wake);
}
