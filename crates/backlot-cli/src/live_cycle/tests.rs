//! `live cycle` tests. Every cycle here runs against [`FakeEnv`]; no game, launcher, cargo build
//! or Studio IPC server is involved. Only the pure helpers and `RealEnv`'s file / process-listing
//! primitives touch the real machine (temp directories and this test process's own PID).

use super::*;

use crate::live_cli::game_build_fixture;

const LAUNCHER_PID: u32 = 1000;
const GAME_PID: u32 = 4242;
const GAME_IMAGE: &str = "Game.exe";
const LOG_LEN_AT_LAUNCH: u64 = 4096;

/// Scripted world: a launch command (`LAUNCHER_PID`) that hands off to a game process
/// (`GAME_PID`, image `Game.exe`), or — with `game_is_launched_process` — is the game itself.
/// Time only moves when the driver sleeps, so every timeout is exercised instantly.
#[derive(Debug)]
struct FakeEnv {
    now: u64,
    /// Every trait call, including clock reads. A dry run must leave this at zero.
    touches: usize,
    /// Side-effecting calls in order (`build`, `deploy`, `spawn`, `kill_tree:<pid>`, ...).
    calls: Vec<String>,

    build_error: Option<String>,
    deploy_error: Option<String>,
    spawn_error: Option<String>,
    game_is_launched_process: bool,
    /// Game processes that exist before the cycle and are not ours.
    preexisting_game_pids: Vec<u32>,
    /// A Backlot session answers on the port before anything is launched.
    stale_ipc_session: bool,
    game_appears_after_ms: Option<u64>,
    game_crashes_after_ms: Option<u64>,
    ipc_up_after_ms: Option<u64>,
    gate_confirms_after_ms: Option<u64>,
    smoke_ok: bool,
    screenshot_error: Option<String>,
    kill_works: bool,
    /// The session keeps answering after every tracked process is gone (untracked game).
    ipc_survives_kill: bool,

    launched_at: Option<u64>,
    game_killed: bool,
    launcher_killed: bool,
    killed: Vec<u32>,
    reports: Vec<(PathBuf, String)>,
}

impl FakeEnv {
    fn healthy() -> Self {
        Self {
            now: 0,
            touches: 0,
            calls: Vec::new(),
            build_error: None,
            deploy_error: None,
            spawn_error: None,
            game_is_launched_process: false,
            preexisting_game_pids: Vec::new(),
            stale_ipc_session: false,
            game_appears_after_ms: Some(2_000),
            game_crashes_after_ms: None,
            ipc_up_after_ms: Some(20_000),
            gate_confirms_after_ms: Some(25_000),
            smoke_ok: true,
            screenshot_error: None,
            kill_works: true,
            ipc_survives_kill: false,
            launched_at: None,
            game_killed: false,
            launcher_killed: false,
            killed: Vec::new(),
            reports: Vec::new(),
        }
    }

    fn since_launch(&self) -> Option<u64> {
        self.launched_at.map(|t| self.now - t)
    }

    fn game_running(&self) -> bool {
        let Some(since) = self.since_launch() else {
            return false;
        };
        let appeared = if self.game_is_launched_process {
            true
        } else {
            self.game_appears_after_ms.is_some_and(|t| since >= t)
        };
        let crashed = self.game_crashes_after_ms.is_some_and(|t| since >= t);
        appeared && !crashed && !self.game_killed
    }

    fn side_effects(&self) -> Vec<&str> {
        self.calls.iter().map(String::as_str).collect()
    }
}

impl CycleEnv for FakeEnv {
    fn approved_game(&mut self, plan: &CyclePlan) -> bool {
        plan.process_name
            .as_deref()
            .is_none_or(|name| name == GAME_IMAGE)
    }

    fn now_ms(&mut self) -> u64 {
        self.touches += 1;
        self.now
    }

    fn unix_ms(&mut self) -> u64 {
        self.touches += 1;
        1_700_000_000_000 + self.now
    }

    fn sleep_ms(&mut self, ms: u64) {
        self.touches += 1;
        self.now += ms;
    }

    fn build(&mut self, _repo_root: &Path, _command: &[String]) -> Result<(), String> {
        self.touches += 1;
        self.calls.push("build".into());
        self.now += 90_000;
        self.build_error.clone().map_or(Ok(()), Err)
    }

    fn deploy(
        &mut self,
        _game_root: &Path,
        _artifact: &Path,
        dest: &Path,
    ) -> Result<DeployOutcome, String> {
        self.touches += 1;
        self.calls.push("deploy".into());
        match &self.deploy_error {
            Some(e) => Err(e.clone()),
            None => Ok(DeployOutcome {
                bytes: 1234,
                unchanged: false,
                backup: Some(backup_path_for(dest)),
            }),
        }
    }

    fn spawn(&mut self, _launch: &LaunchSpec) -> Result<u32, String> {
        self.touches += 1;
        self.calls.push("spawn".into());
        if let Some(e) = &self.spawn_error {
            return Err(e.clone());
        }
        self.launched_at = Some(self.now);
        self.game_killed = false;
        self.launcher_killed = false;
        Ok(LAUNCHER_PID)
    }

    fn pids_by_image(&mut self, image: &str) -> Result<Vec<u32>, String> {
        self.touches += 1;
        assert_eq!(image, GAME_IMAGE);
        let mut pids = self.preexisting_game_pids.clone();
        if !self.game_is_launched_process && self.game_running() {
            pids.push(GAME_PID);
        }
        Ok(pids)
    }

    fn pid_alive(&mut self, pid: u32) -> Result<bool, String> {
        self.touches += 1;
        Ok(match pid {
            LAUNCHER_PID if self.game_is_launched_process => self.game_running(),
            LAUNCHER_PID => self.launched_at.is_some() && !self.launcher_killed,
            GAME_PID => self.game_running(),
            other => self.preexisting_game_pids.contains(&other),
        })
    }

    fn kill_tree(&mut self, pid: u32) -> Result<(), String> {
        self.touches += 1;
        self.calls.push(format!("kill_tree:{pid}"));
        self.killed.push(pid);
        if !self.kill_works {
            return Err("access denied".into());
        }
        if pid == GAME_PID || (pid == LAUNCHER_PID && self.game_is_launched_process) {
            self.game_killed = true;
        }
        if pid == LAUNCHER_PID {
            self.launcher_killed = true;
        }
        Ok(())
    }

