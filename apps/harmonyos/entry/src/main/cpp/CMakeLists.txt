cmake_minimum_required(VERSION 3.5.0)
project(simple_live_entry)

set(NATIVERENDER_ROOT_PATH ${CMAKE_CURRENT_SOURCE_DIR})
set(OHOS_RUST_INCLUDE ${CMAKE_CURRENT_SOURCE_DIR}/../../../../../../crates/simple_live_ohos/include)
set(OHOS_RUST_LIB ${CMAKE_CURRENT_SOURCE_DIR}/../../../libs/${OHOS_ARCH}/libsimple_live_ohos.so)

include_directories(
    ${NATIVERENDER_ROOT_PATH}
    ${OHOS_RUST_INCLUDE}
)

add_library(simple_live_ohos SHARED IMPORTED)
set_target_properties(simple_live_ohos PROPERTIES
    IMPORTED_LOCATION ${OHOS_RUST_LIB}
    IMPORTED_SONAME libsimple_live_ohos.so
)

add_library(entry SHARED
    vault.cpp
    native_player.cpp
    napi_init.cpp
)

target_link_libraries(entry PUBLIC
    simple_live_ohos
    libace_napi.z.so
    libhilog_ndk.z.so
    libhuks_ndk.z.so
    libnative_window.so
    libnative_media_core.so
    libnative_media_codecbase.so
    libnative_media_vdec.so
    libnative_media_acodec.so
    libohaudio.so
)
