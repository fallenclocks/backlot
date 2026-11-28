use std::{
    collections::BTreeMap,
    panic::{catch_unwind, AssertUnwindSafe},
};

use backlot_bridge::SceneInstanceId;

use crate::abi::{ActorQuerySnapshot, HookEvent, HookKind, HookResult, SdkStatus};

/// Maximum number of actor handles permitted in a single `TriggerSceneMulti` request.
pub const MAX_TRIGGER_SCENE_ACTORS: usize = 32;

/// Mutations requested by plugins during hook callbacks are staged here and drained
/// after the hook chain finishes, preventing re-entrancy hazards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeferredPluginAction {
    AbortScene {
        scene_id: SceneInstanceId,
    },
    TriggerScene {
        scene_hash: u64,
        actor_handle: u64,
    },
    TriggerSceneMulti {
        scene_hash: u64,
        actor_handles: Vec<u64>,
        anchor_hash: u64,
    },
}

/// Read-only world, actor, custom-meter, and config snapshot exposed to hooks during dispatch.
#[derive(Debug, Clone, Default)]
pub struct HookQueryState {
    pub world_tick: u64,
    pub actors: BTreeMap<u64, ActorQuerySnapshot>,
    pub custom_meters: BTreeMap<(u64, u64), f32>,
    pub config: BTreeMap<String, String>,
}

/// Host staging buffer passed to hooks during dispatch.
#[derive(Debug, Default)]
pub struct HookDispatchContext {
    deferred: Vec<DeferredPluginAction>,
    valid_scenes: Vec<SceneInstanceId>,
    pub query: HookQueryState,
}

impl HookDispatchContext {
    pub fn new(valid_scenes: Vec<SceneInstanceId>) -> Self {
        Self {
            deferred: Vec::new(),
            valid_scenes,
            query: HookQueryState::default(),
        }
    }

    pub fn with_query_state(valid_scenes: Vec<SceneInstanceId>, query: HookQueryState) -> Self {
        Self {
            deferred: Vec::new(),
            valid_scenes,
            query,
        }
    }

    pub fn queue_abort_scene(&mut self, scene_id: SceneInstanceId) -> SdkStatus {
        if !self.valid_scenes.contains(&scene_id) {
            return SdkStatus::InvalidHandle;
        }
        self.deferred
            .push(DeferredPluginAction::AbortScene { scene_id });
        SdkStatus::Ok
    }

    pub fn queue_trigger_scene(&mut self, scene_hash: u64, actor_handle: u64) -> SdkStatus {
        if scene_hash == 0 || actor_handle == 0 {
            return SdkStatus::InvalidHandle;
        }
        self.deferred.push(DeferredPluginAction::TriggerScene {
            scene_hash,
            actor_handle,
        });
        SdkStatus::Ok
    }

    pub fn queue_trigger_scene_multi(
        &mut self,
        scene_hash: u64,
        actor_handles: Vec<u64>,
        anchor_hash: u64,
    ) -> SdkStatus {
        if scene_hash == 0 || actor_handles.is_empty() || actor_handles.contains(&0) {
            return SdkStatus::InvalidHandle;
        }
        if actor_handles.len() > MAX_TRIGGER_SCENE_ACTORS {
            return SdkStatus::BudgetExceeded;
        }
        self.deferred.push(DeferredPluginAction::TriggerSceneMulti {
            scene_hash,
            actor_handles,
            anchor_hash,
        });
        SdkStatus::Ok
    }

    pub fn query_actor(&self, actor_handle: u64) -> Option<ActorQuerySnapshot> {
        self.query.actors.get(&actor_handle).copied()
    }

    pub fn get_custom_meter(&self, actor_handle: u64, meter_key_hash: u64) -> Option<f32> {
        self.query
            .custom_meters
            .get(&(actor_handle, meter_key_hash))
            .copied()
    }

    pub fn get_config(&self, key: &str) -> Option<&str> {
        self.query.config.get(key).map(String::as_str)
    }

    pub fn drain_actions(&mut self) -> Vec<DeferredPluginAction> {
        std::mem::take(&mut self.deferred)
    }
}