    fn ipc_status(&mut self, _port: u16) -> Result<LiveSessionStatus, String> {
        self.touches += 1;
        let Some(since) = self.since_launch() else {
            return if self.stale_ipc_session {
                Ok(LiveSessionStatus {
                    attached: true,
                    single_player_safe: true,
                    game_build: "1491.50".into(),
                    tick: 99_000,
                    active_scenes: 0,
                    loaded_packs: 1,
                    loaded_plugins: 1,
                    ..Default::default()
                })
            } else {
                Err("connect failed: connection refused".into())
            };
        };
        let serving = self.game_running() || self.ipc_survives_kill;
        if !serving || !self.ipc_up_after_ms.is_some_and(|t| since >= t) {
            return Err("connect failed: connection refused".into());
        }
        Ok(LiveSessionStatus {
            attached: true,
            single_player_safe: self.gate_confirms_after_ms.is_some_and(|t| since >= t),
            game_build: "1491.50".into(),
            tick: since / 16,
            active_scenes: 0,
            loaded_packs: 1,
            loaded_plugins: 1,
            ..Default::default()
        })
    }

    fn smoke(&mut self, _port: u16, opts: &SmokeOptions) -> SmokeOutcome {
        self.touches += 1;
        self.calls.push("smoke".into());
        let names = [
            "session_and_camera",
            "anim_stream_play_stop",
            "scripted_camera_lifecycle",
            "plugin_load_errors",
            "latency_budget",
        ];
        let checks: Vec<_> = names
            .iter()
            .map(|&name| {
                let passed = self.smoke_ok || name != "scripted_camera_lifecycle";
                crate::live_cli::SmokeCheckResult {
                    name,
                    passed,
                    elapsed_ms: 12,
                    detail: if passed { "ok" } else { "cam=55 after_cleared=false" }.into(),
                }
            })
            .collect();
        SmokeOutcome {
            ok: self.smoke_ok,
            elapsed_ms: 60,
            timeout_ms: u64::from(opts.timeout_sec) * 1000,
            checks,
        }
    }

    fn screenshot(
        &mut self,
        _port: u16,
        out_dir: &Path,
        _timeout_sec: u32,
    ) -> Result<LiveFrameCaptureStatus, String> {
        self.touches += 1;
        self.calls.push("screenshot".into());
        match &self.screenshot_error {
            Some(e) => Err(e.clone()),
            None => Ok(LiveFrameCaptureStatus {
                done: true,
                out_dir: out_dir.display().to_string(),
                target_frames: 1,
                captured_frames: 1,
                written_frames: 1,
                width: 1280,
                height: 720,
                backend: "dx12".into(),
                ..Default::default()
            }),
        }
    }

    fn list_png_files(&mut self, dir: &Path) -> Vec<PathBuf> {
        self.touches += 1;
        vec![dir.join("frame_0000.png")]
    }

    fn log_len(&mut self, _path: &Path) -> u64 {
        self.touches += 1;
        LOG_LEN_AT_LAUNCH
    }

    fn read_log_tail(
        &mut self,
        _path: &Path,
        from_offset: u64,
        max_lines: usize,
    ) -> Option<Vec<String>> {
        self.touches += 1;
        assert_eq!(from_offset, LOG_LEN_AT_LAUNCH, "only this cycle's log lines are reported");
        self.calls.push("read_log_tail".into());
        Some(vec![format!("{{\"msg\":\"last of {max_lines}\"}}")])
    }

    fn write_report(&mut self, path: &Path, json: &str) -> Result<(), String> {
        self.touches += 1;
        self.calls.push("write_report".into());
        self.reports.push((path.to_path_buf(), json.to_string()));
        Ok(())
    }

    fn progress(&mut self, _line: &str) {
        self.touches += 1;
    }
}

fn test_plan() -> CyclePlan {
    let game_root = PathBuf::from("C:/game");
    let asi_dest = game_root.join("Backlot").join("Backlot.asi");
    CyclePlan {
        dry_run: false,
        repeat: 1,
        keep_going: false,
        config_path: None,
        build: true,
        build_command: BUILD_COMMAND.iter().map(ToString::to_string).collect(),
        repo_root: PathBuf::from("C:/repo"),
        artifact: PathBuf::from("C:/repo/target/release/backlot_asi.dll"),
        core_artifact: PathBuf::from("C:/repo/target/release/backlot_core.dll"),
        asi_backup: backup_path_for(&asi_dest),
        core_dest: game_root.join("Backlot").join("BacklotCore.dll"),
        asi_dest,
        loader_log: game_root.join("BacklotLoader.log"),
        game_root,
        launch: LaunchSpec {
            program: "C:/game/launcher.exe".into(),
            args: vec!["-windowed".into()],
            cwd: None,
        },
        process_name: Some(GAME_IMAGE.into()),
        port: 7879,
        timeouts: CycleTimeouts {
            process_sec: 60,
            ipc_sec: 120,
            gate_sec: 60,
            settle_sec: 0,
            quit_sec: 20,
            poll_ms: 1_000,
        },
        smoke: SmokeOptions::default(),
        screenshot_timeout_sec: 10,
        data_root: PathBuf::from("C:/data"),
        backlot_log: PathBuf::from("C:/data/logs/backlot.log"),
        log_tail_lines: 5,
        run_dir: PathBuf::from("C:/reports/run-1"),
        warnings: Vec::new(),
    }
}

fn statuses(report: &CycleReport) -> Vec<StepStatus> {
    report.steps.iter().map(|s| s.status).collect()
}

fn failure_kind(report: &CycleReport) -> Option<FailureKind> {
    report.failure.as_ref().map(|f| f.kind)
}

// --- state machine -----------------------------------------------------------------------------

#[test]
fn transition_table_ends_every_post_launch_path_in_quit() {
    // Before the launch, a failure ends the cycle: there is nothing to stop.
    for step in [
        CycleStep::Preflight,
        CycleStep::Build,
        CycleStep::Deploy,
        CycleStep::Launch,
    ] {
        assert_eq!(next_step(step, false), None, "{step:?}");
    }
    // After it, every pass/fail combination must walk into Quit and stop there.
    let post_launch = [
        CycleStep::WaitProcess,
        CycleStep::WaitIpc,
        CycleStep::WaitGate,
        CycleStep::Smoke,
        CycleStep::Screenshot,
    ];
    for start in post_launch {
        for first_passes in [true, false] {
            let mut step = start;
            let mut passed = first_passes;
            let mut hops = 0;
            while let Some(next) = next_step(step, passed) {
                step = next;
                passed = true;
                hops += 1;
                assert!(hops <= CycleStep::ALL.len(), "transition loop from {start:?}");
            }
            assert_eq!(step, CycleStep::Quit, "{start:?} passed={first_passes}");
        }
    }
    assert_eq!(next_step(CycleStep::Smoke, false), Some(CycleStep::Screenshot));
    assert_eq!(next_step(CycleStep::Quit, false), None);
}

