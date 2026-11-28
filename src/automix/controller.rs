//! Control-plane coordinator (`AutoMixController`) owned by the `"audio"` thread.
//!
//! Instantiated ONLY when experimental dual-deck mode is enabled (`YTM_AUTOMIX_DEV`).
//! Coordinates:
//! - Two bounded, reusable `DecodeWorker`s (`automix-dec-a`, `automix-dec-b`).
//! - Preallocated bounded SPSC PCM ring buffers (~3-4 s per deck).
//! - `TransitionStateMachine` (strict generation checking & exactly-once commit).
//! - Sample-accurate transition arming on `DualDeckMixer`'s `SharedClock`.
//! - Non-RT deferred destruction of retired `PcmConsumer`s.
//! - Cooperative cancellation of obsolete decode workers & upstream `stream::Shared` buffers.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::audio::AudioStatus;
use crate::stream::Shared;

use super::analysis::{AnalysisWorker, FeatureTimeline, PlaybackProtectionMonitor};
use super::buffer::pcm_ring;
use super::deck::DeckControl;
use super::decoder::{BoxedAudioSource, DecodeJob, DecodeWorker};
use super::diagnostics::{AutoMixDiagnostics, DiagnosticsSnapshot};
use super::mixer::{DualDeckMixer, MixerChannels, MixerCmd, MixerEvent};
use super::transition::{StateEvent, StepOutcome, TransitionState, TransitionStateMachine};
use super::{AudioFormat, CancelReason, DeckId, DevConfig, TransitionEvent, TransitionSchedule};

/// Control-plane events returned to `audio::run` after polling the dual-deck engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControllerNotice {
    TransitionStarted { out_generation: u64, in_generation: u64 },
    TransitionCommitted { generation: u64, duration_ms: u64, stream_ms: u64 },
    TransitionCompleted { generation: u64 },
    TransitionCancelled { out_generation: u64, in_generation: u64, reason: CancelReason },
    Finished { generation: u64 },
    Interrupted { generation: u64, at_ms: u64 },
    Error { generation: u64 },
}

/// Non-RT owner of the dual-deck subsystem. Lives on the `"audio"` thread (or test harness).
pub struct AutoMixController {
    config: DevConfig,
    format: AudioFormat,
    capacity_frames: usize,
    workers: [DecodeWorker; 2],
    /// Maps logical Primary -> physical worker slot index (flips on every deck rotation!).
    primary_worker: usize,
    primary: DeckControl,
    secondary: DeckControl,
    sm: TransitionStateMachine,
    channels: MixerChannels,
    armed_schedule: Option<TransitionSchedule>,
    armed_plan: Option<crate::automix::planner::types::TransitionPlan>,
    last_diag_log: Instant,
    analysis_worker: Option<AnalysisWorker>,
    secondary_pcm_ready_logged: bool,
}

impl AutoMixController {
    /// Construct the dual-deck controller and its paired real-time `DualDeckMixer` source.
    /// Caller attaches the returned `DualDeckMixer` to `output.mixer` upstream of `Bridge`.
    pub fn new(config: DevConfig, format: AudioFormat, upstream_status: Option<Arc<AudioStatus>>) -> (Self, DualDeckMixer) {
        let diagnostics = Arc::new(AutoMixDiagnostics::new());
        let (mixer, channels) = DualDeckMixer::new(format, upstream_status, diagnostics.clone(), config.log_diagnostics);
        let capacity_frames = format.frames_for_duration(Duration::from_millis(config.buffer_ms as u64)).max(1024) as usize;

        let worker_a = DecodeWorker::spawn("automix-dec-a", diagnostics.clone());
        let worker_b = DecodeWorker::spawn("automix-dec-b", diagnostics);
        let analysis_worker = Some(AnalysisWorker::new(PlaybackProtectionMonitor::for_capacity(config.buffer_ms as usize)));

        let controller = Self {
            config,
            format,
            capacity_frames,
            workers: [worker_a, worker_b],
            primary_worker: 0,
            primary: DeckControl::empty(DeckId::A),
            secondary: DeckControl::empty(DeckId::B),
            sm: TransitionStateMachine::new(true),
            channels,
            armed_schedule: None,
            armed_plan: None,
            last_diag_log: Instant::now(),
            analysis_worker,
            secondary_pcm_ready_logged: false,
        };
        (controller, mixer)
    }

    pub const fn config(&self) -> DevConfig {
        self.config
    }

    pub const fn format(&self) -> AudioFormat {
        self.format
    }

    pub const fn state(&self) -> TransitionState {
        self.sm.state()
    }

    pub const fn primary_generation(&self) -> u64 {
        self.primary.generation
    }

    pub const fn secondary_generation(&self) -> u64 {
        self.secondary.generation
    }

    pub fn primary_shared(&self) -> Option<Arc<Shared>> {
        self.primary.shared.clone()
    }

    pub fn secondary_shared(&self) -> Option<Arc<Shared>> {
        self.secondary.shared.clone()
    }

    pub fn is_committed(&self) -> bool {
        self.sm.state() == TransitionState::Committed
    }

    /// Source position of whichever deck currently owns playback (`secondary` once
    /// `TransitionCommitted` fires, otherwise `primary`).
    pub fn active_source_ms(&self) -> u64 {
        self.channels.clock_telemetry.active_source_ms()
    }

