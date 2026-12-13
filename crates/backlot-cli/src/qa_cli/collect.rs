//! Off-fiber consumer for one finite #50 window. Never query a second,
//! unsynchronized source to repair a missing attempt.
mod report;
#[cfg(test)]
mod tests;

use super::{evaluate_live_report_file, strict, DiagnosticReport, QaOptions};
use backlot_bridge::{
    pose_capture::*, LiveSessionStatus, StudioIpcRequest as Request, StudioIpcResponse as Response,
    DEFAULT_STUDIO_IPC_PORT,
};
use clap::Parser;
use std::{
    fs::{self, File},
    io::Write,
    path::PathBuf,
    time::{Duration, Instant},
};

#[derive(Parser)]
#[command(disable_version_flag = true)]
struct Options {
    plan: PathBuf,
    #[arg(long)]
    game_build: String,
    #[arg(long)]
    out: PathBuf,
    #[arg(long, default_value_t = DEFAULT_STUDIO_IPC_PORT, value_parser = clap::value_parser!(u16).range(1..))]
    port: u16,
    #[arg(long, default_value_t = 30_000, value_parser = clap::value_parser!(u64).range(1..=300_000))]
    timeout_ms: u64,
    #[arg(long, value_parser = ["human", "json"])]
    format: Option<String>,
}

type Reply = Result<Response, String>;

fn status(send: &mut impl FnMut(Request) -> Reply) -> Result<LiveSessionStatus, String> {
    match send(Request::GetStatus)? {
        Response::Status(s) if s.attached && s.single_player_safe => Ok(s),
        _ => Err("expected a confirmed single-player session".into()),
    }
}

fn same_session(a: &LiveSessionStatus, b: &LiveSessionStatus) -> bool {
    a.game_build == b.game_build
        && a.core_generation == b.core_generation
        && a.core_loaded_unix_ms == b.core_loaded_unix_ms
        && b.tick >= a.tick
}

fn validate_plan(p: &PoseCapturePlan) -> Result<(), String> {
    p.validate()?;
    if p.scenario != strict::SCENE
        || p.node_id != "tonic_feed_loop"
        || p.source_socket != "tonic_vial_tip"
        || p.target_socket != "mouth_entry"
        || p.prop_model != "p_bottlemedicine01x"
        || p.contact_index != 0
    {
        return Err("expected the tonic-care feed contact and bottle".into());
    }
    // The producer counts evictions as drops even if a client already read them.
    if !(strict::MIN_CONTACTS + 2..=512).contains(&(p.max_ticks as usize)) {
        return Err("choose 13 to 512 ticks covering approach, contact and release".into());
    }
    Ok(())
}

/// Store attempts once, in arrival order. The last page holds the final
/// counters and the first verified geometry and binding identities.
struct Recording {
    id: u64,
    plan: PoseCapturePlan,
    status: LiveSessionStatus,
    attempts: Vec<PoseAttempt>,
    page: Option<Box<PoseCapturePage>>,
}

impl Recording {
    fn cursor(&self) -> u64 {
        self.page.as_ref().map_or(0, |p| p.next_cursor)
    }

    fn push(&mut self, mut page: Box<PoseCapturePage>) -> Result<bool, String> {
        if page.capture_id != self.id || page.plan != self.plan {
            return Err("capture identity or plan changed".into());
        }
        if let Some(prev) = &self.page {
            if (!prev.boxes.is_empty() && prev.boxes != page.boxes)
                || (prev.rig_bindings.is_some() && prev.rig_bindings != page.rig_bindings)
                || page.latest_seq < prev.latest_seq
                || page.failed < prev.failed
                || page.stale < prev.stale
                || page.dropped < prev.dropped
                || page.gaps < prev.gaps
                || (prev.stopped.is_some()
                    && (prev.stopped != page.stopped || prev.latest_seq != page.latest_seq))
            {
                return Err("capture geometry, rig or window state changed".into());
            }
        }
        let cursor = self.cursor();
        let last = page.attempts.last().map(|a| a.trace_seq);
        if page.latest_seq > u64::from(self.plan.max_ticks)
            || page.next_cursor < cursor
            || page.next_cursor > page.latest_seq
            || last.is_some_and(|s| s != page.next_cursor || s <= cursor)
            || (last.is_none() && page.next_cursor != page.latest_seq)
            || self.attempts.len() + page.attempts.len() > self.plan.max_ticks as usize
        {
            return Err("invalid pose capture cursor or page length".into());
        }
        let done = page.stopped.is_some() && page.next_cursor == page.latest_seq;
        self.attempts.append(&mut page.attempts);
        self.page = Some(page);
        Ok(done)
    }

