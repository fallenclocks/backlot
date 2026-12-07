#pragma once

#include "plugin_sdk.h"
#include <array>
#include <cstdint>
#include <cstring>
#include <optional>
#include <string>
#include <string_view>

namespace backlot {

constexpr uint64_t fnv1a_64(std::string_view s) noexcept {
    uint64_t h = 0xcbf29ce484222325ULL;
    for (unsigned char c : s) {
        h ^= static_cast<uint64_t>(c);
        h *= 0x00000100000001b3ULL;
    }
    return h;
}

inline float event_delta_sec(const GtaHookEvent& ev) noexcept {
    return static_cast<float>(static_cast<double>(ev.param_hash) * 1e-6);
}

inline float event_delta_ms(const GtaHookEvent& ev) noexcept {
    return static_cast<float>(static_cast<double>(ev.param_hash) * 1e-3);
}

class HostApi {
public:
    explicit HostApi(const GtaHostApiVTable* vtable) noexcept : vt_(vtable) {}

    bool valid() const noexcept { return vt_ != nullptr; }
    const GtaHostApiVTable* raw() const noexcept { return vt_; }

    uint64_t intern(std::string_view s) const noexcept {
        if (!vt_ || !vt_->intern_str) return 0;
        return vt_->intern_str(
            vt_->host_ctx,
            reinterpret_cast<const uint8_t*>(s.data()),
            s.size()
        );
    }

    uint64_t world_tick() const noexcept {
        return (vt_ && vt_->get_world_tick) ? vt_->get_world_tick(vt_->host_ctx) : 0;
    }

    GtaSdkStatus register_hook(
        GtaHookKind kind,
        int32_t priority,
        GtaNativeHookFn cb,
        void* user_ctx = nullptr
    ) const noexcept {
        if (!vt_ || !vt_->register_hook) return GTA_SDK_ABI_MISMATCH;
        return vt_->register_hook(vt_->host_ctx, kind, priority, cb, user_ctx);
    }

    std::optional<GtaActorQuerySnapshot> query_actor(uint64_t actor_handle) const noexcept {
        if (!vt_ || !vt_->query_actor) return std::nullopt;
        GtaActorQuerySnapshot snap{};
        if (vt_->query_actor(vt_->host_ctx, actor_handle, &snap) == GTA_SDK_OK) {
            return snap;
        }
        return std::nullopt;
    }

    std::optional<uint64_t> resolve_address(uint64_t address_id) const noexcept {
        if (!vt_ || !vt_->resolve_address_id) return std::nullopt;
        uint64_t va = 0;
        if (vt_->resolve_address_id(vt_->host_ctx, address_id, &va) == GTA_SDK_OK) {
            return va;
        }
        return std::nullopt;
    }

    std::optional<uint64_t> resolve_native(uint64_t canonical_hash) const noexcept {
        if (!vt_ || !vt_->resolve_native_hash) return std::nullopt;
        uint64_t current = 0;
        if (vt_->resolve_native_hash(vt_->host_ctx, canonical_hash, &current) == GTA_SDK_OK) {
            return current;
        }
        return std::nullopt;
    }

    GtaSdkStatus register_hotkey(
        std::string_view action_id,
        std::string_view label,
        uint32_t default_vk,
        uint32_t modifiers = 0,
        bool allow_conflict = false
    ) const noexcept {
        if (!vt_ || !vt_->register_hotkey) return GTA_SDK_ABI_MISMATCH;
        GtaHotkeyDesc desc{};
        desc.action_id_hash = fnv1a_64(action_id);
        desc.default_vk = default_vk;
        desc.modifiers = modifiers;
        desc.label_utf8 = reinterpret_cast<const uint8_t*>(label.data());
        desc.label_len = label.size();
        desc.allow_conflict = allow_conflict ? 1u : 0u;
        return vt_->register_hotkey(vt_->host_ctx, &desc);
    }

    GtaSdkStatus register_menu_tab(
        std::string_view tab_id,
        std::string_view title,
        int32_t priority = 0
    ) const noexcept {
        if (!vt_ || !vt_->register_menu_tab) return GTA_SDK_ABI_MISMATCH;
        GtaMenuTabDesc desc{};
        desc.tab_id_hash = fnv1a_64(tab_id);
        desc.title_utf8 = reinterpret_cast<const uint8_t*>(title.data());
        desc.title_len = title.size();
        desc.priority = priority;
        return vt_->register_menu_tab(vt_->host_ctx, &desc);
    }

