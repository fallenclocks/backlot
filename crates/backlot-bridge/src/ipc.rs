use serde::{Deserialize, Serialize};

use crate::TickId;

pub const DEFAULT_STUDIO_IPC_PORT: u16 = 7879;
pub const MAX_IPC_LINE_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DumpKind {
    Natives,
    Skeleton,
    AnimDicts,
    Anchors,
    Databinding,
    Events,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveStructDiffEntry {
    pub offset: usize,
    pub size: u8,
    pub before_u64: u64,
    pub after_u64: u64,
    pub before_f32: Option<f32>,
    pub after_f32: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveSessionStatus {
    pub attached: bool,
    pub single_player_safe: bool,
    pub game_build: String,
    pub tick: TickId,
    pub active_scenes: usize,
    pub loaded_packs: usize,
    pub loaded_plugins: usize,
}

impl Default for LiveSessionStatus {
    fn default() -> Self {
        Self {
            attached: false,
            single_player_safe: true,
            game_build: "headless".into(),
            tick: 0,
            active_scenes: 0,
            loaded_packs: 0,
            loaded_plugins: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveActorSummary {
    pub handle_raw: u32,
    pub handle_gen: u32,
    pub pos: [f32; 3],
    pub bone_count: u16,
    pub in_combat: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LiveWorldSummary {
    pub tick: TickId,
    pub sim_time_sec: f64,
    pub actors: Vec<LiveActorSummary>,
    pub loaded_dict_count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LivePluginProfileEntry {
    pub plugin_id: String,
    pub plugin_id_hash: u64,
    pub call_count: u64,
    pub avg_us: f64,
    pub ema_us: f64,
    pub max_us: u64,
    pub error_count: u64,
    pub disabled_hooks: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveCorridorTelemetryEntry {
    pub scene_id: u64,
    pub corridor_id: String,
    pub depth_m: f32,
    pub normalized_depth: f32,
    pub radial_offset_m: [f32; 2],
    pub radial_strain: f32,
    pub axial_velocity_mps: f32,
    pub entry_contact: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveLeaseEntry {
    pub scene_id: u64,
    pub actor_raw: u32,
    pub actor_gen: u32,
    pub role: String,
    pub lease_state: String,
    pub current_node: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveLayerTraceEntry {
    pub actor_raw: u32,
    pub actor_gen: u32,
    pub pack_id: String,
    pub layer_id: String,
    pub slot: String,
    pub priority: u8,
    pub matched: bool,
    pub selected: bool,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LiveTelemetryPayload {
    pub tick: TickId,
    pub sim_time_sec: f64,
    pub corridors: Vec<LiveCorridorTelemetryEntry>,
    pub leases: Vec<LiveLeaseEntry>,
    pub layer_traces: Vec<LiveLayerTraceEntry>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LiveBootSelfTestSummary {
    pub passed: bool,
    pub total_checks: usize,
    pub failed_checks: usize,
    pub details: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum StudioIpcRequest {
    Ping,
    GetStatus,
    GetLiveSnapshot,
    GetProfilerStats,
    SetNudge {
        scene_id: String,
        dy_mm: f32,
        dz_mm: f32,
    },
    TriggerDump {
        kind: DumpKind,
    },
    GetLiveTelemetry,
    JumpToNode {
        scene_id: u64,
        node_id: String,
        match_mode: u8,
    },
    HotReloadPacks,
    SetGarmentState {
        actor_raw: u64,
        slot: u8,
        state: u8,
    },
    GetBootSelfTest,
    StructProbeCapture {
        label: String,
        base_addr: u64,
        len: usize,
    },
    StructProbeDiff {
        before_label: String,
        after_label: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StudioIpcResponse {
    Pong {
        version: u32,
    },
    Status(LiveSessionStatus),
    LiveSnapshot(LiveWorldSummary),
    ProfilerStats {
        entries: Vec<LivePluginProfileEntry>,
    },
    NudgeAck {
        scene_id: String,
        dy_mm: f32,
        dz_mm: f32,
    },
    DumpQueued {
        dump: DumpKind,
        output_path: String,
    },
    Error {
        message: String,
    },
    LiveTelemetry(LiveTelemetryPayload),
    ActionAck {
        ok: bool,
        message: String,
    },
    BootSelfTest(LiveBootSelfTestSummary),
    StructProbeDiffResult {
        diffs: Vec<LiveStructDiffEntry>,
    },
}

pub fn encode_ipc_line<T: Serialize>(msg: &T) -> Result<Vec<u8>, serde_json::Error> {
    let mut bytes = serde_json::to_vec(msg)?;
    bytes.push(b'\n');
    Ok(bytes)
}

pub fn decode_ipc_line<T: for<'de> Deserialize<'de>>(line: &str) -> Result<T, serde_json::Error> {
    serde_json::from_str(line.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipc_new_requests_and_responses_roundtrip_and_preserve_legacy_tags() {
        let legacy_req: StudioIpcRequest = decode_ipc_line(r#"{"op":"ping"}"#).unwrap();
        assert_eq!(legacy_req, StudioIpcRequest::Ping);

        let reqs = vec![
            StudioIpcRequest::GetLiveTelemetry,
            StudioIpcRequest::JumpToNode {
                scene_id: 7,
                node_id: "peak_a".into(),
                match_mode: 1,
            },
            StudioIpcRequest::HotReloadPacks,
            StudioIpcRequest::SetGarmentState {
                actor_raw: 42,
                slot: 3,
                state: 2,
            },
            StudioIpcRequest::GetBootSelfTest,
        ];
        for req in reqs {
            let line = String::from_utf8(encode_ipc_line(&req).unwrap()).unwrap();
            let decoded: StudioIpcRequest = decode_ipc_line(&line).unwrap();
            assert_eq!(decoded, req);
        }

        let resps = vec![
            StudioIpcResponse::LiveTelemetry(LiveTelemetryPayload {
                tick: 120,
                sim_time_sec: 2.0,
                corridors: vec![LiveCorridorTelemetryEntry {
                    scene_id: 7,
                    corridor_id: "main".into(),
                    depth_m: 0.08,
                    normalized_depth: 0.65,
                    radial_offset_m: [0.002, -0.001],
                    radial_strain: 0.12,
                    axial_velocity_mps: 0.35,
                    entry_contact: true,
                }],
                leases: vec![LiveLeaseEntry {
                    scene_id: 7,
                    actor_raw: 1,
                    actor_gen: 1,
                    role: "lead".into(),
                    lease_state: "Active".into(),
                    current_node: "peak_a".into(),
                }],
                layer_traces: vec![LiveLayerTraceEntry {
                    actor_raw: 1,
                    actor_gen: 1,
                    pack_id: "pack_a".into(),
                    layer_id: "breath".into(),
                    slot: "upper_body".into(),
                    priority: 5,
                    matched: true,
                    selected: true,
                    reason: "matched".into(),
                }],
            }),
            StudioIpcResponse::ActionAck {
                ok: true,
                message: "reloaded".into(),
            },
            StudioIpcResponse::BootSelfTest(LiveBootSelfTestSummary {
                passed: true,
                total_checks: 4,
                failed_checks: 0,
                details: vec!["ok".into()],
            }),
        ];
        for resp in resps {
            let line = String::from_utf8(encode_ipc_line(&resp).unwrap()).unwrap();
            let decoded: StudioIpcResponse = decode_ipc_line(&line).unwrap();
            assert_eq!(decoded, resp);
        }
    }
}
