#ifndef GTA_SCENE_PLUGIN_SDK_H
#define GTA_SCENE_PLUGIN_SDK_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define GTA_SCENE_ABI_MAJOR 0
#define GTA_SCENE_ABI_MINOR 2

#if defined(_WIN32)
#define GTA_PLUGIN_EXPORT __declspec(dllexport)
#else
#define GTA_PLUGIN_EXPORT __attribute__((visibility("default")))
#endif

typedef uint32_t GtaSdkStatus;
enum {
    GTA_SDK_OK = 0,
    GTA_SDK_INVALID_HANDLE = 1,
    GTA_SDK_BUFFER_TOO_SMALL = 2,
    GTA_SDK_ABI_MISMATCH = 3,
    GTA_SDK_REENTRANCY_DENIED = 4,
    GTA_SDK_BUDGET_EXCEEDED = 5,
    GTA_SDK_INTERNAL_ERROR = 6
};

typedef uint32_t GtaHookResult;
enum {
    GTA_HOOK_PASS_THROUGH = 0,
    GTA_HOOK_HANDLED = 1
};

typedef uint32_t GtaHookKind;
enum {
    GTA_HOOK_ON_SCENE_START = 0,
    GTA_HOOK_ON_SCENE_END = 1,
    GTA_HOOK_ON_INPUT_OVERRIDE = 2,
    GTA_HOOK_ON_TICK_1HZ = 3,
    GTA_HOOK_ON_L2_PROMPT = 4
};

typedef struct GtaPluginInfo {
    uint16_t abi_major;
    uint16_t abi_minor;
    uint32_t struct_size;
    uint64_t plugin_id_hash;
    const uint8_t* name_utf8;
    size_t name_len;
} GtaPluginInfo;

typedef struct GtaHookEvent {
    uint32_t kind;
    uint32_t _pad;
    uint64_t tick;
    uint64_t scene_handle;
    uint64_t actor_handle;
    uint64_t param_hash;
} GtaHookEvent;

typedef struct GtaPromptDesc {
    uint64_t id_hash;
    uint64_t scene_hash;
    const uint8_t* label_utf8;
    size_t label_len;
    const uint8_t* input_hint_utf8;
    size_t input_hint_len;
    int32_t priority;
    int32_t _pad;
} GtaPromptDesc;

typedef struct GtaRadialEntryDesc {
    uint64_t id_hash;
    uint64_t category_hash;
    uint64_t action_hash;
    const uint8_t* label_utf8;
    size_t label_len;
    int32_t priority;
    int32_t _pad;
} GtaRadialEntryDesc;

typedef struct GtaHudMeterDesc {
    uint64_t id_hash;
    uint64_t meter_key_hash;
    const uint8_t* label_utf8;
    size_t label_len;
    float value_norm;
    uint32_t visible;
} GtaHudMeterDesc;

typedef struct GtaHostApiVTable {
    uint16_t abi_major;
    uint16_t abi_minor;
    uint32_t struct_size;
    void* host_ctx;
    uint64_t (*intern_str)(void* ctx, const uint8_t* ptr, size_t len);
    uint32_t (*get_core_meter)(void* ctx, uint64_t actor_handle, uint32_t meter_id, float* out_val);
    uint32_t (*queue_abort_scene)(void* ctx, uint64_t scene_handle);
    void (*free_bytes)(void* ctx, uint8_t* ptr, size_t len, size_t align);
    uint32_t (*register_prompt)(void* ctx, const GtaPromptDesc* desc);
    uint32_t (*register_radial_entry)(void* ctx, const GtaRadialEntryDesc* desc);
    uint32_t (*set_hud_meter)(void* ctx, const GtaHudMeterDesc* desc);
} GtaHostApiVTable;

/* Required plugin exports */
GTA_PLUGIN_EXPORT uint32_t plugin_query_info(GtaPluginInfo* out_info, size_t out_size);
GTA_PLUGIN_EXPORT uint32_t plugin_init(const GtaHostApiVTable* host);

#ifdef __cplusplus
}
#endif

#endif /* GTA_SCENE_PLUGIN_SDK_H */
