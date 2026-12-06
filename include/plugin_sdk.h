#ifndef GTA_SCENE_PLUGIN_SDK_H
#define GTA_SCENE_PLUGIN_SDK_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define GTA_SCENE_ABI_MAJOR 0
#define GTA_SCENE_ABI_MINOR 11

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
    GTA_SDK_NOT_FOUND = 7,
    GTA_SDK_BUSY = 8,
    /* v0.11: the live backend cannot do what was asked right now; nothing was queued. */
    GTA_SDK_UNSUPPORTED = 9
};

/* Live backend capability ids for GtaHostApiVTable::query_capability (v0.11).
 * Ids are stable: a new capability takes a new id, an existing one is never renumbered.
 * The quoted names are what Lua `host.supports(name)` takes. */
#define GTA_CAPABILITY_GAME_COMMANDS 1u    /* "game_commands": game natives can be issued at all */
#define GTA_CAPABILITY_SKELETON_POSE 2u    /* "skeleton_pose": bone pose writes reach the game */
#define GTA_CAPABILITY_GARMENT_CATEGORY 3u /* "garment_category": clothing categories can change */
#define GTA_CAPABILITY_GARMENT_STATE 4u    /* "garment_state": a bare slot state changes the game */
#define GTA_CAPABILITY_CUSTOM_BODY_DRAW 5u /* "custom_body_draw": a bound custom-body mesh draws */
#define GTA_CAPABILITY_WORLD_PROBE 6u      /* "world_probe": world ray and sweep probes answer */
#define GTA_CAPABILITY_NATIVE_PROMPT 7u    /* "native_prompt": native game prompts can register */

typedef uint32_t GtaHookResult;
enum {
    GTA_HOOK_PASS_THROUGH = 0,
    GTA_HOOK_HANDLED = 1
};