    pub fn primary_source_ms(&self) -> u64 {
        self.channels.clock_telemetry.primary_source_ms()
    }

    pub fn primary_buffer_occupancy_frames(&self) -> usize {
        self.primary.meta.as_ref().map_or(0, |m| m.occupancy_frames())
    }

    pub fn secondary_buffer_occupancy_frames(&self) -> usize {
        self.secondary.meta.as_ref().map_or(0, |m| m.occupancy_frames())
    }

    pub fn rendered_frames(&self) -> u64 {
        self.channels.clock_telemetry.rendered_frames()
    }

    pub fn primary_timeline(&self) -> Option<Arc<FeatureTimeline>> {
        self.primary.timeline.clone()
    }

    pub fn secondary_timeline(&self) -> Option<Arc<FeatureTimeline>> {
        self.secondary.timeline.clone()
    }

    pub fn analysis_worker(&self) -> Option<&AnalysisWorker> {
        self.analysis_worker.as_ref()
    }

    pub fn set_output_latency_ms(&self, ms: u32) {
        self.channels.clock_telemetry.set_output_latency_ms(ms);
    }

    pub fn diagnostics(&self) -> DiagnosticsSnapshot {
        self.channels.diagnostics.snapshot()
    }

    pub fn set_volume(&self, v: f32) {
        self.channels.volume_bits.store(v.clamp(0.0, 2.0).to_bits(), Ordering::Relaxed);
        let _ = self.channels.cmd_tx.send(MixerCmd::SetVolume(v));
    }

    pub fn set_norm_gain(&self, generation: u64, gain: f32) {
        let _ = self.channels.cmd_tx.send(MixerCmd::SetNormGain { generation, gain });
    }

    pub fn set_paused(&mut self, paused: bool, instant: bool) {
        let ev = if paused { StateEvent::Pause } else { StateEvent::Resume };
        let _ = self.sm.apply(ev);
        let _ = self.channels.cmd_tx.send(MixerCmd::SetPaused { paused, instant });
    }

    pub fn on_device_lost(&mut self) {
        let _ = self.sm.apply(StateEvent::DeviceLost);
        self.cancel_secondary(CancelReason::DeviceLost);
    }

    pub fn on_destination_changed(&mut self) {
        let _ = self.sm.apply(StateEvent::DestinationChanged);
    }

    pub fn on_speed_changed(&mut self, speed: f32) {
        let speed_milli = (speed * 1000.0).round() as u32;
        if matches!(self.sm.apply(StateEvent::SpeedChanged { speed_milli }), StepOutcome::Accepted { .. }) {
            self.cancel_secondary(CancelReason::Disabled);
        }
    }

    /// Reclaim any retired `PcmConsumer`s sent from the RT thread so ring buffers are always
    /// deallocated off the audio callback.
    pub fn reclaim_dropped(&self) {
        while let Ok(consumer) = self.channels.drop_rx.try_recv() {
            drop(consumer);
        }
    }

    /// Start playing a new primary track on Deck A, cancelling any previous primary & secondary tracks.
    #[allow(clippy::too_many_arguments)]
    pub fn start_primary(
        &mut self,
        generation: u64,
        source: BoxedAudioSource,
        shared: Option<Arc<Shared>>,
        start_source_ms: u64,
        duration_ms: u64,
        norm_gain: f32,
        seekable: bool,
    ) {
        self.reclaim_dropped();
        let src_format = AudioFormat::new(source.sample_rate().get(), source.channels().get());

        // Cancel existing secondary & primary decode jobs before loading the new primary.
        self.secondary.cancel_and_clear(shared.as_ref());
        self.primary.cancel_and_clear(shared.as_ref());
        self.armed_schedule = None;
        self.armed_plan = None;

        let _ = self.sm.apply(StateEvent::Play { generation });

        let (producer, consumer, meta) = pcm_ring(generation, self.format, self.capacity_frames);
        let cancel = Arc::new(AtomicBool::new(false));
        let job = DecodeJob { generation, source, producer, target_format: self.format, cancel: cancel.clone() };
        let _ = self.workers[self.primary_worker].submit(job);

        self.primary.generation = generation;
        self.primary.shared = shared.clone();
        self.primary.cancel_flag = Some(cancel.clone());
        self.primary.meta = Some(meta);
        self.primary.duration_ms = duration_ms;
        self.primary.fallback_duration_ms = duration_ms;
        self.primary.seekable = seekable;

        log::info!("automix: [PRIMARY_DECK_READY] gen={}, duration={}ms, start_pos={}ms", generation, duration_ms, start_source_ms);

        if !self.config.force_fixed
            && let Some(worker) = &self.analysis_worker
            && let Some(s) = shared.as_ref()
        {
            spawn_analysis_feeder(
                worker.sender(),
                generation,
                s.clone(),
                cancel,
                FeederRole::Outgoing { start_source_ms, duration_ms },
            );
        }

        let _ = self.channels.cmd_tx.send(MixerCmd::LoadPrimary {
            generation,
            consumer,
            source_format: src_format,
            start_source_ms,
            duration_ms,
            norm_gain,
        });
    }