    GtaSdkStatus register_menu_toggle(
        std::string_view tab_id,
        std::string_view item_id,
        std::string_view label,
        bool default_val,
        int32_t priority = 0
    ) const noexcept {
        if (!vt_ || !vt_->register_menu_item) return GTA_SDK_ABI_MISMATCH;
        GtaMenuItemDesc desc{};
        desc.item_id_hash = fnv1a_64(item_id);
        desc.tab_id_hash = fnv1a_64(tab_id);
        desc.label_utf8 = reinterpret_cast<const uint8_t*>(label.data());
        desc.label_len = label.size();
        desc.kind = 1;
        desc.default_bool = default_val ? 1u : 0u;
        desc.priority = priority;
        return vt_->register_menu_item(vt_->host_ctx, &desc);
    }

    GtaSdkStatus register_menu_slider(
        std::string_view tab_id,
        std::string_view item_id,
        std::string_view label,
        float default_val,
        float min_val,
        float max_val,
        float step_val,
        int32_t priority = 0
    ) const noexcept {
        if (!vt_ || !vt_->register_menu_item) return GTA_SDK_ABI_MISMATCH;
        GtaMenuItemDesc desc{};
        desc.item_id_hash = fnv1a_64(item_id);
        desc.tab_id_hash = fnv1a_64(tab_id);
        desc.label_utf8 = reinterpret_cast<const uint8_t*>(label.data());
        desc.label_len = label.size();
        desc.kind = 2;
        desc.default_f32 = default_val;
        desc.min_f32 = min_val;
        desc.max_f32 = max_val;
        desc.step_f32 = step_val;
        desc.priority = priority;
        return vt_->register_menu_item(vt_->host_ctx, &desc);
    }

    std::optional<std::string> get_config(std::string_view key) const {
        if (!vt_ || !vt_->get_config_str) return std::nullopt;
        std::string buf(256, '\0');
        size_t written = 0;
        auto status = vt_->get_config_str(
            vt_->host_ctx,
            reinterpret_cast<const uint8_t*>(key.data()),
            key.size(),
            reinterpret_cast<uint8_t*>(buf.data()),
            buf.size(),
            &written
        );
        if (status == GTA_SDK_BUFFER_TOO_SMALL && written > buf.size()) {
            buf.resize(written);
            status = vt_->get_config_str(
                vt_->host_ctx,
                reinterpret_cast<const uint8_t*>(key.data()),
                key.size(),
                reinterpret_cast<uint8_t*>(buf.data()),
                buf.size(),
                &written
            );
        }
        if (status != GTA_SDK_OK) return std::nullopt;
        buf.resize(written);
        return buf;
    }

    // v0.8 additions
    int32_t set_scene_phase_warp(uint64_t scene_handle, uint8_t profile) const noexcept {
        if (!vt_ || vt_->abi_minor < 8 || !vt_->set_scene_phase_warp) {
            return static_cast<int32_t>(GTA_SDK_ABI_MISMATCH);
        }
        return vt_->set_scene_phase_warp(vt_->host_ctx, scene_handle, profile);
    }

    int32_t set_spring_bone_scale(uint64_t scene_handle, float scale) const noexcept {
        if (!vt_ || vt_->abi_minor < 8 || !vt_->set_spring_bone_scale) {
            return static_cast<int32_t>(GTA_SDK_ABI_MISMATCH);
        }
        return vt_->set_spring_bone_scale(vt_->host_ctx, scene_handle, scale);
    }

    int32_t set_garment_state(uint64_t actor_handle, uint8_t slot, uint8_t state) const noexcept {
        if (!vt_ || vt_->abi_minor < 8 || !vt_->set_garment_state) {
            return static_cast<int32_t>(GTA_SDK_ABI_MISMATCH);
        }
        return vt_->set_garment_state(vt_->host_ctx, actor_handle, slot, state);
    }

