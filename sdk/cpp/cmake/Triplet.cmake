# Native Dependencies Build Once: Release Only, Static Libraries on the Dynamic Release Runtime.
# Include Before project(), So vcpkg Installs This Triplet for the SDK and Every Standalone Consumer.
if(CMAKE_HOST_WIN32)
    set(VCPKG_TARGET_TRIPLET x64-windows-static-md-release CACHE STRING "Dependency Triplet")
else()
    set(VCPKG_TARGET_TRIPLET x64-linux-release CACHE STRING "Dependency Triplet")
endif()
set(VCPKG_HOST_TRIPLET "${VCPKG_TARGET_TRIPLET}" CACHE STRING "Code Generator Triplet")
set(CMAKE_MSVC_RUNTIME_LIBRARY MultiThreadedDLL)
