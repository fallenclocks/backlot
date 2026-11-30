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
    template <typename T>
    const T* query_interface(uint64_t iface_id, uint32_t min_ver = 1) const noexcept {
        if (!vt_ || vt_->abi_minor < 9 || !vt_->query_interface) return nullptr;
        const void* ptr = nullptr;
        if (vt_->query_interface(vt_->host_ctx, iface_id, min_ver, &ptr) == GTA_SDK_OK) {
            return static_cast<const T*>(ptr);
        }
        return nullptr;
    }

    std::optional<GtaContactTelemetryV1> get_contact_telemetry_v1(
        uint64_t scene_handle,
        uint64_t corridor_hash
    ) const noexcept {
        if (!vt_ || vt_->abi_minor < 9 || !vt_->get_contact_telemetry_v1) return std::nullopt;
        GtaContactTelemetryV1 out{};
        out.struct_size = static_cast<uint32_t>(sizeof(GtaContactTelemetryV1));
        if (vt_->get_contact_telemetry_v1(vt_->host_ctx, scene_handle, corridor_hash, &out) ==
            GTA_SDK_OK) {
            return out;
        }
        return std::nullopt;
    }

    std::optional<GtaHookPayloadView> get_hook_payload() const noexcept {
        if (!vt_ || vt_->abi_minor < 9 || !vt_->get_hook_payload) return std::nullopt;
        GtaHookPayloadView out{};
        out.struct_size = static_cast<uint32_t>(sizeof(GtaHookPayloadView));
        if (vt_->get_hook_payload(vt_->host_ctx, &out) == GTA_SDK_OK) {
            return out;
        }
        return std::nullopt;
    }

private:
    const GtaHostApiVTable* vt_;
};

} // namespace backlot