pub type HookCallback =
    Box<dyn FnMut(&HookEvent, &mut HookDispatchContext) -> Result<HookResult, SdkStatus> + Send>;

struct RegisteredHook {
    plugin_id: String,
    plugin_id_hash: u64,
    priority: i32,
    consecutive_errors: u32,
    disabled: bool,
    callback: HookCallback,
}

impl std::fmt::Debug for RegisteredHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RegisteredHook")
            .field("plugin_id", &self.plugin_id)
            .field("priority", &self.priority)
            .field("consecutive_errors", &self.consecutive_errors)
            .field("disabled", &self.disabled)
            .finish()
    }
}

/// Priority-ordered hook dispatcher with deterministic tie-breaking, panic isolation,
/// re-entrancy protection, and automatic per-plugin circuit breaking.
#[derive(Debug)]
pub struct HookDispatcher {
    chains: BTreeMap<HookKind, Vec<RegisteredHook>>,
    max_consecutive_errors: u32,
    in_dispatch: bool,
}

impl Default for HookDispatcher {
    fn default() -> Self {
        Self::new(3)
    }
}

impl HookDispatcher {
    pub fn new(max_consecutive_errors: u32) -> Self {
        Self {
            chains: BTreeMap::new(),
            max_consecutive_errors: max_consecutive_errors.max(1),
            in_dispatch: false,
        }
    }

    pub fn register(
        &mut self,
        kind: HookKind,
        plugin_id: impl Into<String>,
        plugin_id_hash: u64,
        priority: i32,
        callback: HookCallback,
    ) {
        let chain = self.chains.entry(kind).or_default();
        chain.push(RegisteredHook {
            plugin_id: plugin_id.into(),
            plugin_id_hash,
            priority,
            consecutive_errors: 0,
            disabled: false,
            callback,
        });
        // Higher priority runs first; deterministic tie-breaker by ascending plugin_id_hash.
        chain.sort_by(|a, b| {
            b.priority
                .cmp(&a.priority)
                .then_with(|| a.plugin_id_hash.cmp(&b.plugin_id_hash))
        });
    }

    /// Remove all hooks registered by `plugin_id_hash` across every hook chain.
    pub fn unregister_plugin(&mut self, plugin_id_hash: u64) {
        for chain in self.chains.values_mut() {
            chain.retain(|h| h.plugin_id_hash != plugin_id_hash);
        }
    }

    pub fn is_plugin_disabled(&self, kind: HookKind, plugin_id: &str) -> bool {
        self.chains
            .get(&kind)
            .and_then(|c| c.iter().find(|h| h.plugin_id == plugin_id))
            .is_some_and(|h| h.disabled)
    }

    /// Dispatch `event` through the priority chain, stopping immediately on `HookResult::Handled`.
    /// Catches panics and trips the circuit breaker after `max_consecutive_errors`.
    pub fn dispatch(
        &mut self,
        event: &HookEvent,
        ctx: &mut HookDispatchContext,
    ) -> Result<HookResult, SdkStatus> {
        if self.in_dispatch {
            return Err(SdkStatus::ReentrancyDenied);
        }
        let Some(kind) = event.hook_kind() else {
            return Err(SdkStatus::InvalidHandle);
        };
        self.in_dispatch = true;

        let mut final_result = HookResult::PassThrough;
        if let Some(chain) = self.chains.get_mut(&kind) {
            for hook in chain.iter_mut() {
                if hook.disabled {
                    continue;
                }
                let call_res = catch_unwind(AssertUnwindSafe(|| (hook.callback)(event, ctx)));
                match call_res {
                    Ok(Ok(HookResult::Handled)) => {
                        hook.consecutive_errors = 0;
                        final_result = HookResult::Handled;
                        break;
                    }
                    Ok(Ok(HookResult::PassThrough)) => {
                        hook.consecutive_errors = 0;
                    }
                    Ok(Err(_)) | Err(_) => {
                        hook.consecutive_errors += 1;
                        if hook.consecutive_errors >= self.max_consecutive_errors {
                            hook.disabled = true;
                        }
                    }
                }
            }
        }

        self.in_dispatch = false;
        Ok(final_result)
    }
}
