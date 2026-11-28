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
    const char* key = "needs:composure";
    (void)g_host.intern_str(
        g_host.host_ctx,
        reinterpret_cast<const uint8_t*>(key),
        std::strlen(key)
    );
    return GTA_SDK_OK;
}

} // extern "C"
