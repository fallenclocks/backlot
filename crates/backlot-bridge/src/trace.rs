use std::io::{BufRead, Write};

use serde::{Deserialize, Serialize};

use crate::{
    command_queue::StampedCommand,
    types::{AnimDictHash, TickId},
};

/// Single-tick deterministic trace record written as one JSON line (`.trace.jsonl`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TraceFrame {
    pub tick: TickId,
    pub sim_time_sec: f64,
    pub snapshot_hash: u64,
    pub dropped_stale_handles: u32,
    pub loaded_dicts: Vec<AnimDictHash>,
    pub commands: Vec<StampedCommand>,
}

/// Records deterministic simulation ticks and serializes them to JSON Lines.
#[derive(Debug, Default)]
pub struct TraceRecorder {
    frames: Vec<TraceFrame>,
}

impl TraceRecorder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, frame: TraceFrame) {
        self.frames.push(frame);
    }

    pub fn frames(&self) -> &[TraceFrame] {
        &self.frames
    }

    pub fn write_jsonl<W: Write>(&self, mut writer: W) -> std::io::Result<()> {
        for frame in &self.frames {
            serde_json::to_writer(&mut writer, frame)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
            writer.write_all(b"\n")?;
        }
        Ok(())
    }

    pub fn read_jsonl<R: BufRead>(reader: R) -> std::io::Result<Vec<TraceFrame>> {
        let mut frames = Vec::new();
        for line in reader.lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            let frame: TraceFrame = serde_json::from_str(&line)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
            frames.push(frame);
        }
        Ok(frames)
    }
}

/// Describes an exact tick and field where two deterministic traces diverged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceDivergence {
    pub tick: TickId,
    pub field: String,
    pub baseline: String,
    pub candidate: String,
}

/// Compare two deterministic traces frame-by-frame for regression testing.
pub fn diff_traces(baseline: &[TraceFrame], candidate: &[TraceFrame]) -> Vec<TraceDivergence> {
    let mut diffs = Vec::new();
    let min_len = baseline.len().min(candidate.len());

    for i in 0..min_len {
        let a = &baseline[i];
        let b = &candidate[i];

        if a.tick != b.tick {
            diffs.push(TraceDivergence {
                tick: a.tick,
                field: "tick".into(),
                baseline: a.tick.to_string(),
                candidate: b.tick.to_string(),
            });
            continue;
        }
        if a.snapshot_hash != b.snapshot_hash {
            diffs.push(TraceDivergence {
                tick: a.tick,
                field: "snapshot_hash".into(),
                baseline: format!("0x{:016x}", a.snapshot_hash),
                candidate: format!("0x{:016x}", b.snapshot_hash),
            });
        }
        if a.dropped_stale_handles != b.dropped_stale_handles {
            diffs.push(TraceDivergence {
                tick: a.tick,
                field: "dropped_stale_handles".into(),
                baseline: a.dropped_stale_handles.to_string(),
                candidate: b.dropped_stale_handles.to_string(),
            });
        }
        if a.loaded_dicts != b.loaded_dicts {
            diffs.push(TraceDivergence {
                tick: a.tick,
                field: "loaded_dicts".into(),
                baseline: format!("{:?}", a.loaded_dicts),
                candidate: format!("{:?}", b.loaded_dicts),
            });
        }
        if a.commands != b.commands {
            diffs.push(TraceDivergence {
                tick: a.tick,
                field: "commands".into(),
                baseline: format!("{} cmds", a.commands.len()),
                candidate: format!("{} cmds", b.commands.len()),
            });
        }
    }

    if baseline.len() != candidate.len() {
        diffs.push(TraceDivergence {
            tick: min_len as TickId,
            field: "frame_count".into(),
            baseline: baseline.len().to_string(),
            candidate: candidate.len().to_string(),
        });
    }

    diffs
}