    std::optional<std::array<float, 6>> get_contact_telemetry(
        uint64_t scene_handle,
        uint64_t corridor_hash
    ) const noexcept {
        if (!vt_ || vt_->abi_minor < 8 || !vt_->get_contact_telemetry) return std::nullopt;
        std::array<float, 6> out{};
        if (vt_->get_contact_telemetry(vt_->host_ctx, scene_handle, corridor_hash, out.data()) ==
            static_cast<int32_t>(GTA_SDK_OK)) {
            return out;
        }
        return std::nullopt;
    }

    // v0.9 additions
    GtaSdkStatus register_mutable_hook(
        GtaHookKind kind,
        int32_t priority,
        GtaNativeMutableHookFn cb,
        void* user_ctx = nullptr
    ) const noexcept {
        if (!vt_ || vt_->abi_minor < 9 || !vt_->register_mutable_hook) return GTA_SDK_ABI_MISMATCH;
        return vt_->register_mutable_hook(vt_->host_ctx, kind, priority, cb, user_ctx);
    }

    GtaSdkStatus export_rpc(
        std::string_view fn_name,
        GtaNativeRpcFn cb,
        void* user_ctx = nullptr
    ) const noexcept {
        if (!vt_ || vt_->abi_minor < 9 || !vt_->export_rpc) return GTA_SDK_ABI_MISMATCH;
        return vt_->export_rpc(vt_->host_ctx, fnv1a_64(fn_name), cb, user_ctx);
    }

    std::optional<std::string> call_export(
        std::string_view plugin_id,
        std::string_view fn_name,
        std::string_view payload = {},
        GtaSdkStatus* out_status = nullptr
    ) const {
        return call_export_hash(fnv1a_64(plugin_id), fnv1a_64(fn_name), payload, out_status);
    }

    std::optional<std::string> call_export_hash(
        uint64_t plugin_hash,
        uint64_t fn_hash,
        std::string_view payload = {},
        GtaSdkStatus* out_status = nullptr
    ) const {
        if (!vt_ || vt_->abi_minor < 9 || !vt_->call_export) {
            if (out_status) *out_status = GTA_SDK_ABI_MISMATCH;
            return std::nullopt;
        }
        std::string buf(256, '\0');
        size_t written = 0;
        GtaSdkStatus status = vt_->call_export(
            vt_->host_ctx,
            plugin_hash,
            fn_hash,
            reinterpret_cast<const uint8_t*>(payload.data()),
            payload.size(),
            reinterpret_cast<uint8_t*>(buf.data()),
            buf.size(),
            &written
        );
        if (status == GTA_SDK_BUFFER_TOO_SMALL && written > buf.size()) {
            buf.resize(written);
            status = vt_->call_export(
                vt_->host_ctx,
                plugin_hash,
                fn_hash,
                reinterpret_cast<const uint8_t*>(payload.data()),
                payload.size(),
                reinterpret_cast<uint8_t*>(buf.data()),
                buf.size(),
                &written
            );
        }
        if (out_status) *out_status = status;
        if (status != GTA_SDK_OK) return std::nullopt;
        buf.resize(written);
        return buf;
    }

    bool has_export(std::string_view plugin_id, std::string_view fn_name) const noexcept {
        if (!vt_ || vt_->abi_minor < 9 || !vt_->has_export) return false;
        return vt_->has_export(vt_->host_ctx, fnv1a_64(plugin_id), fnv1a_64(fn_name)) == GTA_SDK_OK;
    }