    /// Stage the next track on Deck B (background decoding + bounded PCM ring buffer)
    /// and schedule a sample-accurate transition anchored to the shared output-frame clock.
    #[allow(clippy::too_many_arguments)]
    pub fn stage_secondary(
        &mut self,
        after_generation: u64,
        generation: u64,
        source: BoxedAudioSource,
        shared: Option<Arc<Shared>>,
        fallback_duration_ms: u64,
        norm_gain: f32,
        explicit_schedule: Option<TransitionSchedule>,
    ) -> bool {
        self.reclaim_dropped();
        if after_generation != self.primary.generation || generation == 0 {
            self.channels.diagnostics.stale_events_rejected.fetch_add(1, Ordering::Relaxed);
            if let Some(s) = shared
                && self.primary.shared.as_ref().is_none_or(|p| !Arc::ptr_eq(p, &s))
            {
                s.cancel();
            }
            return false;
        }

        // Cancel any previously staged secondary track cleanly.
        self.secondary.cancel_and_clear(self.primary.shared.as_ref());
        self.armed_schedule = None;
        self.armed_plan = None;
        self.secondary_pcm_ready_logged = false;

        if !matches!(self.sm.apply(StateEvent::BeginPrepareNext { after_gen: after_generation, next_gen: generation }), StepOutcome::Accepted { .. }) {
            self.channels.diagnostics.stale_events_rejected.fetch_add(1, Ordering::Relaxed);
            return false;
        }

        let src_format = AudioFormat::new(source.sample_rate().get(), source.channels().get());
        let (producer, consumer, meta) = pcm_ring(generation, self.format, self.capacity_frames);
        let cancel = Arc::new(AtomicBool::new(false));
        let secondary_worker = 1 - self.primary_worker;
        let job = DecodeJob { generation, source, producer, target_format: self.format, cancel: cancel.clone() };
        if self.workers[secondary_worker].submit(job).is_err() {
            let _ = self.sm.apply(StateEvent::NextFailed { after_gen: after_generation, next_gen: generation });
            return false;
        }

        let dur_ms = shared.as_ref().map_or(fallback_duration_ms, |s| if s.duration_ms > 0 { s.duration_ms } else { fallback_duration_ms });
        self.secondary.generation = generation;
        self.secondary.shared = shared.clone();
        self.secondary.cancel_flag = Some(cancel.clone());
        self.secondary.meta = Some(meta);
        self.secondary.duration_ms = dur_ms;
        self.secondary.fallback_duration_ms = fallback_duration_ms;
        self.secondary.seekable = false;

        if !self.config.force_fixed
            && let Some(worker) = &self.analysis_worker
            && let Some(s) = shared.as_ref()
        {
            spawn_analysis_feeder(
                worker.sender(),
                generation,
                s.clone(),
                cancel,
                FeederRole::Incoming { duration_ms: dur_ms },
            );
        }

        let _ = self.channels.cmd_tx.send(MixerCmd::LoadSecondary {
            generation,
            consumer,
            source_format: src_format,
            start_source_ms: 0,
            duration_ms: dur_ms,
            norm_gain,
        });

        log::info!("automix: [SECONDARY_DECK_STAGED] gen={} behind gen={}, fallback_dur={}ms", generation, after_generation, dur_ms);

        let _ = self.sm.apply(StateEvent::NextReady { after_gen: after_generation, next_gen: generation });

        // Compute sample-accurate schedule on the shared output-frame clock.
        let (schedule, plan) = if let Some(sched) = explicit_schedule {
            (Some(sched), None)
        } else if let Some((sched, plan)) = self.compute_intelligent_schedule(after_generation, generation) {
            (Some(sched), Some(plan))
        } else {
            (self.compute_default_schedule(after_generation, generation), None)
        };

        if let Some(sched) = schedule
            && matches!(self.sm.apply(StateEvent::ArmTransition(sched)), StepOutcome::Accepted { .. })
        {
            self.armed_schedule = Some(sched);
            self.armed_plan = plan.clone();
            if let Some(p) = &plan {
                log::info!(
                    "automix: [TRANSITION_ARMED Mode C] {}->{}: style={}, dur={:.2}s, start_frame={}, score={:.2}",
                    after_generation,
                    generation,
                    p.style.as_str(),
                    p.duration_secs,
                    sched.start_frame,
                    p.scores.overall_score
                );
            }
            let _ = self.channels.cmd_tx.send(MixerCmd::ArmTransition(sched));
        }
        true
    }

    /// Access the armed intelligent transition plan if one was generated by the planner.
    pub fn armed_plan(&self) -> Option<&crate::automix::planner::types::TransitionPlan> {
        self.armed_plan.as_ref()
    }

