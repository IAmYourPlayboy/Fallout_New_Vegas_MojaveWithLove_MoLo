/* Pure C11 ABI verification compiled strictly with MSVC /TC /std:c11 /W4 /WX */
#include "molo/molo_plugin_v1.h"

_Static_assert(sizeof(MoLoBool) == 1, "MoLoBool must be 1 byte");
_Static_assert(sizeof(((MoLoHostInfoV1*)0)->edition) == 4, "edition must be uint32_t (4 bytes)");
_Static_assert(sizeof(((MoLoHostInfoV1*)0)->plugin_data_dir_utf8) == sizeof(MoLoStrView),
               "MoLoHostInfoV1 must expose plugin_data_dir_utf8");
_Static_assert(sizeof(((MoLoHostApiV1*)0)->pattern_find_in_text) == sizeof(void*),
               "MoLoHostApiV1 must expose pattern_find_in_text");
_Static_assert(sizeof(((MoLoHostApiV1*)0)->query_bridge) == sizeof(void*),
               "MoLoHostApiV1 must expose 4-byte M2-M5 query_bridge slot");
_Static_assert(sizeof(((MoLoHostApiV1*)0)->hook_create_mid) == sizeof(void*),
               "MoLoHostApiV1 must expose hook_create_mid");
_Static_assert(sizeof(((MoLoHostApiV1*)0)->hook_create_inline_unsafe) == sizeof(void*),
               "MoLoHostApiV1 must expose hook_create_inline_unsafe");
_Static_assert(sizeof(MoLoCpuContextX86) == 44, "MoLoCpuContextX86 must be 11 * uint32_t (no dup ebp)");
_Static_assert(MOLO_PLUGIN_API_VERSION_1 == 1u, "API version 1 must be 1");
_Static_assert(MOLO_WRITABLE_EFLAGS_MASK == 0x000008D5u, "Writable EFLAGS mask must be 0x08D5");

int molo_verify_c11_abi_runtime(void) {
    MoLoHostInfoV1 info;
    info.struct_size = (uint32_t)sizeof(MoLoHostInfoV1);
    info.api_version = MOLO_PLUGIN_API_VERSION_1;
    info.edition = MOLO_EDITION_STEAM_PCR;
    info.is_laa_4gb = MOLO_FALSE;
    info.xnvse_active = MOLO_FALSE;
    info.main_loop_tick = MOLO_FALSE;
    info.reserved0 = 0u;

    MoLoHostApiV1 api;
    api.struct_size = (uint32_t)sizeof(MoLoHostApiV1);
    api.api_version = MOLO_PLUGIN_API_VERSION_1;
    api.host_ctx = NULL;
    api.query_bridge = NULL;

    return (info.struct_size > 0 && api.struct_size > 0 && info.edition == MOLO_EDITION_STEAM_PCR) ? 1 : 0;
}
