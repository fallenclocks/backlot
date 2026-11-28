// Starter C++17 plugin targeting `include/plugin_sdk.h`.
// Build on Windows (MSVC): cl /LD /std:c++17 /I../../include plugin.cpp

#include "plugin_sdk.h"
#include <cstring>

static const char* kPluginName = "acme.sample-cpp-plugin";
static GtaHostApiVTable g_host{};
static bool g_has_host = false;

static uint64_t fnv1a_64(const char* s) {
    uint64_t h = 0xcbf29ce484222325ULL;
    for (size_t i = 0; s[i] != '\0'; ++i) {
        h ^= static_cast<uint8_t>(s[i]);
        h *= 0x00000100000001b3ULL;
    }
    return h;
}

static uint64_t host_intern(const char* s) {
    return g_host.intern_str(
        g_host.host_ctx,
        reinterpret_cast<const uint8_t*>(s),
        std::strlen(s)
    );
}

extern "C" {

GTA_PLUGIN_EXPORT uint32_t plugin_query_info(GtaPluginInfo* out_info, size_t out_size) {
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
}

GTA_PLUGIN_EXPORT uint32_t plugin_init(const GtaHostApiVTable* host) {
    if (!host) {
        return GTA_SDK_INVALID_HANDLE;
    }
    if (host->abi_major != GTA_SCENE_ABI_MAJOR ||
        host->struct_size < sizeof(GtaHostApiVTable)) {
        return GTA_SDK_ABI_MISMATCH;
    }
    g_host = *host;
    g_has_host = true;

    const uint64_t meter_key = host_intern("needs:composure");

    const char* prompt_label = "Friendly Greeting";
    const char* prompt_hint = "E";
    GtaPromptDesc prompt{};
    prompt.id_hash = host_intern("acme.cpp.prompt.greet");
    prompt.scene_hash = host_intern("scene:greeting");
    prompt.label_utf8 = reinterpret_cast<const uint8_t*>(prompt_label);
    prompt.label_len = std::strlen(prompt_label);
    prompt.input_hint_utf8 = reinterpret_cast<const uint8_t*>(prompt_hint);
    prompt.input_hint_len = std::strlen(prompt_hint);
    prompt.priority = 10;
    prompt._pad = 0;
    if (g_host.register_prompt(g_host.host_ctx, &prompt) != GTA_SDK_OK) {
        return GTA_SDK_INTERNAL_ERROR;
    }

    const char* radial_label = "Wave Hello";
    GtaRadialEntryDesc radial{};
    radial.id_hash = host_intern("acme.cpp.radial.wave");
    radial.category_hash = host_intern("social");
    radial.action_hash = host_intern("action:wave");
    radial.label_utf8 = reinterpret_cast<const uint8_t*>(radial_label);
    radial.label_len = std::strlen(radial_label);
    radial.priority = 10;
    radial._pad = 0;
    if (g_host.register_radial_entry(g_host.host_ctx, &radial) != GTA_SDK_OK) {
        return GTA_SDK_INTERNAL_ERROR;
    }

    const char* meter_label = "Composure";
    GtaHudMeterDesc meter{};
    meter.id_hash = host_intern("acme.cpp.meter.composure");
    meter.meter_key_hash = meter_key;
    meter.label_utf8 = reinterpret_cast<const uint8_t*>(meter_label);
    meter.label_len = std::strlen(meter_label);
    meter.value_norm = 0.85f;
    meter.visible = 1;
    if (g_host.set_hud_meter(g_host.host_ctx, &meter) != GTA_SDK_OK) {
        return GTA_SDK_INTERNAL_ERROR;
    }

    return GTA_SDK_OK;
}

} // extern "C"