    GtaSdkStatus play_clip(
        uint64_t actor_handle,
        std::string_view clip_ref,
        std::optional<bool> looping = std::nullopt,
        float rate = 1.0f,
        float blend_in_sec = 0.25f,
        float blend_out_sec = 0.25f,
        uint64_t bone_mask_hash = 0,
        std::optional<bool> additive = std::nullopt,
        float duration_sec = 0.0f
    ) const noexcept {
        if (!vt_ || vt_->abi_minor < 9 || !vt_->play_clip) return GTA_SDK_ABI_MISMATCH;
        uint32_t flags = 0;
        if (looping.has_value()) {
            flags |= GTA_PLAY_CLIP_FLAG_LOOP_SET;
            if (*looping) flags |= GTA_PLAY_CLIP_FLAG_LOOP_VAL;
        }
        if (additive.has_value()) {
            flags |= GTA_PLAY_CLIP_FLAG_ADDITIVE_SET;
            if (*additive) flags |= GTA_PLAY_CLIP_FLAG_ADDITIVE_VAL;
        }
        GtaPlayClipDesc desc{};
        desc.struct_size = static_cast<uint32_t>(sizeof(GtaPlayClipDesc));
        desc.flags = flags;
        desc.actor_handle = actor_handle;
        desc.clip_ref_utf8 = reinterpret_cast<const uint8_t*>(clip_ref.data());
        desc.clip_ref_len = clip_ref.size();
        desc.bone_mask_hash = bone_mask_hash;
        desc.rate = rate;
        desc.blend_in_sec = blend_in_sec;
        desc.blend_out_sec = blend_out_sec;
        desc.duration_sec = duration_sec;
        return vt_->play_clip(vt_->host_ctx, &desc);
    }

    GtaSdkStatus stop_clip(uint64_t actor_handle, float blend_out_sec = -1.0f) const noexcept {
        if (!vt_ || vt_->abi_minor < 9 || !vt_->stop_clip) return GTA_SDK_ABI_MISMATCH;
        return vt_->stop_clip(vt_->host_ctx, actor_handle, blend_out_sec);
    }

    bool is_playing_clip(uint64_t actor_handle, std::string_view clip_filter = {}) const noexcept {
        if (!vt_ || vt_->abi_minor < 9 || !vt_->is_playing_clip) return false;
        return vt_->is_playing_clip(
            vt_->host_ctx,
            actor_handle,
            reinterpret_cast<const uint8_t*>(clip_filter.data()),
            clip_filter.size()
        ) == GTA_SDK_OK;
    }

    uint64_t event_payload_hash() const noexcept {
        if (!vt_ || vt_->abi_minor < 9 || !vt_->get_event_payload_hash) return 0;
        return vt_->get_event_payload_hash(vt_->host_ctx);
    }

    // v0.10 additions
    GtaSdkStatus direct_touch_grab(
        uint64_t scene_handle,
        uint64_t actor_handle,
        std::string_view bone_name,
        const std::array<float, 3>& target_world,
        float stiffness_scale = 1.0f
    ) const noexcept {
        if (!vt_ || vt_->abi_minor < 10 || !vt_->direct_touch_grab) return GTA_SDK_ABI_MISMATCH;
        GtaDirectTouchGrabDesc desc{};
        desc.struct_size = static_cast<uint32_t>(sizeof(GtaDirectTouchGrabDesc));
        desc.scene_handle = scene_handle;
        desc.actor_handle = actor_handle;
        desc.bone_name_utf8 = reinterpret_cast<const uint8_t*>(bone_name.data());
        desc.bone_name_len = bone_name.size();
        desc.target_world[0] = target_world[0];
        desc.target_world[1] = target_world[1];
        desc.target_world[2] = target_world[2];
        desc.stiffness_scale = stiffness_scale;
        return vt_->direct_touch_grab(vt_->host_ctx, &desc);
    }

    GtaSdkStatus direct_touch_release(
        uint64_t scene_handle,
        uint64_t actor_handle,
        std::string_view bone_name
    ) const noexcept {
        if (!vt_ || vt_->abi_minor < 10 || !vt_->direct_touch_release) return GTA_SDK_ABI_MISMATCH;
        return vt_->direct_touch_release(
            vt_->host_ctx,
            scene_handle,
            actor_handle,
            reinterpret_cast<const uint8_t*>(bone_name.data()),
            bone_name.size()
        );
    }

    GtaSdkStatus direct_touch_impulse(
        uint64_t scene_handle,
        uint64_t actor_handle,
        std::string_view bone_name,
        const std::array<float, 3>& impulse_ns
    ) const noexcept {
        if (!vt_ || vt_->abi_minor < 10 || !vt_->direct_touch_impulse) return GTA_SDK_ABI_MISMATCH;
        GtaDirectTouchImpulseDesc desc{};
        desc.struct_size = static_cast<uint32_t>(sizeof(GtaDirectTouchImpulseDesc));
        desc.scene_handle = scene_handle;
        desc.actor_handle = actor_handle;
        desc.bone_name_utf8 = reinterpret_cast<const uint8_t*>(bone_name.data());
        desc.bone_name_len = bone_name.size();
        desc.impulse_ns[0] = impulse_ns[0];
        desc.impulse_ns[1] = impulse_ns[1];
        desc.impulse_ns[2] = impulse_ns[2];
        return vt_->direct_touch_impulse(vt_->host_ctx, &desc);
    }

