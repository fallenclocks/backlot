#ifndef GTA_SCENE_PLUGIN_SDK_H
#define GTA_SCENE_PLUGIN_SDK_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define GTA_SCENE_ABI_MAJOR 0
#define GTA_SCENE_ABI_MINOR 9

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
    GTA_SDK_INTERNAL_ERROR = 6,
    GTA_SDK_NOT_FOUND = 7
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
    GTA_HOOK_ON_L2_PROMPT = 4,
    GTA_HOOK_ON_PROMPT_SELECTED = 5,
    GTA_HOOK_ON_RADIAL_SELECTED = 6,
    GTA_HOOK_ON_MENU_ACTION = 7,
    GTA_HOOK_ON_CUSTOM_EVENT = 8,
    GTA_HOOK_ON_WITNESS_ALERT = 9,
    GTA_HOOK_ON_PRE_DEATH = 10,
    GTA_HOOK_ON_CONSEQUENCE_RESOLVE = 11,
    GTA_HOOK_ON_HANDOFF = 12,
    GTA_HOOK_ON_GAME_TIMER = 13,
    GTA_HOOK_ON_HOTKEY = 14,
    /* v0.7 tiered periodic hooks (param_hash carries quantized elapsed microseconds) */
    GTA_HOOK_ON_TICK_SIM = 15,
    GTA_HOOK_ON_FRAME = 16,
    /* v0.8 garment state transition & approach failure hooks */
    GTA_HOOK_ON_GARMENT_STATE_CHANGED = 17,
    GTA_HOOK_ON_APPROACH_FAILED = 18,
    /* v0.9 state-bag, region, time-skip, and console hooks */
    GTA_HOOK_ON_STATE_CHANGED = 19,
    GTA_HOOK_ON_REGION_CHANGED = 20,
    GTA_HOOK_ON_TIME_SKIP = 21,
    GTA_HOOK_ON_CONSOLE_COMMAND = 22,
    /* v0.9 Sprint B: scene interception, wardrobe/world state edges & controller UI hooks */
    GTA_HOOK_ON_SCENE_PREPARING = 23,
    GTA_HOOK_ON_SCENE_NODE_ENTERING = 24,
    GTA_HOOK_ON_OUTFIT_CHANGED = 25,
    GTA_HOOK_ON_ITEM_EQUIPPED = 26,
    GTA_HOOK_ON_ENTITY_STREAMED_IN = 27,
    GTA_HOOK_ON_COMBAT_STATE_CHANGED = 28,
    GTA_HOOK_ON_ACTOR_WEAPON_CHANGED = 29,
    GTA_HOOK_ON_FALL_LANDED = 30,
    GTA_HOOK_ON_RAGDOLL_CHANGED = 31,
    GTA_HOOK_ON_MENU_OPEN = 32,
    GTA_HOOK_ON_CHOICE_RESOLVED = 33,
    GTA_HOOK_ON_QTE_FINISHED = 34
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

/* Decode quantized elapsed microseconds from param_hash on periodic tick hooks (v0.7+). */
static inline float gta_hook_event_delta_sec(const GtaHookEvent* ev) {
    return ev ? (float)((double)ev->param_hash * 1e-6) : 0.0f;
}

typedef uint32_t (*GtaNativeHookFn)(void* user_ctx, const GtaHookEvent* event);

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

typedef struct GtaTriggerSceneDesc {
    uint64_t scene_hash;
    const uint64_t* actor_handles;
    size_t actor_count;
    uint64_t anchor_hash;
} GtaTriggerSceneDesc;

typedef struct GtaActorQuerySnapshot {
    uint64_t actor_handle;
    float health_norm;
    float stamina_norm;
    uint32_t in_scene;
    uint32_t flags;
    uint64_t region_hash;
    float pos_xyz[3];
    uint32_t _pad;
} GtaActorQuerySnapshot;

typedef struct GtaMenuTabDesc {
    uint64_t tab_id_hash;
    const uint8_t* title_utf8;
    size_t title_len;
    int32_t priority;
    int32_t _pad;
} GtaMenuTabDesc;

/* kind values: 0 = Action, 1 = Toggle, 2 = Slider */
typedef struct GtaMenuItemDesc {
    uint64_t item_id_hash;
    uint64_t tab_id_hash;
    const uint8_t* label_utf8;
    size_t label_len;
    uint32_t kind;
    uint32_t default_bool;
    float default_f32;
    float min_f32;
    float max_f32;
    float step_f32;
    int32_t priority;
    int32_t _pad;
} GtaMenuItemDesc;

typedef struct GtaHotkeyDesc {
    uint64_t action_id_hash;
    uint32_t default_vk;
    uint32_t modifiers;
    const uint8_t* label_utf8;
    size_t label_len;
    uint32_t allow_conflict;
    uint32_t _pad;
} GtaHotkeyDesc;

typedef struct GtaContactTelemetryV1 {
    uint32_t struct_size;
    uint32_t entry_contact;
    float depth_m;
    float normalized_depth;
    float radial_offset_x;
    float radial_offset_z;
    float radial_strain;
    float axial_velocity_mps;
} GtaContactTelemetryV1;

typedef struct GtaHookPayloadView {
    uint32_t struct_size;
    uint32_t kind;
    uint64_t topic_hash;
    const uint8_t* payload_utf8;
    size_t payload_len;
    uint64_t extra_u64;
    float extra_f32;
    uint32_t _pad;
} GtaHookPayloadView;

