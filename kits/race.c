/* SPDX-License-Identifier: GPL-3.0-or-later
 * Racing simulators keep what the car does in memory that other Windows
 * programs may look at. Programs on Linux can't, so this small service runs
 * next to the game under Wine and passes on how fast the engine turns, and the
 * flags. It only reads what the games publish for this, never the game itself.
 * The positions follow the documentation of each game. */
#define WIN32_LEAN_AND_MEAN
#include <winsock2.h>
#include <windows.h>

#define PORT 27659
#define NAME "IlluminantRace"
__attribute__((used)) static const char mark[] = "Illuminant stand-in";

enum { NO_FLAG, GREEN, BLUE, YELLOW, RED, WHITE, BLACK };
typedef struct {
    char magic[8];
    float rpm, max;
    unsigned char on, flag, padding[2];
} News;

typedef struct {
    HANDLE file;
    const unsigned char *data;
    SIZE_T size;
} Map;

static SERVICE_STATUS status = {SERVICE_WIN32_OWN_PROCESS, SERVICE_RUNNING, SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN, 0, 0, 0, 0};
static SERVICE_STATUS_HANDLE handle;
static volatile LONG over;

static BOOL look(Map *m, const char *name) {
    MEMORY_BASIC_INFORMATION info;
    if (m->data) return TRUE;
    m->file = OpenFileMappingA(FILE_MAP_READ, FALSE, name);
    if (!m->file) return FALSE;
    m->data = MapViewOfFile(m->file, FILE_MAP_READ, 0, 0, 0);
    if (m->data && VirtualQuery(m->data, &info, sizeof info)) {
        m->size = info.RegionSize;
        return TRUE;
    }
    if (m->data) UnmapViewOfFile(m->data);
    CloseHandle(m->file);
    ZeroMemory(m, sizeof *m);
    return FALSE;
}
/* Otherwise it would stay after the game is gone. */
static void leave(Map *m) {
    if (!m->data) return;
    UnmapViewOfFile(m->data);
    CloseHandle(m->file);
    ZeroMemory(m, sizeof *m);
}

static int whole(const Map *m, SIZE_T at) {
    int v = 0;
    if (at + 4 <= m->size) CopyMemory(&v, m->data + at, 4);
    return v;
}
static float number(const Map *m, SIZE_T at) {
    float v = 0;
    if (at + 4 <= m->size) CopyMemory(&v, m->data + at, 4);
    return v;
}
static float big(const Map *m, SIZE_T at) {
    double v = 0;
    if (at + 8 <= m->size) CopyMemory(&v, m->data + at, 8);
    return (float)v;
}
static int byte_at(const Map *m, SIZE_T at) { return at < m->size ? m->data[at] : 0; }

/* Assetto Corsa and those that came after it */
static BOOL assetto(News *n) {
    static const unsigned char flags[] = {NO_FLAG, BLUE, YELLOW, BLACK, WHITE, NO_FLAG, BLACK, GREEN, RED};
    static Map physics, graphics, fixed;
    static int last = -1, same;
    int packet, flag;
    if (!look(&physics, "Local\\acpmf_physics") || !look(&graphics, "Local\\acpmf_graphics") || !look(&fixed, "Local\\acpmf_static")) {
        leave(&physics), leave(&graphics), leave(&fixed);
        return FALSE;
    }
    packet = whole(&physics, 0);
    same = packet == last ? same + 1 : 0;
    last = packet;
    n->rpm = (float)whole(&physics, 20);
    n->max = (float)whole(&fixed, 412);
    /* Competizione and Rally have more in there, and the flag further back. */
    flag = whole(&graphics, whole(&physics, 588) > 0 ? 1224 : 268);
    if (n->max <= 0) n->max = (float)whole(&physics, 588);
    n->flag = flag > 0 && flag < (int)sizeof flags ? flags[flag] : NO_FLAG;
    n->on = whole(&graphics, 4) == 2 && same < 30;
    if (same > 90) leave(&physics), leave(&graphics), leave(&fixed), same = 0;
    return TRUE;
}

/* EVO only shares its first part with the others. */
static BOOL evo(News *n) {
    static Map physics;
    static int last = -1, same;
    int packet;
    if (!look(&physics, "Local\\acevo_pmf_physics")) return FALSE;
    packet = whole(&physics, 0);
    same = packet == last ? same + 1 : 0;
    last = packet;
    n->rpm = (float)whole(&physics, 20);
    n->on = same < 30 && n->rpm > 0;
    if (same > 90) leave(&physics), same = 0;
    return TRUE;
}

