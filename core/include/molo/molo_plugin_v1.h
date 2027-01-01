#ifndef MOLO_PLUGIN_V1_H
#define MOLO_PLUGIN_V1_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define MOLO_PLUGIN_API_VERSION_1 1u
#define MOLO_WRITABLE_EFLAGS_MASK 0x000008D5u

#define MOLO_ERR_OK                ((int32_t)0)
#define MOLO_ERR_INVALID_ARG       ((int32_t)-1)
#define MOLO_ERR_UNSUPPORTED       ((int32_t)-2)
#define MOLO_ERR_PERMISSION_DENIED ((int32_t)-3)
#define MOLO_ERR_BUFFER_TOO_SMALL  ((int32_t)-4)
#define MOLO_ERR_WOULD_DEADLOCK    ((int32_t)-5)
#define MOLO_ERR_OUT_OF_SLOTS      ((int32_t)-6)
#define MOLO_ERR_EXCEPTION         ((int32_t)-7)

#define MOLO_EDITION_UNKNOWN   0u
#define MOLO_EDITION_STEAM_PCR 1u
#define MOLO_EDITION_STEAM_WW  2u
#define MOLO_EDITION_GOG       3u
#define MOLO_EDITION_EPIC      4u

typedef uint8_t MoLoBool;
#define MOLO_FALSE ((MoLoBool)0u)
#define MOLO_TRUE  ((MoLoBool)1u)

#pragma pack(push, 8)

typedef struct MoLoStrView {
    const char* data;
    uint32_t len;
} MoLoStrView;

typedef struct MoLoPluginInfoV1 {
    uint32_t struct_size;
    uint32_t api_version;
    MoLoStrView id;
    MoLoStrView version;
} MoLoPluginInfoV1;

/*
 * Host metadata provided to native-x86 plugins.
 * Intentionally omits Named Pipe name so plugins cannot bypass IpcRouter & rate limits.
 */
typedef struct MoLoHostInfoV1 {
    uint32_t struct_size;
    uint32_t api_version;
    MoLoStrView core_version;
    MoLoStrView profile_id_utf8;
    MoLoStrView plugin_install_dir_utf8;
    MoLoStrView plugin_data_dir_utf8;
    MoLoStrView game_dir_utf8;
    MoLoStrView docs_dir_utf8;
    uint32_t edition;
    MoLoStrView exe_sha256;
    uint32_t pid;
    MoLoBool is_laa_4gb;
    MoLoBool xnvse_active;
    MoLoBool main_loop_tick;
    uint8_t reserved0;
} MoLoHostInfoV1;

/*
 * Snapshot of 32-bit x86 registers for hook_create_mid callbacks.
 * Writable: eax..edi, ebp, and status bits of eflags masked by MOLO_WRITABLE_EFLAGS_MASK (0x08D5).
 * Read-only: esp, eip, and system bits of eflags (TF/DF/IF).
 */
typedef struct MoLoCpuContextX86 {
    uint32_t struct_size;
    uint32_t eax;
    uint32_t ebx;
    uint32_t ecx;
    uint32_t edx;
    uint32_t esi;
    uint32_t edi;
    uint32_t ebp;
    uint32_t esp;
    uint32_t eflags;
    uint32_t eip;
} MoLoCpuContextX86;

typedef void(__cdecl* MoLoMidHookFn)(MoLoCpuContextX86* ctx, void* user_data);
typedef void(__cdecl* MoLoIpcMsgFn)(MoLoStrView sub_type, MoLoStrView json_payload, void* user_data);
typedef void(__cdecl* MoLoTickFn)(double delta_sec, void* user_data);
typedef void(__cdecl* MoLoCapabilityFn)(
    MoLoBool xnvse_active,
    MoLoBool main_loop_tick,
    void* user_data);
typedef void(__cdecl* MoLoMainThreadTaskFn)(void* user_data);

/*
 * Per-plugin host API vtable. Functions for ungranted capabilities are NULL.
 * query_bridge is a frozen 4-byte slot for M2-M5 host-owned bridges (molo.*); always returns NULL in v0.4.
 */
typedef struct MoLoHostApiV1 {
    uint32_t struct_size;
    uint32_t api_version;
    void* host_ctx;

    void(__cdecl* log)(void* host_ctx, MoLoStrView level, MoLoStrView msg);
    int32_t(__cdecl* pattern_find_in_text)(
        void* host_ctx,
        MoLoStrView ida_pattern,
        uint32_t* out_va32);
    int32_t(__cdecl* ipc_send_msg)(
        void* host_ctx,
        MoLoStrView sub_type,
        MoLoStrView json_payload);
    int32_t(__cdecl* ipc_register_handler)(
        void* host_ctx,
        MoLoStrView sub_type,
        MoLoIpcMsgFn fn,
        void* user_data,
        uint64_t* out_handle);
    int32_t(__cdecl* ipc_unregister_handler)(void* host_ctx, uint64_t handle);
    int32_t(__cdecl* register_tick)(
        void* host_ctx,
        MoLoTickFn fn,
        void* user_data,
        uint64_t* out_handle);
    int32_t(__cdecl* unregister_tick)(void* host_ctx, uint64_t handle);
    int32_t(__cdecl* register_capability_listener)(
        void* host_ctx,
        MoLoCapabilityFn fn,
        void* user_data,
        uint64_t* out_handle);
    int32_t(__cdecl* schedule_main_thread)(
        void* host_ctx,
        MoLoMainThreadTaskFn fn,
        void* user_data);
    int32_t(__cdecl* hook_create_mid)(
        void* host_ctx,
        uint32_t target_va32,
        MoLoMidHookFn callback,
        void* user_data,
        uint64_t* out_handle);
    int32_t(__cdecl* hook_create_inline_unsafe)(
        void* host_ctx,
        uint32_t target_va32,
        void* detour,
        void** out_original,
        uint64_t* out_handle);
    int32_t(__cdecl* hook_enable)(void* host_ctx, uint64_t handle, MoLoBool enable);
    int32_t(__cdecl* hook_destroy)(void* host_ctx, uint64_t handle);
    const void*(__cdecl* query_bridge)(
        void* host_ctx,
        MoLoStrView bridge_id,
        uint32_t min_abi_ver,
        uint32_t* out_abi_ver);
    const void*(__cdecl* xnvse_query_interface)(void* host_ctx, uint32_t iface_id);
} MoLoHostApiV1;

#pragma pack(pop)

/* Mandatory 3 __cdecl plugin entrypoints */
typedef MoLoBool(__cdecl* MoLoPluginQueryFn)(
    const MoLoHostInfoV1* host,
    MoLoPluginInfoV1* out_info);
typedef int32_t(__cdecl* MoLoPluginInitFn)(
    const MoLoHostApiV1* api,
    const MoLoHostInfoV1* host);
typedef void(__cdecl* MoLoPluginShutdownFn)(void);

#ifdef __cplusplus
}
#endif

#endif /* MOLO_PLUGIN_V1_H */