typedef struct GtaBoneTransformV1 {
    float pos_xyz[3];
    float rot_xyzw[4];
    float scale_xyz[3];
} GtaBoneTransformV1;

typedef struct GtaBonePoseOverrideV1 {
    uint16_t bone_id;
    uint16_t flags; /* bit 0=translation, bit 1=rotation, bit 2=scale */
    float weight;
    float local_translation[3];
    float local_rotation[4];
    float local_scale[3];
} GtaBonePoseOverrideV1;

typedef struct GtaPhysicsApiV1 {
    uint32_t struct_size;
    uint32_t version;
    uint32_t (*get_world_bone_transform)(
        void* ctx,
        uint64_t actor_handle,
        uint16_t bone_id,
        GtaBoneTransformV1* out_transform
    );
    uint32_t (*apply_bone_pose_overrides)(
        void* ctx,
        uint64_t actor_handle,
        uint32_t additive,
        float weight,
        const GtaBonePoseOverrideV1* overrides,
        size_t override_count
    );
} GtaPhysicsApiV1;

typedef struct GtaDebugDrawApiV1 {
    uint32_t struct_size;
    uint32_t version;
    uint32_t (*draw_line)(
        void* ctx,
        const float* start_xyz,
        const float* end_xyz,
        uint32_t rgba,
        float ttl_sec
    );
    uint32_t (*draw_sphere)(
        void* ctx,
        const float* center_xyz,
        float radius_m,
        uint32_t rgba,
        float ttl_sec
    );
} GtaDebugDrawApiV1;

typedef struct GtaHostApiVTable {
    /* v0.1 prefix */
    uint16_t abi_major;
    uint16_t abi_minor;
    uint32_t struct_size;
    void* host_ctx;
    uint64_t (*intern_str)(void* ctx, const uint8_t* ptr, size_t len);
    uint32_t (*get_core_meter)(void* ctx, uint64_t actor_handle, uint32_t meter_id, float* out_val);
    uint32_t (*queue_abort_scene)(void* ctx, uint64_t scene_handle);
    void (*free_bytes)(void* ctx, uint8_t* ptr, size_t len, size_t align);
    /* v0.2 additions */
    uint32_t (*register_prompt)(void* ctx, const GtaPromptDesc* desc);
    uint32_t (*register_radial_entry)(void* ctx, const GtaRadialEntryDesc* desc);
    uint32_t (*set_hud_meter)(void* ctx, const GtaHudMeterDesc* desc);
    /* v0.3 additions */
    uint32_t (*register_hook)(
        void* ctx,
        uint32_t kind,
        int32_t priority,
        GtaNativeHookFn callback,
        void* user_ctx
    );
    uint32_t (*queue_trigger_scene)(void* ctx, const GtaTriggerSceneDesc* desc);
    uint32_t (*query_actor)(
        void* ctx,
        uint64_t actor_handle,
        GtaActorQuerySnapshot* out_actor
    );
    uint32_t (*get_custom_meter)(
        void* ctx,
        uint64_t actor_handle,
        uint64_t meter_key_hash,
        float* out_val
    );
    uint64_t (*get_world_tick)(void* ctx);
    uint32_t (*register_menu_tab)(void* ctx, const GtaMenuTabDesc* desc);
    uint32_t (*register_menu_item)(void* ctx, const GtaMenuItemDesc* desc);
    uint32_t (*get_config_str)(
        void* ctx,
        const uint8_t* key_utf8,
        size_t key_len,
        uint8_t* out_buf,
        size_t out_cap,
        size_t* out_written
    );
    /* v0.6 additions */
    uint32_t (*resolve_address_id)(void* ctx, uint64_t address_id, uint64_t* out_va);
    uint32_t (*resolve_native_hash)(void* ctx, uint64_t canonical_hash, uint64_t* out_current_hash);
    uint32_t (*register_hotkey)(void* ctx, const GtaHotkeyDesc* desc);
    /* v0.8 additions */
    int32_t (*set_scene_phase_warp)(void* ctx, uint64_t scene_handle, uint8_t profile);
    int32_t (*set_spring_bone_scale)(void* ctx, uint64_t scene_handle, float scale);
    int32_t (*set_garment_state)(void* ctx, uint64_t actor_handle, uint8_t slot, uint8_t state);
    int32_t (*get_contact_telemetry)(
        void* ctx,
        uint64_t scene_handle,
        uint64_t corridor_hash,
        float* out_6_floats
    );
    /* v0.9 additions */
    uint32_t (*query_interface)(
        void* ctx,
        uint64_t iface_id,
        uint32_t min_ver,
        const void** out_iface
    );
    uint32_t (*get_contact_telemetry_v1)(
        void* ctx,
        uint64_t scene_handle,
        uint64_t corridor_hash,
        GtaContactTelemetryV1* out_telemetry
    );
    uint32_t (*get_hook_payload)(
        void* ctx,
        GtaHookPayloadView* out_payload
    );
} GtaHostApiVTable;

/* Required plugin exports */
GTA_PLUGIN_EXPORT uint32_t plugin_query_info(GtaPluginInfo* out_info, size_t out_size);
GTA_PLUGIN_EXPORT uint32_t plugin_init(const GtaHostApiVTable* host);

/* Optional plugin export (v0.3+): invoked before library unload */
GTA_PLUGIN_EXPORT void plugin_shutdown(void);

#ifdef __cplusplus
}
#endif

#endif /* GTA_SCENE_PLUGIN_SDK_H */