    // The entire permitted window fits in the producer's 512-slot history.
    // Reading a page takes the same lock the fiber only tries once. Batch
    // reads while recording, then drain a stopped window without sleeping.
    // 16 ms/tick is only a pacing hint. Never infer completion from time.
    fn read_delay(&self, budget: Duration) -> Duration {
        let Some(page) = &self.page else {
            return Duration::ZERO;
        };
        if page.stopped.is_some() {
            return Duration::ZERO;
        }
        let left = u64::from(self.plan.max_ticks).saturating_sub(page.latest_seq);
        Duration::from_millis((left * 16).clamp(16, 1_000)).min(budget / 2)
    }

    fn poll(
        &mut self,
        send: &mut impl FnMut(Request) -> Reply,
        timeout: Duration,
    ) -> Result<(), String> {
        let start = Instant::now();
        loop {
            if start.elapsed() >= timeout {
                return Err("pose capture timed out".into());
            }
            let cursor = self.cursor();
            let req = Request::ReadPoseCapture {
                capture_id: self.id,
                after_seq: cursor,
            };
            let page = match send(req)? {
                Response::PoseCapturePage(p) => p,
                Response::Error { message } => return Err(message),
                _ => return Err("unexpected pose capture response".into()),
            };
            if self.push(page)? {
                break;
            }
            let delay = self.read_delay(timeout.saturating_sub(start.elapsed()));
            if !delay.is_zero() {
                std::thread::sleep(delay);
            }
        }
        let end = status(send)?;
        if !same_session(&self.status, &end)
            || self
                .attempts
                .first()
                .is_some_and(|a| a.tick <= self.status.tick)
            || self.attempts.last().is_some_and(|a| a.tick > end.tick)
        {
            return Err("live session changed during collection".into());
        }
        Ok(())
    }

    /// A stopped window remains readable. Never stop a replacement window on
    /// a different core, even if it reused the same numeric capture id.
    fn cancel(&mut self, send: &mut impl FnMut(Request) -> Reply) -> Result<(), String> {
        if self.page.as_ref().is_some_and(|p| p.stopped.is_some()) {
            return Ok(());
        }
        if !same_session(&self.status, &status(send)?) {
            return Err("core changed, skipped cancellation".into());
        }
        let req = Request::ReadPoseCapture {
            capture_id: self.id,
            after_seq: self.cursor(),
        };
        let Response::PoseCapturePage(current) = send(req)? else {
            return Err("could not verify capture ownership for cancellation".into());
        };
        if current.plan != self.plan || current.capture_id != self.id {
            return Err("capture changed, skipped cancellation".into());
        }
        if current.stopped.is_none() {
            let Response::PoseCapturePage(stopped) = send(Request::CancelPoseCapture {
                capture_id: self.id,
                plan: Box::new(self.plan.clone()),
                core_generation: self.status.core_generation,
                core_loaded_unix_ms: self.status.core_loaded_unix_ms,
            })?
            else {
                return Err("capture stop failed".into());
            };
            if stopped.capture_id != self.id
                || stopped.stopped.is_none()
                || stopped.plan != self.plan
            {
                return Err("unexpected capture stop response".into());
            }
        }
        // Drain from the last acknowledged cursor. Stop returns the *first*
        // retained page, which would duplicate previously read samples.
        self.poll(send, Duration::from_secs(3))
    }