    /// Attempt to re-plan with newly arrived musical analysis before transition start frame.
    ///
    /// Progressive replacement policy (Phase 6.2):
    /// 1. Never modify an already-executing (`Transitioning`/`Committed`) or imminent transition.
    /// 2. Re-evaluate the incumbent plan using the SAME new feature set as candidate plans.
    /// 3. Allow immediate safety-critical fallback if incumbent becomes infeasible or buffer starves.
    /// 4. Allow musically justified replacement (including shorter fade or GaplessHandoff) when new
    ///    evidence establishes the incumbent is musically unsuitable (`score < 0.50`).
    /// 5. Apply replacement hysteresis (`+0.04`) between healthy feasible plans to prevent thrashing.
    pub fn try_replan_intelligent_schedule(&mut self) -> bool {
        if self.config.force_fixed {
            return false;
        }
        // Protect already executing transitions (only safe cancellation may interrupt active overlap)
        if matches!(self.sm.state(), TransitionState::Transitioning | TransitionState::Committed) {
            log::debug!("automix: [PLAN_RETAINED] Transition already executing ({:?})", self.sm.state());
            return false;
        }
        let out_gen = self.primary.generation;
        let in_gen = self.secondary.generation;
        if out_gen == 0 || in_gen == 0 {
            return false;
        }
        let cur_clock = self.rendered_frames();
        if let Some(armed) = &self.armed_schedule {
            // Require at least 150ms headroom before transition start to safely replace
            let margin = self.format.frames_for_duration(Duration::from_millis(150));
            if cur_clock + margin >= armed.start_frame {
                log::debug!("automix: [PLAN_RETAINED] Past replan margin (clock={}, start={})", cur_clock, armed.start_frame);
                return false;
            }
        }

        let Some(ctx) = self.build_transition_context(out_gen, in_gen) else {
            return false;
        };
        let planner = crate::automix::planner::TransitionPlanner::new();
        let candidate = planner.plan(&ctx);
        if !candidate.is_currently_executable() || candidate.output_duration_frames == 0 {
            return false;
        }

        let replacement_reason = if let Some(incumbent) = &self.armed_plan {
            // Re-evaluate incumbent under the EXACT SAME new feature context!
            let reeval = planner.reevaluate_plan(incumbent, &ctx);
            let inc_score = reeval.scores.overall_score;
            let cand_score = candidate.scores.overall_score;
            let safety_override = reeval.scores.feasibility_score < 0.50
                || matches!(ctx.buffer_health, crate::automix::planner::context::BufferHealth::Starved);
            let incumbent_unsuitable = inc_score < 0.50 && cand_score > inc_score + 0.02;
            let hysteresis_met = cand_score >= inc_score + 0.04;

            if !safety_override && !incumbent_unsuitable && !hysteresis_met {
                log::info!(
                    "automix: [PLAN_RETAINED] Incumbent {} re-evaluated score={:.2} (was {:.2}) retained over candidate {} (score={:.2}; hysteresis +0.04)",
                    reeval.style.as_str(),
                    inc_score,
                    incumbent.scores.overall_score,
                    candidate.style.as_str(),
                    cand_score
                );
                // Refresh incumbent metadata/scores with new evidence without disturbing armed schedule
                self.armed_plan = Some(reeval);
                return false;
            }

            if safety_override {
                format!("Safety override: incumbent {} infeasible/starved -> {} (score={:.2})", reeval.style.as_str(), candidate.style.as_str(), cand_score)
            } else if incumbent_unsuitable {
                format!("Incumbent {} became unsuitable under new evidence (reeval={:.2}) -> {} (score={:.2})", reeval.style.as_str(), inc_score, candidate.style.as_str(), cand_score)
            } else {
                format!("Upgraded {} (reeval={:.2}) -> {} (score={:.2})", reeval.style.as_str(), inc_score, candidate.style.as_str(), cand_score)
            }
        } else {
            "Initial intelligent plan armed".to_string()
        };

        let new_sched = candidate.to_schedule();
        Self::log_detailed_decision(&ctx, &candidate, &replacement_reason);

        if matches!(self.sm.apply(StateEvent::ArmTransition(new_sched)), StepOutcome::Accepted { .. }) {
            self.armed_schedule = Some(new_sched);
            self.armed_plan = Some(candidate);
            let _ = self.channels.cmd_tx.send(MixerCmd::ArmTransition(new_sched));
            return true;
        }
        false
    }

    fn build_transition_context(
        &self,
        out_gen: u64,
        in_gen: u64,
    ) -> Option<crate::automix::planner::context::TransitionContext> {
        if self.config.force_fixed {
            return None;
        }
        if self.primary.timeline.is_none() && self.secondary.timeline.is_none() {
            return None;
        }

        let out_dur_ms = self.primary.duration_ms;
        if out_dur_ms == 0 {
            return None;
        }
        let in_dur_ms = self.secondary.duration_ms;
        let cur_pos_ms = self.primary_source_ms();
        let remaining_ms = out_dur_ms.saturating_sub(cur_pos_ms);

        let buf_frames = self.primary_buffer_occupancy_frames();
        let buffer_health = if buf_frames < 2048 {
            crate::automix::planner::context::BufferHealth::Starved
        } else if buf_frames < 8192 {
            crate::automix::planner::context::BufferHealth::Marginal
        } else {
            crate::automix::planner::context::BufferHealth::Healthy
        };

        Some(crate::automix::planner::context::TransitionContext {
            outgoing_generation: out_gen,
            incoming_generation: in_gen,
            outgoing_duration_ms: out_dur_ms,
            incoming_duration_ms: in_dur_ms,
            current_outgoing_source_ms: cur_pos_ms,
            current_output_frame: self.rendered_frames(),
            sample_rate: self.format.sample_rate,
            channels: self.format.channels,
            outgoing_timeline: self.primary.timeline.clone(),
            incoming_timeline: self.secondary.timeline.clone(),
            buffer_health,
            available_prep_time_ms: remaining_ms,
            supported_capabilities: crate::automix::planner::styles::ExecutionCapabilities::phase1_5_baseline(),
            search_budget: crate::automix::planner::context::SearchBudget::Standard,
        })
    }

