// Starter C++17 plugin targeting `include/backlot_sdk.hpp` + `include/plugin_sdk.h` (C-ABI v0.12).
// Build on Windows (MSVC): cl /LD /std:c++17 /I../../include plugin.cpp

#include "backlot_sdk.hpp"
#include <cstring>

static const char* kPluginName = "acme.sample-cpp-plugin";

static uint64_t fnv1a_64(const char* s) {
    uint64_t h = 0xcbf29ce484222325ULL;
    for (size_t i = 0; s[i] != '\0'; ++i) {
        h ^= static_cast<uint8_t>(s[i]);
        h *= 0x00000100000001b3ULL;
    }
    return h;
}

static uint64_t host_intern(const GtaHostApiVTable* host, const char* s) {
    return host->intern_str(
        host->host_ctx,
        reinterpret_cast<const uint8_t*>(s),
        std::strlen(s)
    );
}

static uint32_t on_prompt_selected(void* /*user_ctx*/, const GtaHookEvent* event) {
    if (!event) {
        return GTA_HOOK_PASS_THROUGH;
    }
    return GTA_HOOK_PASS_THROUGH;
}

extern "C" {

GTA_PLUGIN_EXPORT uint32_t plugin_query_info(GtaPluginInfo* out_info, size_t out_size) {
    try {
        if (!out_info) {
            return GTA_SDK_INVALID_HANDLE;
        }
        if (out_size < sizeof(GtaPluginInfo)) {
            return GTA_SDK_BUFFER_TOO_SMALL;
        }
        GtaPluginInfo info{};
        info.abi_major = GTA_SCENE_ABI_MAJOR;
        info.abi_minor = GTA_SCENE_ABI_MINOR;
        info.struct_size = static_cast<uint32_t>(sizeof(GtaPluginInfo));
        info.plugin_id_hash = fnv1a_64(kPluginName);
        info.name_utf8 = reinterpret_cast<const uint8_t*>(kPluginName);
        info.name_len = std::strlen(kPluginName);
        *out_info = info;
        return GTA_SDK_OK;
    } catch (...) {
        return GTA_SDK_INTERNAL_ERROR;
    }
}

GTA_PLUGIN_EXPORT uint32_t plugin_init(const GtaHostApiVTable* host) {
    try {
        if (!host) {
            return GTA_SDK_INVALID_HANDLE;
        }
        if (host->abi_major != GTA_SCENE_ABI_MAJOR ||
            host->struct_size < sizeof(GtaHostApiVTable)) {
            return GTA_SDK_ABI_MISMATCH;
        }

        const uint64_t meter_key = host_intern(host, "needs:composure");

        const char* prompt_label = "Friendly Greeting";
        const char* prompt_hint = "E";
        GtaPromptDesc prompt{};
        prompt.id_hash = host_intern(host, "acme.cpp.prompt.greet");
        prompt.scene_hash = host_intern(host, "scene:greeting");
        prompt.label_utf8 = reinterpret_cast<const uint8_t*>(prompt_label);
        prompt.label_len = std::strlen(prompt_label);
        prompt.input_hint_utf8 = reinterpret_cast<const uint8_t*>(prompt_hint);
        prompt.input_hint_len = std::strlen(prompt_hint);
        prompt.priority = 10;
        prompt._pad = 0;
        if (host->register_prompt(host->host_ctx, &prompt) != GTA_SDK_OK) {
            return GTA_SDK_INTERNAL_ERROR;
        }

        const char* radial_label = "Wave Hello";
        GtaRadialEntryDesc radial{};
        radial.id_hash = host_intern(host, "acme.cpp.radial.wave");
        radial.category_hash = host_intern(host, "social");
        radial.action_hash = host_intern(host, "action:wave");
        radial.label_utf8 = reinterpret_cast<const uint8_t*>(radial_label);
        radial.label_len = std::strlen(radial_label);
        radial.priority = 10;
        radial._pad = 0;
        if (host->register_radial_entry(host->host_ctx, &radial) != GTA_SDK_OK) {
            return GTA_SDK_INTERNAL_ERROR;
        }

        const char* meter_label = "Composure";
        GtaHudMeterDesc meter{};
        meter.id_hash = host_intern(host, "acme.cpp.meter.composure");
        meter.meter_key_hash = meter_key;
        meter.label_utf8 = reinterpret_cast<const uint8_t*>(meter_label);
        meter.label_len = std::strlen(meter_label);
        meter.value_norm = 0.85f;
        meter.visible = 1;
        if (host->set_hud_meter(host->host_ctx, &meter) != GTA_SDK_OK) {
            return GTA_SDK_INTERNAL_ERROR;
        }

        const char* tab_title = "Sample C++ Plugin";
        GtaMenuTabDesc tab{};
        tab.tab_id_hash = host_intern(host, "acme.cpp.tab");
        tab.title_utf8 = reinterpret_cast<const uint8_t*>(tab_title);
        tab.title_len = std::strlen(tab_title);
        tab.priority = 10;
        tab._pad = 0;
        if (host->register_menu_tab(host->host_ctx, &tab) != GTA_SDK_OK) {
            return GTA_SDK_INTERNAL_ERROR;
        }

        const char* item_label = "Enable Greeting";
        GtaMenuItemDesc item{};
        item.item_id_hash = host_intern(host, "acme.cpp.item.enable");
        item.tab_id_hash = tab.tab_id_hash;
        item.label_utf8 = reinterpret_cast<const uint8_t*>(item_label);
        item.label_len = std::strlen(item_label);
        item.kind = 1;
        item.default_bool = 1;
        item.priority = 10;
        if (host->register_menu_item(host->host_ctx, &item) != GTA_SDK_OK) {
            return GTA_SDK_INTERNAL_ERROR;
        }

        if (host->register_hook(
                host->host_ctx,
                GTA_HOOK_ON_PROMPT_SELECTED,
                10,
                on_prompt_selected,
                nullptr) != GTA_SDK_OK) {
            return GTA_SDK_INTERNAL_ERROR;
        }

        return GTA_SDK_OK;
    } catch (...) {
        return GTA_SDK_INTERNAL_ERROR;
    }
}

GTA_PLUGIN_EXPORT void plugin_shutdown(void) {
    // Clean up any plugin-owned native state prior to unload.
}

} // extern "C"
