// Takes the place of OpenRGB's startup.cpp, which opens its windows.
// SPDX-License-Identifier: GPL-2.0-or-later

#include <cstdio>
#include <cstdlib>

#include "NetworkServer.h"
#include "ResourceManager.h"
#include "cli.h"
#include "startup.h"

int startup(int, char*[], unsigned int ret_flags)
{
    ResourceManager::get()->WaitForInitialization();

    if(ret_flags & RET_FLAG_START_SERVER)
    {
        NetworkServer* server = ResourceManager::get()->GetServer();
        return (server && server->GetOnline()) ? EXIT_SUCCESS : EXIT_FAILURE;
    }
    if(ret_flags & RET_FLAG_START_GUI)
    {
        fprintf(stderr, "This is Illuminant's OpenRGB, which has no windows. Use --server or the command line options.\n");
        return EXIT_FAILURE;
    }
    return EXIT_SUCCESS;
}