    /// Structured off-callback developer diagnostic log for an armed intelligent transition plan.
    fn log_detailed_decision(
        ctx: &crate::automix::planner::context::TransitionContext,
        plan: &crate::automix::planner::types::TransitionPlan,
        reason: &str,
    ) {
        let out_range = ctx.outgoing_timeline.as_ref().map_or((0.0, 0.0), |t| (t.analyzed_start_secs(), t.analyzed_end_secs()));
        let in_range = ctx.incoming_timeline.as_ref().map_or((0.0, 0.0), |t| (t.analyzed_start_secs(), t.analyzed_end_secs()));
        let out_bpm = ctx.outgoing_timeline.as_ref().and_then(|t| t.rhythm()).map_or(0.0, |r| r.primary_bpm);
        let in_bpm = ctx.incoming_timeline.as_ref().and_then(|t| t.rhythm()).map_or(0.0, |r| r.primary_bpm);
        let out_exit = ctx.outgoing_timeline.as_ref().and_then(|t| t.vocals()).and_then(|v| v.final_exit.as_ref()).map_or(-1.0, |e| e.timestamp_secs);
        let in_entry = ctx.incoming_timeline.as_ref().and_then(|t| t.vocals()).and_then(|v| v.first_main_entry.as_ref().or(v.first_entry.as_ref())).map_or(-1.0, |e| e.timestamp_secs);
        let out_key = ctx.outgoing_timeline.as_ref().and_then(|t| t.harmony()).and_then(|h| h.camelot_code.as_deref()).unwrap_or("?");
        let in_key = ctx.incoming_timeline.as_ref().and_then(|t| t.harmony()).and_then(|h| h.camelot_code.as_deref()).unwrap_or("?");

        log::info!(
            "automix: [TRANSITION_ARMED Mode C] {}->{}: style={}, dur={:.2}s, out=[{:.2}..{:.2}s], in=[{:.2}..{:.2}s], frame={}, score={:.2} (conf={:.2}) | cov=[out:{:.1}..{:.1}s, in:{:.1}..{:.1}s] | rhythm=[bpm:{:.1}->{:.1}, err:{:.3}s, drift:{:.2}b] | vocals=[exit:{:.1}s, entry:{:.1}s, {:?}, s={:.2}] | harm=[key:{}->{}, s={:.2}, bass={:.2}] | reason: {}",
            ctx.outgoing_generation,
            ctx.incoming_generation,
            plan.style.as_str(),
            plan.duration_secs,
            plan.outgoing_start_secs,
            plan.outgoing_end_secs,
            plan.incoming_start_secs,
            plan.incoming_end_secs,
            plan.output_start_frame,
            plan.scores.overall_score,
            plan.scores.confidence,
            out_range.0,
            out_range.1,
            in_range.0,
            in_range.1,
            out_bpm,
            in_bpm,
            plan.alignment.beat_phase_error_secs,
            plan.alignment.cumulative_drift_beats,
            out_exit,
            in_entry,
            plan.vocal_regime,
            plan.scores.vocal_score,
            out_key,
            in_key,
            plan.scores.harmonic_score,
            plan.scores.bass_score,
            reason
        );
    }

    /// Compute an intelligent transition plan and schedule using the musical feature timelines.
    fn compute_intelligent_schedule(
        &self,
        out_gen: u64,
        in_gen: u64,
    ) -> Option<(TransitionSchedule, crate::automix::planner::types::TransitionPlan)> {
        let ctx = self.build_transition_context(out_gen, in_gen)?;
        let planner = crate::automix::planner::TransitionPlanner::new();
        let plan = planner.plan(&ctx);
        if plan.is_currently_executable() && plan.output_duration_frames > 0 {
            let sched = plan.to_schedule();
            Some((sched, plan))
        } else {
            None
        }
    }

    /// Compute a development fixed-duration overlap schedule anchored to the current output clock.
    fn compute_default_schedule(&self, out_gen: u64, in_gen: u64) -> Option<TransitionSchedule> {
        let total_ms = self.primary.duration_ms;
        if total_ms == 0 {
            return None;
        }
        let overlap_ms = (self.config.overlap_ms as u64).min(total_ms / 3).max(250);
        let cur_pos_ms = self.primary_source_ms();
        let remaining_ms = total_ms.saturating_sub(cur_pos_ms);
        let sched = if remaining_ms <= overlap_ms + 250 {
            // Very close to end: start after small 100 ms buffer margin with available overlap.
            let eff_overlap = remaining_ms.saturating_sub(150).min(overlap_ms);
            if eff_overlap < 200 {
                return None;
            }
            let start_frame = self.rendered_frames().saturating_add(self.format.frames_for_duration(Duration::from_millis(100)));
            let dur_frames = self.format.frames_for_duration(Duration::from_millis(eff_overlap));
            TransitionSchedule::new(out_gen, in_gen, start_frame, dur_frames, self.config.envelope)
        } else {
            let lead_ms = remaining_ms.saturating_sub(overlap_ms);
            let start_frame = self.rendered_frames().saturating_add(self.format.frames_for_duration(Duration::from_millis(lead_ms)));
            let dur_frames = self.format.frames_for_duration(Duration::from_millis(overlap_ms));
            TransitionSchedule::new(out_gen, in_gen, start_frame, dur_frames, self.config.envelope)
        };
        log::info!(
            "automix: [TRANSITION_ARMED Mode B] Fixed crossfade: {}->{}, overlap={}ms, start_frame={}, envelope={:?}",
            out_gen,
            in_gen,
            self.format.ms_for_frames(sched.duration_frames()),
            sched.start_frame,
            sched.envelope
        );
        Some(sched)
    }