#[test]
fn unsupported_build_stops_before_deployment() {
    let mut plan = test_plan();
    plan.process_name = Some("renamed.exe".into());
    let mut env = FakeEnv::healthy();
    let outcome = run_cycles(&mut env, &plan);
    assert!(!outcome.ok);
    assert_eq!(
        failure_kind(&outcome.cycles[0]),
        Some(FailureKind::UnsupportedGameBuild)
    );
    assert!(env.side_effects().is_empty());
    assert!(outcome.summary_path.is_none());
    assert!(render_human(&outcome).contains(backlot_bridge::game_build::REFUSAL));

    let root = std::env::temp_dir().join(format!("backlot_cycle_unknown_{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let exe = root.join("RDR2.exe");
    std::fs::write(&exe, game_build_fixture::image()).unwrap();
    plan.game_root = root.clone();
    plan.process_name = None;
    plan.launch.program = exe.display().to_string();
    assert_eq!(
        step_preflight(&mut RealEnv::new(), &plan).failure,
        Some(FailureKind::UnsupportedGameBuild)
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn success_cycle_runs_every_step_in_order_and_reports_it() {
    let plan = test_plan();
    let mut env = FakeEnv::healthy();
    let outcome = run_cycles(&mut env, &plan);

    assert!(outcome.ok);
    assert_eq!(outcome.cycles_passed, 1);
    assert_eq!(
        env.side_effects(),
        [
            "build",
            "deploy",
            "spawn",
            "smoke",
            "screenshot",
            "kill_tree:4242",
            "read_log_tail",
            "write_report",
            "write_report",
        ]
    );
    let report = &outcome.cycles[0];
    assert!(report.ok);
    assert_eq!(report.failure, None);
    assert!(!report.game_left_running);
    assert_eq!(statuses(report), [StepStatus::Passed; 10]);
    assert_eq!(
        report.steps.iter().map(|s| s.step).collect::<Vec<_>>(),
        CycleStep::ALL
    );
    // Timings come from the injected clock: build 90s, IPC up 20s and gate 25s after launch.
    assert_eq!(report.step(CycleStep::Build).elapsed_ms, 90_000);
    assert_eq!(report.step(CycleStep::WaitProcess).elapsed_ms, 2_000);
    assert_eq!(report.step(CycleStep::WaitIpc).elapsed_ms, 18_000);
    assert_eq!(report.step(CycleStep::WaitGate).elapsed_ms, 5_000);
    assert_eq!(report.elapsed_ms, 115_000);
    // Only the game was stopped; the launcher that handed off to it is left alone.
    assert_eq!(env.killed, [GAME_PID]);
    assert_eq!(report.game.tracking, "process_name");
    assert_eq!(report.game.launched_pid, Some(LAUNCHER_PID));
    assert_eq!(report.game.pids, [GAME_PID]);
    assert!(report.session.as_ref().is_some_and(|s| s.single_player_safe));
    assert_eq!(report.checks.smoke.as_ref().map(|s| s.checks.len()), Some(5));
    let shot = PathBuf::from("C:/reports/run-1/cycle-001/screenshot/frame_0000.png");
    assert_eq!(report.paths.screenshots, [shot]);
    assert_eq!(report.log_tail.as_ref().map(Vec::len), Some(1));

    // One report.json per cycle plus the run summary, both valid JSON with the stable keys.
    assert_eq!(env.reports.len(), 2);
    assert_eq!(
        env.reports[0].0,
        PathBuf::from("C:/reports/run-1/cycle-001/report.json")
    );
    let json: serde_json::Value = serde_json::from_str(&env.reports[0].1).unwrap();
    assert_eq!(json["schema"], REPORT_SCHEMA);
    assert_eq!(json["ok"], true);
    assert_eq!(json["steps"][5]["step"], "wait_ipc");
    assert_eq!(json["steps"][5]["status"], "passed");
    assert_eq!(json["steps"][5]["elapsed_ms"], 18_000);
    assert_eq!(json["checks"]["smoke"]["checks"][0]["name"], "session_and_camera");
    assert_eq!(json["paths"]["backlot_log"], "C:/data/logs/backlot.log");
    assert!(json["log_tail"].is_array());
    assert_eq!(env.reports[1].0, PathBuf::from("C:/reports/run-1/summary.json"));
    let summary: serde_json::Value = serde_json::from_str(&env.reports[1].1).unwrap();
    assert_eq!(summary["command"], "live cycle");
    assert_eq!(summary["cycles"].as_array().map(Vec::len), Some(1));
}

#[test]
fn launched_process_is_tracked_and_stopped_when_no_process_name_is_given() {
    let mut plan = test_plan();
    plan.process_name = None;
    let mut env = FakeEnv::healthy();
    env.game_is_launched_process = true;
    let report = run_cycle(&mut env, &plan, 1);

    assert!(report.ok, "{:?}", report.failure);
    assert_eq!(report.game.tracking, "launched_pid");
    assert_eq!(env.killed, [LAUNCHER_PID]);
}

#[test]
fn no_build_skips_the_build_step() {
    let mut plan = test_plan();
    plan.build = false;
    let mut env = FakeEnv::healthy();
    let report = run_cycle(&mut env, &plan, 1);

    assert!(report.ok);
    assert_eq!(report.step(CycleStep::Build).status, StepStatus::Skipped);
    assert!(!env.calls.contains(&"build".to_string()));
    assert!(env.calls.contains(&"deploy".to_string()));
}

#[test]
fn build_or_deploy_failure_ends_the_cycle_before_anything_is_launched() {
    let plan = test_plan();
    let mut env = FakeEnv::healthy();
    env.build_error = Some("`cargo build` exited with exit code: 101".into());
    let report = run_cycle(&mut env, &plan, 1);
    assert_eq!(failure_kind(&report), Some(FailureKind::BuildFailed));
    assert_eq!(env.side_effects(), ["build"]);
    assert_eq!(report.step(CycleStep::Quit).status, StepStatus::NotRun);
    assert_eq!(report.log_tail, None);

    let mut env = FakeEnv::healthy();
    env.deploy_error = Some("cannot replace Backlot.asi: sharing violation".into());
    let report = run_cycle(&mut env, &plan, 1);
    assert_eq!(failure_kind(&report), Some(FailureKind::DeployFailed));
    assert_eq!(env.side_effects(), ["build", "deploy"]);
    assert!(env.killed.is_empty());
}

#[test]
fn process_that_never_appears_times_out_and_the_launcher_it_started_is_stopped() {
    let plan = test_plan();
    let mut env = FakeEnv::healthy();
    env.game_appears_after_ms = None;
    let report = run_cycle(&mut env, &plan, 1);

    assert!(!report.ok);
    let failure = report.failure.as_ref().unwrap();
    assert_eq!(failure.step, CycleStep::WaitProcess);
    assert_eq!(failure.kind, FailureKind::ProcessTimeout);
    assert!(failure.message.contains("process not up"), "{}", failure.message);
    assert_eq!(report.step(CycleStep::WaitProcess).elapsed_ms, 60_000);
    assert_eq!(report.step(CycleStep::WaitIpc).status, StepStatus::NotRun);
    // The game never showed up, so what the cycle started is torn down instead.
    assert_eq!(env.killed, [LAUNCHER_PID]);
    assert_eq!(report.step(CycleStep::Quit).status, StepStatus::Passed);
    assert!(report.game.pids.is_empty());
}

#[test]
fn ipc_that_never_comes_up_is_an_ipc_timeout_and_the_game_is_still_stopped() {
    let plan = test_plan();
    let mut env = FakeEnv::healthy();
    env.ipc_up_after_ms = None;
    let report = run_cycle(&mut env, &plan, 1);

    let failure = report.failure.as_ref().unwrap();
    assert_eq!(failure.step, CycleStep::WaitIpc);
    assert_eq!(failure.kind, FailureKind::IpcTimeout);
    assert!(failure.message.contains("IPC not up"), "{}", failure.message);
    assert_eq!(report.step(CycleStep::WaitIpc).elapsed_ms, 120_000);
    assert_eq!(report.step(CycleStep::WaitGate).status, StepStatus::NotRun);
    assert_eq!(report.step(CycleStep::Smoke).status, StepStatus::NotRun);
    assert_eq!(report.checks.smoke, None);
    assert_eq!(report.session, None);
    assert_eq!(env.killed, [GAME_PID]);
    assert_eq!(report.step(CycleStep::Quit).status, StepStatus::Passed);
    assert!(!report.game_left_running);
    assert!(report.log_tail.is_some());
}

#[test]
fn gate_that_never_confirms_fails_the_cycle_as_inert_instead_of_hanging() {
    let plan = test_plan();
    let mut env = FakeEnv::healthy();
    env.gate_confirms_after_ms = None;
    let report = run_cycle(&mut env, &plan, 1);

    let failure = report.failure.as_ref().unwrap();
    assert_eq!(failure.step, CycleStep::WaitGate);
    assert_eq!(failure.kind, FailureKind::GateTimeout);
    assert!(failure.message.contains("gate never confirmed"), "{}", failure.message);
    assert!(failure.message.contains("stayed inert"), "{}", failure.message);
    assert_eq!(report.step(CycleStep::WaitIpc).status, StepStatus::Passed);
    assert_eq!(report.step(CycleStep::WaitGate).elapsed_ms, 60_000);
    // The last status seen is kept for diagnosis: IPC was up, the gate was not.
    let session = report.session.as_ref().unwrap();
    assert!(session.attached && !session.single_player_safe);
    // No check ran against an unconfirmed session, and the game was stopped.
    assert!(!env.calls.contains(&"smoke".to_string()));
    assert!(!env.calls.contains(&"screenshot".to_string()));
    assert_eq!(env.killed, [GAME_PID]);
    assert_eq!(report.step(CycleStep::Quit).status, StepStatus::Passed);
}

#[test]
fn game_crash_during_startup_fails_fast_as_process_exited() {
    let plan = test_plan();
    let mut env = FakeEnv::healthy();
    env.game_crashes_after_ms = Some(8_000);
    env.ipc_up_after_ms = None;
    let report = run_cycle(&mut env, &plan, 1);

    let failure = report.failure.as_ref().unwrap();
    assert_eq!(failure.step, CycleStep::WaitIpc);
    assert_eq!(failure.kind, FailureKind::ProcessExited);
    // Gone at 8s, confirmed after the 10s grace: far sooner than the 120s IPC timeout.
    let waited = report.step(CycleStep::WaitIpc).elapsed_ms;
    assert!(waited < 30_000, "waited {waited}ms");
    assert!(env.killed.is_empty());
    assert_eq!(report.step(CycleStep::Quit).status, StepStatus::Passed);
}

#[test]
fn smoke_failure_fails_the_cycle_but_still_screenshots_and_quits() {
    let plan = test_plan();
    let mut env = FakeEnv::healthy();
    env.smoke_ok = false;
    let report = run_cycle(&mut env, &plan, 1);

    assert!(!report.ok);
    let failure = report.failure.as_ref().unwrap();
    assert_eq!(failure.step, CycleStep::Smoke);
    assert_eq!(failure.kind, FailureKind::SmokeFailed);
    assert!(failure.message.contains("scripted_camera_lifecycle"), "{}", failure.message);
    let smoke = report.checks.smoke.as_ref().unwrap();
    assert_eq!(smoke.checks.iter().filter(|c| !c.passed).count(), 1);
    assert_eq!(report.step(CycleStep::Screenshot).status, StepStatus::Passed);
    assert_eq!(report.step(CycleStep::Quit).status, StepStatus::Passed);
    assert_eq!(env.killed, [GAME_PID]);
}

#[test]
fn screenshot_failure_fails_the_cycle_and_still_quits() {
    let plan = test_plan();
    let mut env = FakeEnv::healthy();
    env.screenshot_error = Some("live capture failed: Present hook inactive".into());
    let report = run_cycle(&mut env, &plan, 1);

    assert_eq!(failure_kind(&report), Some(FailureKind::ScreenshotFailed));
    assert_eq!(report.step(CycleStep::Smoke).status, StepStatus::Passed);
    let shot = report.checks.screenshot.as_ref().unwrap();
    assert!(!shot.ok && shot.files.is_empty());
    assert_eq!(env.killed, [GAME_PID]);
}

#[test]
fn process_that_will_not_exit_fails_quit_and_aborts_the_run_even_with_keep_going() {
    let mut plan = test_plan();
    plan.repeat = 3;
    plan.keep_going = true;
    let mut env = FakeEnv::healthy();
    env.kill_works = false;
    let outcome = run_cycles(&mut env, &plan);

    assert!(!outcome.ok);
    assert_eq!(outcome.cycles.len(), 1, "no further cycle may run against a pinned module");
    assert!(outcome.aborted.as_deref().is_some_and(|a| a.contains("could not be confirmed stopped")));
    let report = &outcome.cycles[0];
    assert!(report.game_left_running);
    let failure = report.failure.as_ref().unwrap();
    assert_eq!(failure.step, CycleStep::Quit);
    assert_eq!(failure.kind, FailureKind::QuitFailed);
    assert!(failure.message.contains("process will not exit"), "{}", failure.message);
    assert!(failure.message.contains("access denied"), "{}", failure.message);
    assert_eq!(report.step(CycleStep::Quit).elapsed_ms, 20_000);
    // The checks themselves passed; only the quit failed.
    assert_eq!(report.step(CycleStep::Smoke).status, StepStatus::Passed);
    assert_eq!(env.calls.iter().filter(|c| *c == "spawn").count(), 1);
}

#[test]
fn session_that_outlives_the_tracked_process_is_a_quit_failure() {
    // No --process-name, and the launched stub is not the game: killing it leaves the session up.
    let mut plan = test_plan();
    plan.process_name = None;
    let mut env = FakeEnv::healthy();
    env.ipc_survives_kill = true;
    let report = run_cycle(&mut env, &plan, 1);

    assert_eq!(env.killed, [LAUNCHER_PID]);
    let quit = report.step(CycleStep::Quit);
    assert_eq!(quit.failure, Some(FailureKind::QuitFailed));
    assert!(quit.detail.contains("did not track"), "{}", quit.detail);
    assert!(quit.detail.contains("--process-name"), "{}", quit.detail);
    assert!(report.game_left_running);
}

#[test]
fn already_running_game_fails_preflight_and_is_never_stopped() {
    let plan = test_plan();
    let mut env = FakeEnv::healthy();
    env.preexisting_game_pids = vec![777];
    let outcome = run_cycles(&mut env, &plan);

    let report = &outcome.cycles[0];
    let failure = report.failure.as_ref().unwrap();
    assert_eq!(failure.step, CycleStep::Preflight);
    assert_eq!(failure.kind, FailureKind::GameAlreadyRunning);
    // Nothing built, deployed, launched — and above all nothing killed.
    assert_eq!(env.side_effects(), ["write_report", "write_report"]);
    assert!(env.killed.is_empty());
    assert!(!report.game_left_running);
    assert_eq!(report.step(CycleStep::Quit).status, StepStatus::NotRun);
}

#[test]
fn stale_backlot_session_on_the_port_fails_preflight() {
    let plan = test_plan();
    let mut env = FakeEnv::healthy();
    env.stale_ipc_session = true;
    let report = run_cycle(&mut env, &plan, 1);

    assert_eq!(failure_kind(&report), Some(FailureKind::IpcPortBusy));
    assert!(env.calls.is_empty());
}

#[test]
fn launch_step_refuses_online_flags_even_if_a_plan_carries_one() {
    // `build_plan` already rejects this; the launch step must not rely on that.
    let mut plan = test_plan();
    plan.launch.args.push("-rdronline".into());
    let mut env = FakeEnv::healthy();
    let report = run_cycle(&mut env, &plan, 1);

    let failure = report.failure.as_ref().unwrap();
    assert_eq!(failure.step, CycleStep::Launch);
    assert_eq!(failure.kind, FailureKind::ForbiddenOnlineFlag);
    assert!(!env.calls.contains(&"spawn".to_string()));
    assert!(env.killed.is_empty());
}

#[test]
fn repeat_stops_at_the_first_failed_cycle_unless_keep_going() {
    let mut plan = test_plan();
    plan.repeat = 3;

    let mut env = FakeEnv::healthy();
    let outcome = run_cycles(&mut env, &plan);
    assert!(outcome.ok);
    assert_eq!((outcome.cycles.len(), outcome.cycles_passed), (3, 3));
    assert_eq!(outcome.aborted, None);
    assert_eq!(env.killed, [GAME_PID; 3]);
    assert_eq!(env.reports.len(), 4);
    assert_eq!(outcome.cycles[2].paths.cycle_dir, PathBuf::from("C:/reports/run-1/cycle-003"));

    let mut env = FakeEnv::healthy();
    env.smoke_ok = false;
    let outcome = run_cycles(&mut env, &plan);
    assert!(!outcome.ok);
    assert_eq!(outcome.cycles.len(), 1);
    assert!(outcome.aborted.as_deref().is_some_and(|a| a.contains("--keep-going")));

    plan.keep_going = true;
    let mut env = FakeEnv::healthy();
    env.smoke_ok = false;
    let outcome = run_cycles(&mut env, &plan);
    assert!(!outcome.ok);
    assert_eq!((outcome.cycles.len(), outcome.cycles_passed), (3, 0));
    assert_eq!(outcome.aborted, None);
    assert_eq!(env.killed, [GAME_PID; 3]);
}

#[test]
fn dry_run_touches_nothing() {
    let mut plan = test_plan();
    plan.dry_run = true;
    plan.repeat = 5;
    let mut env = FakeEnv::healthy();
    let outcome = run_cycles(&mut env, &plan);

    assert_eq!(env.touches, 0, "a dry run must not reach the environment at all");
    assert!(env.calls.is_empty() && env.reports.is_empty() && env.killed.is_empty());
    assert!(outcome.ok && outcome.dry_run);
    assert!(outcome.cycles.is_empty());
    assert_eq!(outcome.summary_path, None);

    let human = render_human(&outcome);
    assert!(human.contains("DRY RUN"), "{human}");
    assert!(human.contains("cargo build --release -p backlot-asi"), "{human}");
    assert!(human.contains("C:/game/launcher.exe -windowed"), "{human}");
    assert!(human.contains("`Game.exe` appears, within 60s"), "{human}");
    assert!(human.contains("terminate `Game.exe` process tree"), "{human}");
    let json = serde_json::to_value(&outcome).unwrap();
    assert_eq!(json["dry_run"], true);
    assert_eq!(json["plan"]["launch"]["program"], "C:/game/launcher.exe");
    assert_eq!(json["plan"]["timeouts"]["gate_sec"], 60);
}

// --- arguments, config, plan -------------------------------------------------------------------

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(ToString::to_string).collect()
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("backlot_live_cycle_{name}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn ctx(cwd: &Path) -> PlanContext {
    PlanContext {
        cwd: cwd.to_path_buf(),
        cargo_target_dir: None,
        run_id: "42".into(),
    }
}

#[test]
fn parse_cycle_args_reads_every_flag_and_rejects_unknown_ones() {
    let args = strings(&[
        "cycle", "--game-root", "D:/Game", "--launch", "D:/Game/start.exe", "--launch-arg",
        "-windowed", "--launch-arg", "-borderless", "--launch-cwd", "D:/Game", "--process-name",
        "Game.exe", "--no-build", "--dry-run", "--keep-going", "--repeat", "4", "--port", "7900",
        "--process-timeout-sec", "11", "--ipc-timeout-sec", "22", "--gate-timeout-sec", "33",
        "--quit-timeout-sec", "44", "--settle-sec", "5", "--poll-ms", "250",
        "--smoke-timeout-sec", "6", "--screenshot-timeout-sec", "7", "--dict", "d", "--clip",
        "c", "--log-tail-lines", "9", "--artifact", "a.dll", "--asi-dest", "scripts/Backlot.asi",
        "--report-dir", "out", "--repo-root", "repo", "--data-root", "data", "--config",
        "cfg.toml", "--format", "json",
    ]);
    let parsed = parse_cycle_args(&args).unwrap();
    assert_eq!(parsed.launch.as_deref(), Some("D:/Game/start.exe"));
    // A value that looks like a flag is still the value of `--launch-arg`.
    assert_eq!(parsed.launch_args, ["-windowed", "-borderless"]);
    assert_eq!(parsed.process_name.as_deref(), Some("Game.exe"));
    assert!(parsed.no_build && parsed.dry_run && parsed.keep_going && !parsed.help);
    assert_eq!((parsed.repeat, parsed.port), (Some(4), Some(7900)));
    assert_eq!(
        (
            parsed.process_timeout_sec,
            parsed.ipc_timeout_sec,
            parsed.gate_timeout_sec,
            parsed.quit_timeout_sec,
            parsed.settle_sec,
            parsed.poll_ms
        ),
        (Some(11), Some(22), Some(33), Some(44), Some(5), Some(250))
    );
    assert_eq!((parsed.smoke_timeout_sec, parsed.screenshot_timeout_sec), (Some(6), Some(7)));
    assert_eq!(parsed.log_tail_lines, Some(9));
    assert_eq!(parsed.asi_dest, Some(PathBuf::from("scripts/Backlot.asi")));
    assert_eq!(parsed.config, Some(PathBuf::from("cfg.toml")));

    let err = parse_cycle_args(&strings(&["cycle", "--no-biuld"])).unwrap_err();
    assert!(err.contains("--no-biuld"), "{err}");
    let err = parse_cycle_args(&strings(&["cycle", "--launch"])).unwrap_err();
    assert!(err.contains("requires a value"), "{err}");
    let err = parse_cycle_args(&strings(&["cycle", "--repeat", "many"])).unwrap_err();
    assert!(err.contains("--repeat"), "{err}");
    assert!(parse_cycle_args(&strings(&["cycle", "--help"])).unwrap().help);
}

#[test]
fn build_plan_requires_an_explicit_launch_command_and_game_root() {
    let dir = temp_dir("plan_missing");
    fs::write(dir.join("Cargo.toml"), "[workspace]\n").unwrap();
    // `--launch-arg` alone must not be promoted to the program.
    let args = parse_cycle_args(&strings(&["cycle", "--launch-arg", "-windowed"])).unwrap();
    let errors = build_plan(&args, None, &ctx(&dir)).unwrap_err();

    let fields: Vec<_> = errors.iter().filter_map(|d| d.field.as_deref()).collect();
    assert_eq!(fields, ["launch", "game_root"], "both problems are reported at once");
    assert!(errors[0].message.contains("never guesses"), "{}", errors[0].message);
    assert!(errors[0].hint.as_deref().is_some_and(|h| h.contains("--launch <program>")));
    assert!(errors[1].hint.as_deref().is_some_and(|h| h.contains("--game-root")));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn build_plan_resolves_defaults_inside_the_game_root() {
    let dir = temp_dir("plan_defaults");
    let game = dir.join("game");
    fs::create_dir_all(game.join("scripts")).unwrap();
    fs::write(game.join("scripts/Backlot.asi"), b"stale").unwrap();
    fs::write(dir.join("Cargo.toml"), "[workspace]\n").unwrap();
    let args = parse_cycle_args(&strings(&[
        "cycle", "--game-root", "game", "--launch", "game/start.exe", "--data-root", "data",
    ]))
    .unwrap();
    let plan = build_plan(&args, None, &ctx(&dir)).unwrap();

    assert!(plan.build && !plan.dry_run);
    assert_eq!(plan.repeat, 1);
    assert_eq!(plan.game_root, game);
    assert_eq!(plan.asi_dest, game.join("Backlot").join("Backlot.asi"));
    assert_eq!(plan.asi_backup, game.join("Backlot").join("Backlot.asi.bak"));
    assert_eq!(plan.artifact, dir.join("target").join("release").join("backlot_asi.dll"));
    assert_eq!(plan.build_command.join(" "), "cargo build --release -p backlot-asi -p backlot-core");
    assert_eq!(plan.launch.program, "game/start.exe");
    assert_eq!(plan.port, DEFAULT_STUDIO_IPC_PORT);
    assert_eq!(plan.backlot_log, dir.join("data").join("logs").join("backlot.log"));
    assert_eq!(plan.loader_log, game.join("BacklotLoader.log"));
    assert_eq!(plan.run_dir, dir.join("target").join("live-cycle").join("run-42"));
    assert_eq!(
        plan.timeouts,
        CycleTimeouts {
            process_sec: 120,
            ipc_sec: 300,
            gate_sec: 120,
            settle_sec: 0,
            quit_sec: 30,
            poll_ms: 1000
        }
    );
    // Planning is read-only: the destination directory was not created.
    assert!(!game.join("Backlot").exists());
    // A second copy in another loader directory and the missing process name are both flagged.
    assert_eq!(plan.warnings.len(), 2, "{:?}", plan.warnings);
    assert!(plan.warnings.iter().any(|w| w.contains("--process-name")));
    assert!(plan.warnings.iter().any(|w| w.contains("another copy")));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn build_plan_merges_config_under_flags() {
    let dir = temp_dir("plan_config");
    let game = dir.join("game");
    fs::create_dir_all(&game).unwrap();
    fs::write(dir.join("built.dll"), b"dll").unwrap();
    let cfg_path = dir.join("live-cycle.toml");
    fs::write(
        &cfg_path,
        "game_root = \"game\"\nlaunch = [\"game/start.exe\", \"-windowed\"]\nprocess_name = \"Game.exe\"\nartifact = \"built.dll\"\nipc_timeout_sec = 77\ngate_timeout_sec = 88\n",
    )
    .unwrap();
    let args = parse_cycle_args(&strings(&[
        "cycle", "--config", "live-cycle.toml", "--no-build", "--launch-arg", "-borderless",
        "--gate-timeout-sec", "9",
    ]))
    .unwrap();
    let config = load_config(&args, &dir).unwrap().unwrap();
    assert_eq!(config.path, cfg_path);
    let plan = build_plan(&args, Some(&config), &ctx(&dir)).unwrap();

    assert_eq!(plan.config_path.as_deref(), Some(cfg_path.as_path()));
    assert_eq!(plan.game_root, game);
    assert_eq!(plan.launch.program, "game/start.exe");
    assert_eq!(plan.launch.args, ["-windowed", "-borderless"]);
    assert_eq!(plan.process_name.as_deref(), Some("Game.exe"));
    assert_eq!(plan.artifact, dir.join("built.dll"));
    assert!(!plan.build);
    assert_eq!((plan.timeouts.ipc_sec, plan.timeouts.gate_sec), (77, 9));
    assert!(plan.warnings.is_empty(), "{:?}", plan.warnings);

    // `--launch` replaces the whole config command, arguments included.
    let args = parse_cycle_args(&strings(&[
        "cycle", "--config", "live-cycle.toml", "--no-build", "--launch", "other.exe",
    ]))
    .unwrap();
    let plan = build_plan(&args, Some(&config), &ctx(&dir)).unwrap();
    assert_eq!((plan.launch.program.as_str(), plan.launch.args.len()), ("other.exe", 0));

    // Typos in the file are errors, and so is an explicit config that does not exist.
    fs::write(&cfg_path, "game_rot = \"game\"\n").unwrap();
    assert!(load_config(&args, &dir).unwrap_err().contains("game_rot"));
    fs::remove_file(&cfg_path).unwrap();
    assert!(load_config(&args, &dir).unwrap_err().contains("failed to read config"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn build_plan_rejects_online_flags_bad_destinations_and_missing_inputs() {
    let dir = temp_dir("plan_reject");
    let game = dir.join("game");
    fs::create_dir_all(&game).unwrap();
    fs::write(dir.join("Cargo.toml"), "[workspace]\n").unwrap();
    let base = ["cycle", "--game-root", "game", "--launch", "start.exe"];
    let plan_with = |extra: &[&str]| {
        let mut all = base.to_vec();
        all.extend_from_slice(extra);
        build_plan(&parse_cycle_args(&strings(&all)).unwrap(), None, &ctx(&dir))
    };
    assert!(plan_with(&[]).is_ok());

    // Every flag the runtime gate knows, in any case, as an extra argument.
    for flag in FORBIDDEN_ONLINE_FLAGS {
        for spelled in [flag.to_string(), flag.to_ascii_uppercase()] {
            let errors = plan_with(&["--launch-arg", &spelled]).unwrap_err();
            assert_eq!(errors.len(), 1, "{spelled}");
            assert_eq!(errors[0].code, "E0983", "{spelled}");
            assert!(errors[0].message.contains(&spelled), "{}", errors[0].message);
        }
    }
    // ...and smuggled inside the program string or a combined argument.
    let args = parse_cycle_args(&strings(&[
        "cycle", "--game-root", "game", "--launch", "start.exe -online",
    ]))
    .unwrap();
    assert_eq!(build_plan(&args, None, &ctx(&dir)).unwrap_err()[0].code, "E0983");
    assert_eq!(plan_with(&["--launch-arg", "-windowed -multiplayer"]).unwrap_err()[0].code, "E0983");

    let mut bad_dests = vec!["../Backlot.asi", "Backlot/../../x.asi", "Backlot/Backlot.dll", "/abs/x.asi"];
    if cfg!(windows) {
        bad_dests.push("C:/Windows/x.asi");
    }
    for dest in bad_dests {
        let errors = plan_with(&["--asi-dest", dest]).unwrap_err();
        assert_eq!(errors[0].field.as_deref(), Some("asi_dest"), "{dest}");
    }
    let errors = plan_with(&["--no-build"]).unwrap_err();
    assert_eq!(errors[0].field.as_deref(), Some("artifact"));
    let errors = plan_with(&["--repeat", "0"]).unwrap_err();
    assert_eq!(errors[0].field.as_deref(), Some("repeat"));
    let errors = plan_with(&["--process-name", "Game.exe\" /FI \"x"]).unwrap_err();
    assert_eq!(errors[0].field.as_deref(), Some("process_name"));
    let errors = plan_with(&["--repo-root", "game"]).unwrap_err();
    assert_eq!(errors[0].field.as_deref(), Some("repo_root"));
    let args = parse_cycle_args(&strings(&[
        "cycle", "--game-root", "no-such-dir", "--launch", "start.exe",
    ]))
    .unwrap();
    let errors = build_plan(&args, None, &ctx(&dir)).unwrap_err();
    assert_eq!(errors[0].field.as_deref(), Some("game_root"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn online_flag_detection_is_strict_for_flags_and_quiet_for_paths() {
    for token in [
        "-online",
        "--online",
        "-MULTIPLAYER",
        "--multiplayer",
        "-gtaonline",
        "-rdronline",
        "-scOnlineOnly",
        "\"-online\"",
        "-online=1",
        "/online",
        "/rdronline",
        "-StraightIntoOnline",
        "steam://run/0//-online/",
    ] {
        assert!(token_is_online_flag(token), "{token} should be refused");
    }
    for token in [
        "-windowed",
        "-scOfflineOnly",
        "-offline",
        "D:\\Games\\Red-Dead-Online\\RDR2.exe",
        "D:/Games/Online/RDR2.exe",
        "/Games/online/start.exe",
        "online",
        "steam://rungameid/0",
        "",
    ] {
        assert!(!token_is_online_flag(token), "{token} should be allowed");
    }
    let launch = LaunchSpec {
        program: "D:\\Red Dead Online Tools\\start.exe".into(),
        args: vec!["-windowed".into(), "-width 1280 --multiplayer".into()],
        cwd: None,
    };
    assert_eq!(find_forbidden_online_flag(&launch).as_deref(), Some("--multiplayer"));
}

// --- real filesystem / process primitives ------------------------------------------------------

#[test]
fn deploy_replaces_atomically_with_backup_and_never_writes_outside_the_game_root() {
    let dir = temp_dir("deploy");
    let game = dir.join("game");
    fs::create_dir_all(&game).unwrap();
    let artifact = dir.join("backlot_asi.dll");
    let dest = game.join("Backlot").join("Backlot.asi");
    let mut env = RealEnv::new();

    // First deploy: creates `Backlot/`, nothing to back up.
    fs::write(&artifact, b"build-1").unwrap();
    let first = env.deploy(&game, &artifact, &dest).unwrap();
    assert_eq!((first.bytes, first.unchanged, first.backup.clone()), (7, false, None));
    assert_eq!(fs::read(&dest).unwrap(), b"build-1");

    // Same bytes again: not rewritten, no backup churn.
    let same = env.deploy(&game, &artifact, &dest).unwrap();
    assert!(same.unchanged && same.backup.is_none());
    assert!(!game.join("Backlot").join("Backlot.asi.bak").exists());

    // New build: the previous module is kept as `.bak`, no temp files are left behind.
    fs::write(&artifact, b"build-2!").unwrap();
    let second = env.deploy(&game, &artifact, &dest).unwrap();
    let backup = game.join("Backlot").join("Backlot.asi.bak");
    assert_eq!(second.backup.as_deref(), Some(backup.as_path()));
    assert_eq!(fs::read(&dest).unwrap(), b"build-2!");
    assert_eq!(fs::read(&backup).unwrap(), b"build-1");
    let mut names: Vec<_> = fs::read_dir(game.join("Backlot"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["Backlot.asi", "Backlot.asi.bak"]);

    // Outside the game root: refused before any byte is written.
    let outside = dir.join("elsewhere").join("Backlot.asi");
    let err = env.deploy(&game, &artifact, &outside).unwrap_err();
    assert!(err.contains("outside the game root"), "{err}");
    assert!(!dir.join("elsewhere").exists());
    let sneaky = game.join("Backlot").join("..").join("..").join("Backlot.asi");
    assert!(check_deploy_target(&game, &sneaky).is_err());
    assert!(check_deploy_target(&game, &game).is_err());
    assert!(!dir.join("Backlot.asi").exists());

    // A missing or empty artifact fails without touching the deployed module.
    fs::write(&artifact, b"").unwrap();
    assert!(env.deploy(&game, &artifact, &dest).unwrap_err().contains("is empty"));
    fs::remove_file(&artifact).unwrap();
    assert!(env.deploy(&game, &artifact, &dest).unwrap_err().contains("cannot read"));
    assert_eq!(fs::read(&dest).unwrap(), b"build-2!");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn real_env_writes_reports_and_lists_screenshots() {
    let dir = temp_dir("report");
    let mut env = RealEnv::new();
    let report = dir.join("run-1").join("cycle-001").join("report.json");
    env.write_report(&report, "{\"ok\":true}").unwrap();
    assert_eq!(fs::read_to_string(&report).unwrap(), "{\"ok\":true}");

    let shots = dir.join("shots");
    fs::create_dir_all(&shots).unwrap();
    fs::write(shots.join("frame_0001.PNG"), b"p").unwrap();
    fs::write(shots.join("frame_0000.png"), b"p").unwrap();
    fs::write(shots.join("notes.txt"), b"t").unwrap();
    assert_eq!(
        env.list_png_files(&shots),
        [shots.join("frame_0000.png"), shots.join("frame_0001.PNG")]
    );
    assert!(env.list_png_files(&dir.join("missing")).is_empty());

    let log = dir.join("backlot.log");
    fs::write(&log, "a\nb\nc\n").unwrap();
    fs::write(&log, "old-1\nold-2\n").unwrap();
    let offset = env.log_len(&log);
    assert_eq!(offset, 12);
    assert_eq!(env.log_len(&dir.join("none.log")), 0);
    // Nothing written since the offset: an empty tail, not the previous session's lines.
    assert_eq!(env.read_log_tail(&log, offset, 2), Some(Vec::new()));
    fs::write(&log, "old-1\nold-2\na\nb\nc\n").unwrap();
    assert_eq!(env.read_log_tail(&log, offset, 2), Some(vec!["b".to_string(), "c".to_string()]));
    assert_eq!(env.read_log_tail(&log, offset, 9).map(|t| t.len()), Some(3));
    // Rotated (shorter than the offset): the whole new file belongs to this cycle.
    fs::write(&log, "new\n").unwrap();
    assert_eq!(env.read_log_tail(&log, offset, 9), Some(vec!["new".to_string()]));
    assert_eq!(env.read_log_tail(&dir.join("none.log"), 0, 2), None);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn tasklist_csv_rows_yield_pids_and_notices_are_ignored() {
    let csv = "\"Game.exe\",\"4242\",\"Console\",\"1\",\"2,345,678 K\"\r\n\"Game.exe\",\"77\",\"Console\",\"1\",\"12 K\"\r\n";
    assert_eq!(parse_tasklist_csv_pids(csv), [4242, 77]);
    assert!(parse_tasklist_csv_pids(
        "INFO: No tasks are running which match the specified criteria.\r\n"
    )
    .is_empty());
    assert!(parse_tasklist_csv_pids("").is_empty());
}

#[cfg(windows)]
#[test]
fn real_env_process_queries_see_this_test_process_and_not_a_missing_image() {
    let mut env = RealEnv::new();
    assert_eq!(env.pid_alive(std::process::id()), Ok(true));
    let none = env.pids_by_image("backlot-no-such-image.exe").unwrap();
    assert!(none.is_empty(), "{none:?}");
}
