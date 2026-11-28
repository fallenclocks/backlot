#include "backlot_menu.h"

#include <cstdint>
#include <cstring>

namespace {

constexpr uint64_t kSampleOwnerId = 0x53414D504C450001ULL;
constexpr uint64_t kSampleTabId   = 0x53414D504C451001ULL;
constexpr uint64_t kToggleItemId  = 0x53414D504C452001ULL;
constexpr uint64_t kSliderItemId  = 0x53414D504C452002ULL;

} // namespace

extern "C" uint32_t sample_menu_mod_init() {
    if (backlot_menu_api_version() == 0) {
        return BACKLOT_MENU_ERR_INTERNAL;
    }

    const char* tab_title = "Sample Menu Mod";
    uint32_t rc = backlot_menu_register_tab(
        kSampleOwnerId,
        kSampleTabId,
        reinterpret_cast<const uint8_t*>(tab_title),
        std::strlen(tab_title),
        10
    );
    if (rc != BACKLOT_MENU_OK) {
        return rc;
    }

    const char* toggle_label = "Enable Sample Overlay";
    rc = backlot_menu_register_toggle(
        kSampleOwnerId,
        kSampleTabId,
        kToggleItemId,
        reinterpret_cast<const uint8_t*>(toggle_label),
        std::strlen(toggle_label),
        1u,
        20
    );
    if (rc != BACKLOT_MENU_OK) {
        return rc;
    }

    const char* slider_label = "Overlay Opacity";
    return backlot_menu_register_slider(
        kSampleOwnerId,
        kSampleTabId,
        kSliderItemId,
        reinterpret_cast<const uint8_t*>(slider_label),
        std::strlen(slider_label),
        0.75f,
        0.0f,
        1.0f,
        0.05f,
        10
    );
}

extern "C" void sample_menu_mod_shutdown() {
    (void)backlot_menu_clear_owner(kSampleOwnerId);
}