typedef uint32_t GtaHookVerdict;
enum {
    GTA_VERDICT_ALLOW = 0,
    GTA_VERDICT_MODIFY = 1,
    GTA_VERDICT_CANCEL = 2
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
    /* v0.9 combat, weapon, lifecycle & shocking event interception hooks */
    GTA_HOOK_ON_ACTOR_DAMAGED = 19,
    GTA_HOOK_ON_MELEE_IMPACT = 20,
    GTA_HOOK_ON_WEAPON_FIRED = 21,
    GTA_HOOK_ON_ENTITY_CREATED = 22,
    GTA_HOOK_ON_ENTITY_REMOVED = 23,
    GTA_HOOK_ON_SHOCKING_EVENT = 24,
    /* v0.10 physical impact & world event primitives */
    GTA_HOOK_ON_PHYSICAL_IMPACT = 25,
    GTA_HOOK_ON_WORLD_EVENT = 26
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

typedef struct GtaMutableHookEvent {
    uint32_t struct_size;
    uint32_t kind;
    uint64_t tick;
    uint32_t event_type_hash;
    uint32_t flags;
    uint64_t source_actor;
    uint64_t target_actor;
    float world_pos[3];
    float radius_m;
    uint64_t payload_u64;
    float amount;
    uint32_t _pad;
} GtaMutableHookEvent;

typedef uint32_t (*GtaNativeMutableHookFn)(void* user_ctx, GtaMutableHookEvent* event);

typedef uint32_t (*GtaNativeRpcFn)(
    void* user_ctx,
    const uint8_t* req_utf8,
    size_t req_len,
    uint8_t* out_buf,
    size_t out_cap,
    size_t* out_written
);

enum {
    GTA_PLAY_CLIP_FLAG_LOOP_SET = 1u << 0,
    GTA_PLAY_CLIP_FLAG_LOOP_VAL = 1u << 1,
    GTA_PLAY_CLIP_FLAG_ADDITIVE_SET = 1u << 2,
    GTA_PLAY_CLIP_FLAG_ADDITIVE_VAL = 1u << 3
};

typedef struct GtaPlayClipDesc {
    uint32_t struct_size;
    uint32_t flags;
    uint64_t actor_handle;
    const uint8_t* clip_ref_utf8;
    size_t clip_ref_len;
    uint64_t bone_mask_hash;
    float rate;
    float blend_in_sec;
    float blend_out_sec;
    float duration_sec;
} GtaPlayClipDesc;

enum {
    GTA_XPBD_TETHER_FLAG_UNILATERAL_SLACK = 1u << 0,
    GTA_XPBD_TETHER_FLAG_HAS_ROPE_SLOT = 1u << 1
};

typedef struct GtaDirectTouchGrabDesc {
    uint32_t struct_size;
    uint32_t _pad0;
    uint64_t scene_handle;
    uint64_t actor_handle;
    const uint8_t* bone_name_utf8;
    size_t bone_name_len;
    float target_world[3];
    float stiffness_scale;
} GtaDirectTouchGrabDesc;

typedef struct GtaDirectTouchImpulseDesc {
    uint32_t struct_size;
    uint32_t _pad0;
    uint64_t scene_handle;
    uint64_t actor_handle;
    const uint8_t* bone_name_utf8;
    size_t bone_name_len;
    float impulse_ns[3];
    uint32_t _pad1;
} GtaDirectTouchImpulseDesc;

typedef struct GtaXpbdTetherDesc {
    uint32_t struct_size;
    uint32_t flags;
    uint64_t scene_handle;
    uint64_t tether_id;
    uint64_t actor_handle;
    const uint8_t* bone_name_utf8;
    size_t bone_name_len;
    float anchor_world[3];
    float max_length_m;
    float compliance;
    uint32_t visual_rope_slot;
} GtaXpbdTetherDesc;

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
    uint32_t (*register_mutable_hook)(
        void* ctx,
        uint32_t kind,
        int32_t priority,
        GtaNativeMutableHookFn callback,
        void* user_ctx
    );
    uint32_t (*export_rpc)(
        void* ctx,
        uint64_t fn_hash,
        GtaNativeRpcFn callback,
        void* user_ctx
    );
    uint32_t (*call_export)(
        void* ctx,
        uint64_t plugin_hash,
        uint64_t fn_hash,
        const uint8_t* req_utf8,
        size_t req_len,
        uint8_t* out_buf,
        size_t out_cap,
        size_t* out_written
    );
    uint32_t (*has_export)(void* ctx, uint64_t plugin_hash, uint64_t fn_hash);
    uint32_t (*play_clip)(void* ctx, const GtaPlayClipDesc* desc);
    uint32_t (*stop_clip)(void* ctx, uint64_t actor_handle, float blend_out_sec);
    uint32_t (*is_playing_clip)(
        void* ctx,
        uint64_t actor_handle,
        const uint8_t* clip_filter_utf8,
        size_t clip_filter_len
    );
    uint64_t (*get_event_payload_hash)(void* ctx);
    /* v0.10 additions */
    uint32_t (*direct_touch_grab)(void* ctx, const GtaDirectTouchGrabDesc* desc);
    uint32_t (*direct_touch_release)(
        void* ctx,
        uint64_t scene_handle,
        uint64_t actor_handle,
        const uint8_t* bone_name_utf8,
        size_t bone_name_len
    );
    uint32_t (*direct_touch_impulse)(void* ctx, const GtaDirectTouchImpulseDesc* desc);
    uint32_t (*upsert_xpbd_tether)(void* ctx, const GtaXpbdTetherDesc* desc);
    uint32_t (*remove_xpbd_tether)(void* ctx, uint64_t scene_handle, uint64_t tether_id);
    /* v0.11 addition */
    /* GTA_SDK_OK if the live backend supports `capability_id` (a GTA_CAPABILITY_* id) right
     * now; GTA_SDK_UNSUPPORTED if it does not or the id is unknown. The answer follows the
     * game's state, so ask from a hook: outside a hook (in plugin_init) nothing is supported. */
    uint32_t (*query_capability)(void* ctx, uint32_t capability_id);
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