    fn finish(&self) -> Result<(), String> {
        let p = self.page.as_ref().ok_or("no capture page")?;
        if p.stopped != Some(CaptureStop::Limit)
            || p.latest_seq != u64::from(self.plan.max_ticks)
            || p.next_cursor != p.latest_seq
            || p.oldest_seq != 1
            || self.attempts.len() as u64 != p.latest_seq
            || p.dropped != 0
            || p.gaps != 0
            || p.failed != 0
            || p.stale != 0
        {
            return Err(format!(
                "incomplete window ({:?}, {} attempts, {} failed, {} stale, {} dropped, {} gaps)",
                p.stopped,
                self.attempts.len(),
                p.failed,
                p.stale,
                p.dropped,
                p.gaps
            ));
        }
        Ok(())
    }
}

fn collect(
    opts: &Options,
    mut send: impl FnMut(Request) -> Reply,
) -> Result<DiagnosticReport, String> {
    let raw = fs::read_to_string(&opts.plan).map_err(|e| format!("could not read plan: {e}"))?;
    let plan: PoseCapturePlan = serde_json::from_str(raw.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("invalid capture plan: {e}"))?;
    validate_plan(&plan)?;
    if opts.game_build.trim() != opts.game_build
        || !opts.game_build.contains(|c: char| c.is_ascii_digit())
        || opts.game_build.len() > 128
        || opts.game_build.chars().any(char::is_control)
    {
        return Err("supply the tested game's exact build identifier".into());
    }
    let status = status(&mut send)?;
    if status.game_build == opts.game_build && status.game_build.contains(':') {
        return Err("supply the executable version, not the adapter name".into());
    }
    // Reserve a fresh destination before consuming the finite scene window.
    let mut file =
        File::create_new(&opts.out).map_err(|e| format!("could not create report: {e}"))?;
    let id = match send(Request::StartPoseCapture {
        plan: Box::new(plan.clone()),
    }) {
        Ok(Response::PoseCaptureStarted { capture_id }) if capture_id != 0 => capture_id,
        failed => {
            let message = match failed {
                Err(message) | Ok(Response::Error { message }) => message,
                _ => "unexpected pose capture start response".into(),
            };
            let failure = serde_json::json!({
                "evidence_version": 2, "session_id": plan.session_id, "game_build": opts.game_build,
                "scenario": plan.scenario, "collection_error": message
            });
            serde_json::to_writer_pretty(file, &failure).map_err(|e| e.to_string())?;
            return Err(message);
        }
    };
    let mut r = Recording {
        id,
        plan,
        status,
        attempts: Vec::new(),
        page: None,
    };
    let mut problem = r
        .poll(&mut send, Duration::from_millis(opts.timeout_ms))
        .err();
    if let Some(message) = &mut problem {
        if let Err(reason) = r.cancel(&mut send) {
            message.push_str(&format!(" (cleanup: {reason})"));
        }
    }
    let value = report::build(&r, &opts.game_build, problem);
    // Evaluate the exact serialized artifact that an independent replay will read.
    serde_json::to_writer_pretty(&mut file, &value).map_err(|e| e.to_string())?;
    file.write_all(b"\n")
        .and_then(|_| file.flush())
        .map_err(|e| e.to_string())?;
    drop(file);
    Ok(evaluate_live_report_file(&QaOptions {
        path: &opts.out,
        strict: true,
        scenario: true,
    }))
}

pub(super) fn run(args: &[String]) -> Result<DiagnosticReport, String> {
    let opts = Options::try_parse_from(args).map_err(|e| e.to_string())?;
    collect(&opts, |req| {
        backlot_runtime::send_ipc_request(
            opts.port,
            &req,
            Duration::from_millis(opts.timeout_ms.min(3_000)),
        )
    })
}
