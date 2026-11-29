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
#[serde(tag = "op", rename_all = "snake_case")]
pub enum StudioIpcRequest {
    Ping,
    GetStatus,
    GetLiveSnapshot,
    SetNudge {
        scene_id: String,
        dy_mm: f32,
        dz_mm: f32,
    },
    TriggerDump {
        kind: DumpKind,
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
}

pub fn encode_ipc_line<T: Serialize>(msg: &T) -> Result<Vec<u8>, serde_json::Error> {
    let mut bytes = serde_json::to_vec(msg)?;
    bytes.push(b'\n');
    Ok(bytes)
}

pub fn decode_ipc_line<T: for<'de> Deserialize<'de>>(line: &str) -> Result<T, serde_json::Error> {
    serde_json::from_str(line.trim())
}
