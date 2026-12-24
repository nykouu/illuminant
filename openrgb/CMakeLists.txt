# Builds OpenRGB as a plain server: no windows, no plugins, and no Qt.
# Used by the Flatpak and by build.sh. OPENRGB is the path to its source.
cmake_minimum_required(VERSION 3.20)
project(illuminant-openrgb C CXX)
set(CMAKE_CXX_STANDARD 17)
if(NOT CMAKE_BUILD_TYPE)
  set(CMAKE_BUILD_TYPE Release)
endif()
set(OPENRGB "" CACHE PATH "Source code of OpenRGB")
set(OPENRGB_VERSION "1.1")
if(NOT EXISTS "${OPENRGB}/ResourceManager.cpp")
  message(FATAL_ERROR "Set OPENRGB to the source code of OpenRGB")
endif()

find_package(PkgConfig REQUIRED)
find_package(Threads REQUIRED)
pkg_check_modules(USB REQUIRED IMPORTED_TARGET libusb-1.0)
# The hidraw backend works with the kernel instead of taking devices from it.
pkg_check_modules(HID IMPORTED_TARGET hidapi-hidraw)
if(NOT HID_FOUND)
  pkg_check_modules(HID REQUIRED IMPORTED_TARGET hidapi)
endif()

file(GLOB_RECURSE sources CONFIGURE_DEPENDS
  "${OPENRGB}/Controllers/*.cpp"
  "${OPENRGB}/RGBController/*.cpp"
  "${OPENRGB}/KeyboardLayoutManager/*.cpp"
  "${OPENRGB}/SPDAccessor/*.cpp"
  "${OPENRGB}/dmiinfo/*.cpp"
  "${OPENRGB}/i2c_smbus/*.cpp"
  "${OPENRGB}/i2c_tools/*.cpp"
  "${OPENRGB}/net_port/*.cpp"
  "${OPENRGB}/pci_ids/*.cpp"
  "${OPENRGB}/scsiapi/*.c"
  "${OPENRGB}/serial_port/*.cpp"
  "${OPENRGB}/super_io/*.cpp"
  "${OPENRGB}/hidapi_wrapper/*.cpp"
  "${OPENRGB}/interop/*.cpp")
file(GLOB top CONFIGURE_DEPENDS "${OPENRGB}/*.cpp")
list(APPEND sources ${top}
  "${OPENRGB}/AutoStart/AutoStart.cpp"
  "${OPENRGB}/AutoStart/AutoStart-Linux.cpp"
  "${OPENRGB}/startup/main_FreeBSD_Linux_MacOS.cpp"
  "${OPENRGB}/dependencies/libe131/src/e131.c"
  "${OPENRGB}/dependencies/NVFC/nvapi.cpp"
  "${OPENRGB}/qt/hsv.cpp"
  "${CMAKE_CURRENT_SOURCE_DIR}/startup.cpp")
# Other systems. A name can carry several, like _FreeBSD_Linux.
foreach(file ${sources})
  get_filename_component(name "${file}" NAME)
  if(file MATCHES "/(Windows|MacOS|FreeBSD)/" OR name MATCHES "(_win|pawnio)\\.c" OR
      (name MATCHES "(_|-)(Windows|windows|FreeBSD|MacOS|macos)" AND NOT name MATCHES "(_|-)(Linux|linux)"))
    list(REMOVE_ITEM sources "${file}")
  endif()
endforeach()
# Illuminant drives Hue itself, and plugins need Qt.
list(FILTER sources EXCLUDE REGEX "/PhilipsHueController/")
list(FILTER sources EXCLUDE REGEX "/PluginManager\\.cpp$")
list(FILTER sources EXCLUDE REGEX "/OpenRGBPluginAPI\\.cpp$")
# SinowealthControllerDetect.cpp includes this one as a whole.
list(FILTER sources EXCLUDE REGEX "/GenesisXenon200Controller\\.cpp$")

file(GLOB_RECURSE headers "${OPENRGB}/Controllers/*.h")
set(includes "")
foreach(file ${headers})
  get_filename_component(dir "${file}" DIRECTORY)
  list(APPEND includes "${dir}")
endforeach()
list(REMOVE_DUPLICATES includes)
foreach(dir . dmiinfo hidapi_wrapper i2c_smbus i2c_smbus/Linux i2c_tools interop net_port pci_ids scsiapi
    serial_port super_io startup AutoStart KeyboardLayoutManager RGBController SPDAccessor SuspendResume qt
    dependencies/CRCpp dependencies/httplib dependencies/json dependencies/mdns dependencies/NVFC
    dependencies/libe131/src dependencies/stb dependencies/display-library/include)
  list(APPEND includes "${OPENRGB}/${dir}")
endforeach()

add_executable(openrgb ${sources})
target_include_directories(openrgb PRIVATE ${includes})
target_compile_definitions(openrgb PRIVATE
  VERSION_STRING="${OPENRGB_VERSION}"
  BUILDDATE_STRING="" GIT_COMMIT_ID="" GIT_COMMIT_DATE="" GIT_BRANCH="illuminant"
  OPENRGB_SYSTEM_PLUGIN_DIRECTORY="")
target_compile_options(openrgb PRIVATE -w)
target_link_libraries(openrgb PRIVATE PkgConfig::USB PkgConfig::HID Threads::Threads ${CMAKE_DL_LIBS})
target_precompile_headers(openrgb PRIVATE
  "$<$<COMPILE_LANGUAGE:CXX>:${OPENRGB}/precompiled_header.h>"
  "$<$<COMPILE_LANGUAGE:CXX>:${OPENRGB}/RGBController/RGBController.h>")
install(TARGETS openrgb DESTINATION lib/illuminant)
install(FILES "${OPENRGB}/LICENSE" DESTINATION lib/illuminant RENAME openrgb.LICENSE)