    /// Cancel any prepared/armed/active secondary track cleanly.
    pub fn cancel_secondary(&mut self, reason: CancelReason) {
        self.reclaim_dropped();
        let out_gen = self.primary.generation;
        let in_gen = self.secondary.generation;
        self.secondary.cancel_and_clear(self.primary.shared.as_ref());
        self.armed_schedule = None;
        self.armed_plan = None;
        if in_gen != 0 {
            let _ = self.sm.apply(StateEvent::TransitionCancelled { out_gen, in_gen, reason });
        }
        let _ = self.channels.cmd_tx.send(MixerCmd::CancelSecondary { reason });
    }

    /// Stop all decks cleanly (e.g., user Stop or Skip).
    pub fn stop_all(&mut self) {
        self.reclaim_dropped();
        let _ = self.sm.apply(StateEvent::SkipNext);
        self.secondary.cancel_and_clear(None);
        self.primary.cancel_and_clear(None);
        self.armed_schedule = None;
        self.armed_plan = None;
        let _ = self.channels.cmd_tx.send(MixerCmd::StopAll);
    }

    /// Drain events emitted by the RT `DualDeckMixer`, update `TransitionStateMachine` and
    /// deck ownership, reclaim dropped buffers, and return high-level notices to `audio::run`.
    pub fn poll(&mut self) -> Vec<ControllerNotice> {
        self.reclaim_dropped();

        let mut progress_items = Vec::new();
        if let Some(worker) = &self.analysis_worker {
            let fill_frames = self.primary_buffer_occupancy_frames();
            let fill_ms = self.format.ms_for_frames(fill_frames as u64) as usize;
            if self.primary.generation > 0 && !self.primary.is_eos() {
                worker.monitor().update_buffer_level(fill_ms);
            } else {
                worker.monitor().force_unthrottle();
            }

            while let Some(progress) = worker.poll_progress() {
                progress_items.push(progress);
            }
        }

        for progress in progress_items {
            if self.primary.generation == progress.job_id {
                log::info!("automix: primary timeline ready (gen {}) - lvl {:?}", progress.job_id, progress.level_completed);
                self.primary.timeline = Some(progress.timeline.clone());
                self.try_replan_intelligent_schedule();
            } else if self.secondary.generation == progress.job_id {
                log::info!("automix: secondary timeline ready (gen {}) - lvl {:?}", progress.job_id, progress.level_completed);
                self.secondary.timeline = Some(progress.timeline);
                self.try_replan_intelligent_schedule();
            }
        }

        if !self.secondary_pcm_ready_logged && self.secondary.generation > 0 && self.secondary_buffer_occupancy_frames() >= 960 {
            self.secondary_pcm_ready_logged = true;
            let occ = self.secondary_buffer_occupancy_frames();
            log::info!(
                "automix: [SECONDARY_PCM_READY] gen={}, frames={}, dur={:.2}s",
                self.secondary.generation,
                occ,
                occ as f64 / self.format.sample_rate as f64
            );
        }

        let mut out = Vec::new();
        while let Ok(ev) = self.channels.event_rx.try_recv() {
            match ev {
                MixerEvent::Transition(TransitionEvent::Started { out_generation, in_generation, frame }) => {
                    log::info!("automix: [TRANSITION_STARTED] {}->{} at frame={}", out_generation, in_generation, frame);
                    if matches!(self.sm.apply(StateEvent::TransitionStarted { out_gen: out_generation, in_gen: in_generation }), StepOutcome::Accepted { .. }) {
                        out.push(ControllerNotice::TransitionStarted { out_generation, in_generation });
                    } else {
                        self.channels.diagnostics.stale_events_rejected.fetch_add(1, Ordering::Relaxed);
                    }
                }
                MixerEvent::Transition(TransitionEvent::Committed { out_generation, in_generation, frame }) => {
                    log::info!("automix: [QUEUE_COMMITTED] {}->{} at frame={}", out_generation, in_generation, frame);
                    match self.sm.apply(StateEvent::TransitionCommitted { out_gen: out_generation, in_gen: in_generation }) {
                        StepOutcome::Accepted { .. } => {
                            let stream_ms = self.secondary.shared.as_ref().map_or(0, |s| s.duration_ms);
                            let duration_ms = if stream_ms > 0 { stream_ms } else { self.secondary.fallback_duration_ms };
                            out.push(ControllerNotice::TransitionCommitted { generation: in_generation, duration_ms, stream_ms });
                        }
                        StepOutcome::DuplicateCommitRejected | StepOutcome::StaleRejected | StepOutcome::IllegalIgnored(_) | StepOutcome::NoOp(_) => {
                            self.channels.diagnostics.stale_events_rejected.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
                MixerEvent::Transition(TransitionEvent::Completed { out_generation, in_generation, frame }) => {
                    log::info!("automix: [TRANSITION_COMPLETED] {}->{} at frame={}", out_generation, in_generation, frame);
                    if matches!(self.sm.apply(StateEvent::TransitionCompleted { out_gen: out_generation, in_gen: in_generation }), StepOutcome::Accepted { .. }) {
                        // Rotate control-plane ownership: release old Deck A resources, promote Deck B -> Deck A.
                        let keep = self.secondary.shared.clone();
                        self.primary.cancel_and_clear(keep.as_ref());
                        std::mem::swap(&mut self.primary, &mut self.secondary);
                        self.primary.id = DeckId::A;
                        self.secondary.id = DeckId::B;
                        self.primary_worker = 1 - self.primary_worker;
                        self.armed_schedule = None;
                        self.armed_plan = None;
                        self.secondary_pcm_ready_logged = false;
                        // Newly promoted primary track was previously analyzed only over its opening intro window.
                        // Trigger bounded outro-window analysis if the track extends beyond the analyzed intro!
                        if !self.config.force_fixed
                            && let Some(worker) = &self.analysis_worker
                            && let Some(s) = self.primary.shared.clone()
                            && let Some(cancel) = self.primary.cancel_flag.clone()
                        {
                            let dur_secs = self.primary.duration_ms as f32 / 1000.0;
                            let needs_outro = self.primary.timeline.as_ref().is_none_or(|t| {
                                dur_secs > 10.0 && t.analyzed_end_secs() + 5.0 < dur_secs
                            });
                            if needs_outro {
                                spawn_analysis_feeder(
                                    worker.sender(),
                                    self.primary.generation,
                                    s,
                                    cancel,
                                    FeederRole::Outgoing {
                                        start_source_ms: self.primary_source_ms(),
                                        duration_ms: self.primary.duration_ms,
                                    },
                                );
                            }
                        }
                        out.push(ControllerNotice::TransitionCompleted { generation: in_generation });
                    } else {
                        self.channels.diagnostics.stale_events_rejected.fetch_add(1, Ordering::Relaxed);
                    }
                }
                MixerEvent::Transition(TransitionEvent::Cancelled { out_generation, in_generation, reason, frame }) => {
                    log::warn!("automix: [TRANSITION_CANCELLED] {}->{} at frame={}, reason={:?}", out_generation, in_generation, frame, reason);
                    self.secondary.cancel_and_clear(self.primary.shared.as_ref());
                    self.armed_schedule = None;
                    self.armed_plan = None;
                    self.secondary_pcm_ready_logged = false;
                    let _ = self.sm.apply(StateEvent::TransitionCancelled { out_gen: out_generation, in_gen: in_generation, reason });
                    out.push(ControllerNotice::TransitionCancelled { out_generation, in_generation, reason });
                }
                MixerEvent::DeckFinished { generation, .. } => {
                    if generation == self.primary.generation {
                        let failed = self.primary.shared.as_ref().is_some_and(|s| s.failure().is_some());
                        let at_ms = self.primary_source_ms();
                        let _ = self.sm.apply(StateEvent::EndOfStream { generation });
                        self.primary.cancel_and_clear(self.secondary.shared.as_ref());
                        if failed {
                            out.push(ControllerNotice::Interrupted { generation, at_ms });
                        } else {
                            out.push(ControllerNotice::Finished { generation });
                        }
                    } else {
                        self.channels.diagnostics.stale_events_rejected.fetch_add(1, Ordering::Relaxed);
                    }
                }
                MixerEvent::DeckError { generation } => {
                    if generation == self.primary.generation {
                        let _ = self.sm.apply(StateEvent::EndOfStream { generation });
                        self.primary.cancel_and_clear(None);
                        out.push(ControllerNotice::Error { generation });
                    } else if generation == self.secondary.generation {
                        self.cancel_secondary(CancelReason::DeckBError);
                    }
                }
            }
        }
        if self.config.log_diagnostics && self.last_diag_log.elapsed() >= Duration::from_secs(2) {
            self.last_diag_log = Instant::now();
            log::info!("{}", self.diagnostics().summary_line());
        }
        out
    }

    /// Cleanly shut down the mixer and join both bounded decode workers.
    pub fn shutdown(&mut self) {
        let _ = self.sm.apply(StateEvent::Shutdown);
        self.secondary.cancel_and_clear(None);
        self.primary.cancel_and_clear(None);
        let _ = self.channels.cmd_tx.send(MixerCmd::Shutdown);
        self.reclaim_dropped();
        for w in &mut self.workers {
            w.shutdown_and_join();
        }
        self.reclaim_dropped();
    }
}

impl Drop for AutoMixController {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Determines which musical region of a track the background analysis feeder should capture.
#[derive(Clone, Copy, Debug)]
enum FeederRole {
    /// Outgoing track (Deck A): capture the ending outro window with exact absolute source offset.
    Outgoing { start_source_ms: u64, duration_ms: u64 },
    /// Incoming track (Deck B): capture the opening intro window starting at 0.0s (bounded to prefetch).
    Incoming { duration_ms: u64 },
}

/// Spawns a bounded background feeder thread to decode ONLY the relevant musical window
/// (opening window for incoming tracks, ending outro window for outgoing tracks)
/// and submit an `AnalysisJob` with exact absolute source timestamps (`source_offset_secs`).
fn spawn_analysis_feeder(
    worker_tx: crossbeam_channel::Sender<crate::automix::analysis::AnalysisJob>,
    generation: u64,
    shared: Arc<Shared>,
    cancel: Arc<AtomicBool>,
    role: FeederRole,
) {
    let _ = std::thread::Builder::new()
        .name(format!("automix-feed-{generation}"))
        .spawn(move || {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let category = crate::automix::analysis::HardwareCategory::detect();
            // Bounded window: 30s (Cat A), 45s (Cat B), 60s (Cat C) — keeps temporary PCM <= ~12-22 MiB
            let window_secs = category.analysis_window_secs().1;
            let Ok(mut dec) = crate::stream::decoder(shared.clone(), false) else {
                return;
            };
            use rodio::Source;
            let rate = dec.sample_rate().get().max(1);
            let ch = dec.channels().get().max(1);
            let ch_usize = ch as usize;
            let window_frames = (rate as f32 * window_secs).round() as usize;
            let window_samples = window_frames * ch_usize;
            let chunk_frames = 2048usize;
            let chunk_size = chunk_frames * ch_usize;
            let mut chunk = vec![0.0f32; chunk_size];

            let (samples, source_offset_secs, source_duration_secs) = match role {
                FeederRole::Incoming { duration_ms } => {
                    let dur_opt = if duration_ms > 0 { Some(duration_ms as f32 / 1000.0) } else { None };
                    let mut buf = Vec::with_capacity(window_samples.min((rate as usize) * ch_usize * 45));
                    while !cancel.load(Ordering::Relaxed) && buf.len() < window_samples {
                        let mut got = 0;
                        for s in dec.by_ref().take(chunk_size) {
                            chunk[got] = s;
                            got += 1;
                        }
                        if got == 0 {
                            break;
                        }
                        buf.extend_from_slice(&chunk[..got]);
                    }
                    (buf, 0.0f32, dur_opt)
                }
                FeederRole::Outgoing { start_source_ms, duration_ms } => {
                    let dur_secs = if duration_ms > 0 {
                        duration_ms as f32 / 1000.0
                    } else if shared.duration_ms > 0 {
                        shared.duration_ms as f32 / 1000.0
                    } else {
                        0.0
                    };
                    let dur_opt = if dur_secs > 0.0 { Some(dur_secs) } else { None };
                    let start_secs = start_source_ms as f32 / 1000.0;
                    // Desired start of ending analysis window: final `window_secs`, clamped by seek position
                    let target_start_secs = if dur_secs > window_secs + 5.0 {
                        (dur_secs - window_secs).max(start_secs)
                    } else {
                        start_secs
                    };

                    // Attempt fast direct seek first (works on Opus & seekable streams without scanning)
                    let seeked_offset = if target_start_secs > 1.0
                        && dec.try_seek(Duration::from_secs_f32(target_start_secs)).is_ok()
                    {
                        Some(target_start_secs)
                    } else {
                        None
                    };

                    if let Some(off) = seeked_offset {
                        let mut buf = Vec::with_capacity(window_samples);
                        let max_read = window_samples + (rate as usize) * ch_usize * 5;
                        while !cancel.load(Ordering::Relaxed) && buf.len() < max_read {
                            let mut got = 0;
                            for s in dec.by_ref().take(chunk_size) {
                                chunk[got] = s;
                                got += 1;
                            }
                            if got == 0 {
                                break;
                            }
                            buf.extend_from_slice(&chunk[..got]);
                        }
                        (buf, off, dur_opt)
                    } else {
                        // Sequential bounded rolling ring buffer: keeps ONLY the final `window_secs` in RAM!
                        // Cap total scan at 420s (7 min) to avoid scanning multi-hour mixes/podcasts.
                        let max_scan_frames = (rate as u64) * 420;
                        let mut ring = std::collections::VecDeque::<f32>::with_capacity(window_samples + chunk_size);
                        let mut total_frames_read: u64 = 0;

                        while !cancel.load(Ordering::Relaxed) && total_frames_read < max_scan_frames {
                            let mut got = 0;
                            for s in dec.by_ref().take(chunk_size) {
                                chunk[got] = s;
                                got += 1;
                            }
                            if got == 0 {
                                break;
                            }
                            let got_frames = got / ch_usize;
                            total_frames_read += got_frames as u64;
                            ring.extend(&chunk[..got]);
                            if ring.len() > window_samples {
                                let excess = ring.len() - window_samples;
                                ring.drain(..excess);
                            }
                        }

                        let retained_frames = (ring.len() / ch_usize) as u64;
                        let offset_frames = total_frames_read.saturating_sub(retained_frames);
                        let offset_secs = offset_frames as f32 / rate as f32;
                        let buf: Vec<f32> = ring.into();
                        (buf, offset_secs, dur_opt)
                    }
                }
            };

            if cancel.load(Ordering::Relaxed) || samples.is_empty() {
                return;
            }

            let job = crate::automix::analysis::AnalysisJob {
                job_id: generation,
                audio_samples: samples,
                channels: ch,
                sample_rate: rate,
                target_level: crate::automix::analysis::AnalysisLevel::Level2,
                deadline: crate::automix::analysis::AnalysisDeadline::with_duration(Duration::from_secs(45)),
                category,
                cancellation_token: cancel,
                source_offset_secs,
                source_duration_secs,
            };
            let _ = worker_tx.send(job);
        });
}
