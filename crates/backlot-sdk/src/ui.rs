pub use backlot_menu::ui_surface::{
    HudMeterEntry, InteractionPrompt, PromptMode, RadialMenuEntry, UiRegistry, UiSurfaceStatus,
    MAX_HUD_METERS, MAX_PROMPTS, MAX_RADIAL_ENTRIES, MAX_UI_LABEL_LEN,
};

use crate::abi::SdkStatus;

pub(crate) fn surface_to_sdk_status(status: UiSurfaceStatus) -> SdkStatus {
    match status {
        UiSurfaceStatus::Ok => SdkStatus::Ok,
        UiSurfaceStatus::InvalidHandle => SdkStatus::InvalidHandle,
        UiSurfaceStatus::BufferTooSmall => SdkStatus::BufferTooSmall,
        UiSurfaceStatus::BudgetExceeded => SdkStatus::BudgetExceeded,
    }
}