    GtaSdkStatus upsert_xpbd_tether(
        uint64_t scene_handle,
        uint64_t tether_id,
        uint64_t actor_handle,
        std::string_view bone_name,
        const std::array<float, 3>& anchor_world,
        float max_length_m,
        float compliance = 0.0f,
        bool unilateral_slack = true,
        std::optional<uint32_t> visual_rope_slot = std::nullopt
    ) const noexcept {
        if (!vt_ || vt_->abi_minor < 10 || !vt_->upsert_xpbd_tether) return GTA_SDK_ABI_MISMATCH;
        uint32_t flags = 0;
        if (unilateral_slack) flags |= GTA_XPBD_TETHER_FLAG_UNILATERAL_SLACK;
        if (visual_rope_slot.has_value()) flags |= GTA_XPBD_TETHER_FLAG_HAS_ROPE_SLOT;
        GtaXpbdTetherDesc desc{};
        desc.struct_size = static_cast<uint32_t>(sizeof(GtaXpbdTetherDesc));
        desc.flags = flags;
        desc.scene_handle = scene_handle;
        desc.tether_id = tether_id;
        desc.actor_handle = actor_handle;
        desc.bone_name_utf8 = reinterpret_cast<const uint8_t*>(bone_name.data());
        desc.bone_name_len = bone_name.size();
        desc.anchor_world[0] = anchor_world[0];
        desc.anchor_world[1] = anchor_world[1];
        desc.anchor_world[2] = anchor_world[2];
        desc.max_length_m = max_length_m;
        desc.compliance = compliance;
        desc.visual_rope_slot = visual_rope_slot.value_or(0);
        return vt_->upsert_xpbd_tether(vt_->host_ctx, &desc);
    }

    GtaSdkStatus remove_xpbd_tether(uint64_t scene_handle, uint64_t tether_id) const noexcept {
        if (!vt_ || vt_->abi_minor < 10 || !vt_->remove_xpbd_tether) return GTA_SDK_ABI_MISMATCH;
        return vt_->remove_xpbd_tether(vt_->host_ctx, scene_handle, tether_id);
    }

    // v0.11 additions
    // True if the live backend supports `capability_id` (a GTA_CAPABILITY_* id) right now.
    // Ask from a hook: the answer follows the game's state, and nothing is supported in
    // plugin_init. A host older than v0.11 cannot answer, so this returns false there.
    bool supports(uint32_t capability_id) const noexcept {
        if (!vt_ || vt_->abi_minor < 11 || !vt_->query_capability) return false;
        return vt_->query_capability(vt_->host_ctx, capability_id) == GTA_SDK_OK;
    }

    // v0.12 additions
    GtaSdkStatus upsert_appearance_surface(const GtaAppearanceSurfaceDesc& desc) const noexcept {
        if (!vt_ || vt_->abi_minor < 12 || !vt_->upsert_appearance_surface) return GTA_SDK_ABI_MISMATCH;
        return vt_->upsert_appearance_surface(vt_->host_ctx, &desc);
    }

    GtaSdkStatus clear_appearance_surface(uint64_t actor_handle) const noexcept {
        if (!vt_ || vt_->abi_minor < 12 || !vt_->clear_appearance_surface) return GTA_SDK_ABI_MISMATCH;
        return vt_->clear_appearance_surface(vt_->host_ctx, actor_handle);
    }

    GtaSdkStatus register_micro_solve_hooks(const GtaMicroSolveHookDesc& desc) const noexcept {
        if (!vt_ || vt_->abi_minor < 12 || !vt_->register_micro_solve_hooks) return GTA_SDK_ABI_MISMATCH;
        return vt_->register_micro_solve_hooks(vt_->host_ctx, &desc);
    }

private:
    const GtaHostApiVTable* vt_;
};

} // namespace backlot
