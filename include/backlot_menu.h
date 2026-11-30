#ifndef BACKLOT_MENU_H
#define BACKLOT_MENU_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define BACKLOT_MENU_ABI_MAJOR 0u
#define BACKLOT_MENU_ABI_MINOR 2u

/* Fixed-width status codes returned by backlot_menu_* exports. */
#define BACKLOT_MENU_OK               0u
#define BACKLOT_MENU_ERR_INVALID_ARG  1u
#define BACKLOT_MENU_ERR_INVALID_UTF8 2u
#define BACKLOT_MENU_ERR_CAPACITY     3u
#define BACKLOT_MENU_ERR_INTERNAL     4u
#define BACKLOT_MENU_ERR_EMPTY        5u

/* Packed ABI version: (major << 16) | minor. */
uint32_t backlot_menu_api_version(void);

uint32_t backlot_menu_register_tab(
    uint64_t owner_id,
    uint64_t tab_id_hash,
    const uint8_t* title_utf8,
    size_t title_len,
    int32_t priority
);

uint32_t backlot_menu_register_toggle(
    uint64_t owner_id,
    uint64_t tab_id_hash,
    uint64_t item_id_hash,
    const uint8_t* label_utf8,
    size_t label_len,
    uint32_t default_val,
    int32_t priority
);

uint32_t backlot_menu_register_slider(
    uint64_t owner_id,
    uint64_t tab_id_hash,
    uint64_t item_id_hash,
    const uint8_t* label_utf8,
    size_t label_len,
    float default_val,
    float min_val,
    float max_val,
    float step_val,
    int32_t priority
);

uint32_t backlot_menu_register_action(
    uint64_t owner_id,
    uint64_t tab_id_hash,
    uint64_t item_id_hash,
    const uint8_t* label_utf8,
    size_t label_len,
    int32_t priority
);

uint32_t backlot_menu_clear_owner(uint64_t owner_id);

uint32_t backlot_menu_is_open(void);
void backlot_menu_set_open(uint32_t open);

size_t backlot_menu_tab_count(void);
size_t backlot_menu_item_count(void);

uint32_t backlot_menu_get_toggle(uint64_t item_id_hash, uint32_t* out_val);
uint32_t backlot_menu_get_slider(uint64_t item_id_hash, float* out_val);
uint32_t backlot_menu_get_choice(uint64_t item_id_hash, uint32_t* out_index);
uint32_t backlot_menu_set_toggle(uint64_t item_id_hash, uint32_t value);
uint32_t backlot_menu_set_slider(uint64_t item_id_hash, float value);
uint32_t backlot_menu_drain_action(
    uint64_t* out_tab_hash,
    uint64_t* out_item_hash,
    uint64_t* out_owner_id
);

/* --- Additive v0.2 Exports --- */
uint32_t backlot_menu_register_choice(
    uint64_t owner_id,
    uint64_t tab_id_hash,
    uint64_t item_id_hash,
    const uint8_t* label_utf8,
    size_t label_len,
    uint32_t default_index,
    const uint8_t* options_joined_utf8,
    size_t options_joined_len,
    uint8_t separator,
    int32_t priority
);

uint32_t backlot_menu_register_readonly(
    uint64_t owner_id,
    uint64_t tab_id_hash,
    uint64_t item_id_hash,
    const uint8_t* label_utf8,
    size_t label_len,
    const uint8_t* value_utf8,
    size_t value_len,
    int32_t priority
);

uint32_t backlot_menu_set_choice(uint64_t item_id_hash, uint32_t index);
uint32_t backlot_menu_set_readonly(
    uint64_t item_id_hash,
    const uint8_t* value_utf8,
    size_t value_len
);
uint32_t backlot_menu_activate_item(uint64_t item_id_hash);

#ifdef __cplusplus
}
#endif

#endif /* BACKLOT_MENU_H */