/* Project CARS 2 and Automobilista 2 */
static BOOL cars(News *n) {
    static const unsigned char flags[] = {NO_FLAG, GREEN, BLUE, WHITE, WHITE, RED, YELLOW, YELLOW, BLACK, BLACK, BLACK, NO_FLAG};
    static Map m;
    int state, flag;
    if (!look(&m, "$pcars2$") && !look(&m, "Local\\$pcars2$")) return FALSE;
    state = whole(&m, 8), flag = whole(&m, 6800);
    n->rpm = number(&m, 6852), n->max = number(&m, 6856);
    n->flag = flag > 0 && flag < (int)sizeof flags ? flags[flag] : NO_FLAG;
    n->on = state == 2 && (whole(&m, 6816) & 2);
    if (state == 0) leave(&m);
    return TRUE;
}

/* RaceRoom, from version 3.6 of its interface on */
static BOOL raceroom(News *n) {
    static Map m;
    static int still;
    static float last;
    const float turns = 60 / 6.2831853f;
    if (!look(&m, "$R3E") && !look(&m, "Local\\$R3E")) return FALSE;
    n->rpm = number(&m, 1396) * turns, n->max = number(&m, 1400) * turns;
    still = n->rpm == last ? still + 1 : 0;
    last = n->rpm;
    n->flag = whole(&m, 968) == 1 ? BLACK : whole(&m, 932) == 1 ? YELLOW : whole(&m, 964) == 1 ? BLUE : whole(&m, 980) == 1 ? WHITE : whole(&m, 972) == 1 ? GREEN : NO_FLAG;
    n->on = whole(&m, 0) == 3 && whole(&m, 4) >= 6 && !whole(&m, 20) && !whole(&m, 24) && !whole(&m, 28) && still < 90;
    if (still > 90) leave(&m), still = 0;
    return TRUE;
}

/* Le Mans Ultimate */
static BOOL le_mans(News *n) {
    enum { SCORING = 1632, TELEMETRY = 128464, CAR = 1888 };
    static Map m;
    static float last;
    static int still;
    SIZE_T car;
    if (!look(&m, "LMU_Data") && !look(&m, "Local\\LMU_Data")) return FALSE;
    car = TELEMETRY + 4 + (SIZE_T)byte_at(&m, TELEMETRY + 1) * CAR;
    n->rpm = big(&m, car + 356), n->max = big(&m, car + 532);
    still = n->rpm == last ? still + 1 : 0;
    last = n->rpm;
    n->flag = byte_at(&m, SCORING + 108) == 6 ? YELLOW : NO_FLAG;
    n->on = byte_at(&m, SCORING + 115) && byte_at(&m, TELEMETRY + 2) && byte_at(&m, TELEMETRY + 1) < 104 && still < 90;
    if (still > 90) leave(&m), still = 0;
    return TRUE;
}

static void watch(void) {
    BOOL (*const games[])(News *) = {assetto, evo, cars, raceroom, le_mans};
    struct sockaddr_in home = {0};
    WSADATA data;
    SOCKET out;
    BOOL was = FALSE;
    if (WSAStartup(MAKEWORD(2, 2), &data)) return;
    out = socket(AF_INET, SOCK_DGRAM, 0);
    home.sin_family = AF_INET, home.sin_port = htons(PORT), home.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    while (!over) {
        BOOL found = FALSE;
        int i;
        for (i = 0; i < (int)(sizeof games / sizeof *games) && !found; i++) {
            News n = {"ILRACE1", 0, 0, 0, 0, {0, 0}};
            if (!games[i](&n)) continue;
            /* Nonsense means that a game changed its layout. */
            if (!(n.rpm >= 0 && n.rpm < 30000 && n.max >= 0 && n.max < 30000)) n.on = 0;
            found = TRUE;
            if (n.on || was) sendto(out, (const char *)&n, sizeof n, 0, (struct sockaddr *)&home, sizeof home);
            was = n.on;
        }
        Sleep(found ? 33 : 2000);
    }
    closesocket(out);
}

static void WINAPI control(DWORD what) {
    if (what == SERVICE_CONTROL_STOP || what == SERVICE_CONTROL_SHUTDOWN) over = 1;
    SetServiceStatus(handle, &status);
}
static void WINAPI run(DWORD n, char **words) {
    (void)n, (void)words;
    handle = RegisterServiceCtrlHandlerA(NAME, control);
    SetServiceStatus(handle, &status);
    watch();
    status.dwCurrentState = SERVICE_STOPPED;
    SetServiceStatus(handle, &status);
}

int main(void) {
    SERVICE_TABLE_ENTRYA table[] = {{NAME, run}, {0, 0}};
    return !StartServiceCtrlDispatcherA(table);
}
