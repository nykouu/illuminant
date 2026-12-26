/* SPDX-License-Identifier: GPL-3.0-or-later
 * A plugin for Euro Truck Simulator 2 and American Truck Simulator that tells
 * Illuminant about the truck's lights. Written from the public interface of
 * SCS Software's telemetry SDK 1.0. Builds for Linux and for Windows. */
#ifdef _WIN32
#include <winsock2.h>
#define API __declspec(dllexport) __stdcall
#define CALL __stdcall
typedef unsigned int u32;
typedef unsigned long long u64;
static SOCKET out = INVALID_SOCKET;
#define BAD INVALID_SOCKET
#define NO_WAIT 0
#else
#include <arpa/inet.h>
#include <netinet/in.h>
#include <sys/socket.h>
#include <unistd.h>
#define API __attribute__((visibility("default")))
#define CALL
typedef unsigned int u32;
typedef unsigned long long u64;
static int out = -1;
#define BAD (-1)
#define NO_WAIT (MSG_DONTWAIT | MSG_NOSIGNAL)
#endif

#define PORT 27657
#define NONE 0xFFFFFFFFu
enum { T_BOOL = 1, T_FLOAT = 5 };
enum { FRAME_END = 2, PAUSED = 3, STARTED = 4 };

typedef struct {
    u32 type, padding;
    union { unsigned char yes; float number; u64 room[5]; } is;
} Value;
typedef void(CALL *OnEvent)(u32 event, const void *info, void *context);
typedef void(CALL *OnValue)(const char *name, u32 index, const Value *value, void *context);
typedef struct {
    const char *name, *id;
    u32 version, padding;
    void(CALL *log)(int type, const char *message);
    int(CALL *on_event)(u32 event, OnEvent call, void *context);
    int(CALL *off_event)(u32 event);
    int(CALL *on_value)(const char *name, u32 index, u32 type, u32 flags, OnValue call, void *context);
    int(CALL *off_value)(const char *name, u32 index, u32 type);
} Game;

static unsigned char lamps[7];
static float speed, limit;
static int frames;
static struct sockaddr_in home;

static void tell(void) {
    unsigned char b[20] = "ILTRUCK1";
    unsigned char *from[2] = {(unsigned char *)&speed, (unsigned char *)&limit};
    int i;
    b[8] = 0;
    for (i = 0; i < 7; i++) b[8] |= (unsigned char)((lamps[i] ? 1 : 0) << i);
    for (i = 0; i < 8; i++) b[12 + i] = from[i / 4][i % 4];
    if (out != BAD) sendto(out, (const char *)b, sizeof b, NO_WAIT, (struct sockaddr *)&home, sizeof home);
}

static void CALL event(u32 what, const void *info, void *context) {
    (void)info, (void)context;
    if (what == FRAME_END) {
        if (++frames < 2) return;
        frames = 0;
    } else {
        lamps[0] = what == STARTED;
    }
    tell();
}

static void CALL lamp(const char *name, u32 index, const Value *v, void *to) {
    (void)name, (void)index;
    *(unsigned char *)to = v && v->type == T_BOOL && v->is.yes;
}
static void CALL number(const char *name, u32 index, const Value *v, void *to) {
    (void)name, (void)index;
    *(float *)to = v && v->type == T_FLOAT ? v->is.number : 0;
}

API int scs_telemetry_init(u32 version, const Game *g) {
    static const char *names[] = {"truck.light.lblinker", "truck.light.rblinker", "truck.light.brake", "truck.light.reverse",
                                  "truck.brake.air.pressure.emergency", "truck.light.beacon"};
    int i;
    if (version != 1 << 16) return -1; /* it asks again with an older one */
#ifdef _WIN32
    WSADATA data;
    u_long yes = 1;
    if (WSAStartup(MAKEWORD(2, 2), &data)) return -7;
#endif
    out = socket(AF_INET, SOCK_DGRAM, 0);
    if (out == BAD) return -7;
#ifdef _WIN32
    ioctlsocket(out, FIONBIO, &yes);
#endif
    home.sin_family = AF_INET;
    home.sin_port = htons(PORT);
    home.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    for (i = 0; i < 7; i++) lamps[i] = 0;
    for (i = FRAME_END; i <= STARTED; i++)
        if (g->on_event(i, event, 0)) return -7;
    /* A truck without one of them is fine. 2: also tell when it's gone. */
    for (i = 0; i < 6; i++) g->on_value(names[i], NONE, T_BOOL, 2, lamp, &lamps[i + 1]);
    g->on_value("truck.speed", NONE, T_FLOAT, 2, number, &speed);
    g->on_value("truck.navigation.speed.limit", NONE, T_FLOAT, 2, number, &limit);
    g->log(0, "Illuminant: telling the lights about your truck");
    return 0;
}

API void scs_telemetry_shutdown(void) {
    lamps[0] = 0;
    tell();
    if (out == BAD) return;
#ifdef _WIN32
    closesocket(out);
    WSACleanup();
#else
    close(out);
#endif
    out = BAD;
}
