//! Gain-weighted, context-aware vocal transition evaluation across all vocal regimes.

use crate::automix::analysis::timeline::FeatureTimeline;
use crate::automix::analysis::vocals::VocalActivityState;
use crate::automix::planner::types::VocalRegime;
use crate::automix::EnvelopeKind;

/// Detailed vocal evaluation result for a candidate transition overlap.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VocalEvaluation {
    pub regime: VocalRegime,
    pub score: f32,
    /// Gain-weighted simultaneous vocal duration in seconds.
    pub simultaneous_vocal_secs: f32,
    /// Penalty for cutting off an active outgoing vocal phrase mid-phrase [0.0, 0.5].
    pub outgoing_cutoff_penalty: f32,
    /// Penalty for loud outgoing audio/vocals colliding with incoming first main vocal entry [0.0, 0.5].
    pub incoming_entry_penalty: f32,
    /// Combined vocal evidence confidence over the overlap [0.0, 1.0].
    pub confidence: f32,
}

/// Evaluator of vocal compatibility, phrase preservation, entry timing, and clash avoidance.
pub struct VocalCompatibilityScorer;

impl VocalCompatibilityScorer {
    /// Backwards-compatible summary evaluation returning `(VocalRegime, score)`.
    pub fn evaluate(
        timeline_a: Option<&FeatureTimeline>,
        timeline_b: Option<&FeatureTimeline>,
        window_a: (f32, f32),
        window_b: (f32, f32),
    ) -> (VocalRegime, f32) {
        let ev = Self::evaluate_detailed(timeline_a, timeline_b, window_a, window_b, EnvelopeKind::EqualPower, 0.70);
        (ev.regime, ev.score)
    }

    /// Context-aware, gain-weighted vocal evaluation over `[window_a]` vs `[window_b]`.
    ///
    /// Accounts for:
    /// - Actual timeline vocal coverage (missing coverage never inflates to InstrumentalToInstrumental = 1.0)
    /// - Outgoing vocal phrase preservation (penalizes fading out mid-phrase on non-redundant material)
    /// - Repetition-aware compatible vocal overlap when outgoing window is a redundant vocal repetition
    ///   (`redundancy_confidence >= 0.50`) in compatible harmony (`harmonic_compat >= 0.65`)
    /// - Incoming first sustained main vocal entry timing (prefers blending before main vocal enters)
    /// - Gain-weighted simultaneous vocal duration modulated by local harmonic compatibility
    pub fn evaluate_detailed(
        timeline_a: Option<&FeatureTimeline>,
        timeline_b: Option<&FeatureTimeline>,
        window_a: (f32, f32),
        window_b: (f32, f32),
        envelope: EnvelopeKind,
        harmonic_compat: f32,
    ) -> VocalEvaluation {
        let outgoing_redundancy = Self::window_redundancy_confidence(timeline_a, window_a);
        Self::evaluate_detailed_with_redundancy(
            timeline_a,
            timeline_b,
            window_a,
            window_b,
            envelope,
            harmonic_compat,
            outgoing_redundancy,
        )
    }

    /// Detailed vocal evaluation with explicit outgoing repetition redundancy confidence (Phase 6.3).
    pub fn evaluate_detailed_with_redundancy(
        timeline_a: Option<&FeatureTimeline>,
        timeline_b: Option<&FeatureTimeline>,
        window_a: (f32, f32),
        window_b: (f32, f32),
        envelope: EnvelopeKind,
        harmonic_compat: f32,
        outgoing_redundancy_confidence: f32,
    ) -> VocalEvaluation {
        let (start_a, end_a) = window_a;
        let (start_b, end_b) = window_b;
        let dur = (end_a - start_a).min(end_b - start_b).max(0.01);
        let redundant_compat = outgoing_redundancy_confidence >= 0.50 && harmonic_compat >= 0.65;

        let cov_a = timeline_a.filter(|t| t.vocals().is_some()).map_or(0.0, |t| t.coverage_ratio(start_a, end_a));
        let cov_b = timeline_b.filter(|t| t.vocals().is_some()).map_or(0.0, |t| t.coverage_ratio(start_b, end_b));
        let coverage = (cov_a * cov_b).sqrt();

        if coverage < 0.35 {
            // Unanalyzed or uncovered region: never falsely classify as clean instrumental!
            return VocalEvaluation {
                regime: VocalRegime::Ambiguous,
                score: 0.55,
                simultaneous_vocal_secs: 0.0,
                outgoing_cutoff_penalty: 0.0,
                incoming_entry_penalty: 0.0,
                confidence: coverage * 0.5,
            };
        }

        let steps = ((dur / 0.25).ceil() as usize).clamp(4, 32);
        let step_dt = dur / steps as f32;

        let mut vocal_a_secs = 0.0f32;
        let mut vocal_b_secs = 0.0f32;
        let mut ambig_secs = 0.0f32;
        let mut sim_vocal_weighted_secs = 0.0f32;
        let mut sim_vocal_raw_secs = 0.0f32;

        for s in 0..steps {
            let progress = (s as f32 + 0.5) / steps as f32;
            let (g_a, g_b) = envelope.gains(progress);
            let t_a = start_a + (s as f32 + 0.5) * step_dt;
            let t_b = start_b + (s as f32 + 0.5) * step_dt;

            let st_a = Self::vocal_state_at(timeline_a, t_a);
            let st_b = Self::vocal_state_at(timeline_b, t_b);

            let va = st_a == VocalActivityState::VocalLikely;
            let vb = st_b == VocalActivityState::VocalLikely;
            if va {
                vocal_a_secs += step_dt;
            }
            if vb {
                vocal_b_secs += step_dt;
            }
            if st_a == VocalActivityState::Ambiguous || st_b == VocalActivityState::Ambiguous {
                ambig_secs += step_dt;
            }
            if va && vb {
                sim_vocal_raw_secs += step_dt;
                // Weight simultaneous vocal collision by how loud BOTH decks are at this instant
                let prominence = (g_a.min(g_b) * 2.0).clamp(0.0, 1.0);
                sim_vocal_weighted_secs += step_dt * prominence;
            }
        }

        let has_va = vocal_a_secs >= 0.25;
        let has_vb = vocal_b_secs >= 0.25;
        let ambig_frac = ambig_secs / dur;

        let regime = if has_va && has_vb {
            VocalRegime::VocalToVocal
        } else if has_va {
            VocalRegime::VocalToInstrumental
        } else if has_vb {
            VocalRegime::InstrumentalToVocal
        } else if ambig_frac > 0.60 {
            VocalRegime::Ambiguous
        } else {
            VocalRegime::InstrumentalToInstrumental
        };

        // 1. Outgoing vocal phrase preservation penalty:
        // Penalize cutting off Deck A (`end_a`) in the middle of an active vocal phrase (before it finishes).
        // When exiting during a redundant repeated vocal chorus/hook in compatible harmony,
        // relax cutoff penalty so we don't force waiting until the final repeated outro line ends.
        let mut outgoing_cutoff_penalty = 0.0f32;
        if let Some(voc_a) = timeline_a.and_then(|t| t.vocals()) {
            for phrase in &voc_a.phrases {
                if phrase.duration_secs >= 0.8
                    && phrase.start_time_secs + 0.30 < end_a
                    && end_a < phrase.end_time_secs - 0.15
                {
                    let remaining_cut = (phrase.end_time_secs - end_a).clamp(0.0, 4.0);
                    let p = (0.12 + remaining_cut * 0.08).min(0.42);
                    outgoing_cutoff_penalty = outgoing_cutoff_penalty.max(p);
                }
            }
        }
        if redundant_compat {
            let relief = (1.0 - outgoing_redundancy_confidence).clamp(0.0, 0.35);
            outgoing_cutoff_penalty *= relief;
        }

        // 2. Incoming first sustained main vocal entry timing penalty:
        // When Deck B has an instrumental intro (>= 1.2s from `start_b` before main vocal), prefer finishing
        // the transition (or having Deck A already attenuated <= 0.35 gain) before Deck B's main singing begins.
        let mut incoming_entry_penalty = 0.0f32;
        if let Some(voc_b) = timeline_b.and_then(|t| t.vocals()) {
            let main_entry = voc_b.first_main_entry.as_ref().or(voc_b.first_entry.as_ref());
            if let Some(entry) = main_entry {
                let entry_rel = entry.timestamp_secs - start_b;
                // Only apply pre-vocal intro preference if the track actually HAS an intro (>= 1.2s) from start_b
                if entry_rel >= 1.2 && entry_rel < dur {
                    let entry_progress = (entry_rel / dur).clamp(0.0, 1.0);
                    let (g_a_at_entry, _) = envelope.gains(entry_progress);
                    if g_a_at_entry > 0.35 {
                        // Deck A is still prominent when Deck B's lead vocal starts
                        let base_p = ((g_a_at_entry - 0.35) * 0.45).clamp(0.0, 0.30);
                        // Double penalty if Deck A is ALSO singing at that moment (unless redundant compatible repetition)
                        let va_at_entry =
                            Self::vocal_state_at(timeline_a, start_a + entry_rel) == VocalActivityState::VocalLikely;
                        incoming_entry_penalty = if va_at_entry && !redundant_compat {
                            (base_p + 0.18).min(0.48)
                        } else if redundant_compat {
                            base_p * 0.50
                        } else {
                            base_p
                        };
                    }
                }
            }
        }

        // 3. Base vocal regime compatibility score (smooth, harmonic-aware, gain-weighted)
        let base_score = match regime {
            VocalRegime::InstrumentalToInstrumental => 0.96,
            VocalRegime::VocalToInstrumental => {
                if redundant_compat {
                    let red_norm = ((outgoing_redundancy_confidence - 0.50) / 0.50).clamp(0.0, 1.0);
                    0.88 + 0.06 * red_norm
                } else {
                    0.88
                }
            }
            VocalRegime::InstrumentalToVocal => 0.84,
            VocalRegime::Ambiguous => 0.62,
            VocalRegime::VocalToVocal => {
                // Continuous gain-weighted vocal overlap evaluation modulated by harmonic consonance
                let harm_relief = ((harmonic_compat - 0.55).max(0.0) / 0.45) * 0.25;
                if redundant_compat {
                    // Compatible outgoing redundant vocal repetition: avoid artificial penalty while still
                    // discouraging extreme sustained lead-on-lead overlaps.
                    let red_scale = ((outgoing_redundancy_confidence - 0.50) / 0.50).clamp(0.0, 1.0);
                    let clash = (sim_vocal_weighted_secs * 0.08 + sim_vocal_raw_secs * 0.02).clamp(0.0, 0.35);
                    (0.76 + 0.06 * red_scale - clash + harm_relief * 0.75).clamp(0.42, 0.88)
                } else {
                    let clash = (sim_vocal_weighted_secs * 0.28 + sim_vocal_raw_secs * 0.06).clamp(0.0, 0.85);
                    (0.74 - clash + harm_relief).clamp(0.10, 0.82)
                }
            }
        };

        let score = (base_score - outgoing_cutoff_penalty - incoming_entry_penalty).clamp(0.08, 1.0);
        let conf_a = timeline_a.and_then(|t| t.vocals()).map_or(0.0, |v| v.confidence.overall_confidence);
        let conf_b = timeline_b.and_then(|t| t.vocals()).map_or(0.0, |v| v.confidence.overall_confidence);
        let confidence = ((conf_a * conf_b).sqrt() * coverage).clamp(0.0, 1.0);

        VocalEvaluation {
            regime,
            score,
            simultaneous_vocal_secs: sim_vocal_weighted_secs,
            outgoing_cutoff_penalty,
            incoming_entry_penalty,
            confidence,
        }
    }

    /// Extracts outgoing repetition redundancy confidence over `window_a` from `StructureAnalysis::repetition`.
    fn window_redundancy_confidence(timeline_a: Option<&FeatureTimeline>, window_a: (f32, f32)) -> f32 {
        let Some(rep) = timeline_a
            .and_then(|t| t.structure())
            .and_then(|s| s.repetition.as_ref())
        else {
            return 0.0;
        };
        let (start_a, end_a) = window_a;
        let win_dur = (end_a - start_a).max(0.01);
        let mut best_overlap = 0.0f32;
        let mut best_redundancy = 0.0f32;

        for fam in &rep.families {
            for occ in &fam.occurrences {
                if occ.occurrence_index < 2 || occ.future_unique_content_risk >= 0.45 {
                    continue;
                }
                let ov_start = start_a.max(occ.start_secs);
                let ov_end = end_a.min(occ.end_secs);
                let ov = (ov_end - ov_start).max(0.0);
                if ov > best_overlap && ov >= 0.35 * win_dur.min(occ.duration_secs().max(0.5)) {
                    best_overlap = ov;
                    best_redundancy = occ.redundancy_likelihood;
                }
            }
        }
        best_redundancy
    }

    fn vocal_state_at(timeline: Option<&FeatureTimeline>, t: f32) -> VocalActivityState {
        let Some(tl) = timeline else { return VocalActivityState::Unavailable };
        let Some(vocals) = tl.vocals() else { return VocalActivityState::Unavailable };
        if !tl.covers_time(t) {
            return VocalActivityState::Unavailable;
        }

        // Check active vocal phrases first (active singing, excluding trailing decay tail for hard collision)
        for phrase in &vocals.phrases {
            if t >= phrase.start_time_secs && t <= phrase.end_time_secs {
                return VocalActivityState::VocalLikely;
            }
            if t > phrase.end_time_secs && t <= phrase.decay_end_secs {
                return VocalActivityState::Ambiguous;
            }
        }

        // Binary-search nearest vocal activity frame
        if vocals.frames.is_empty() {
            return VocalActivityState::Unavailable;
        }
        let idx = vocals.frames.partition_point(|f| f.timestamp_secs < t);
        let nearest = if idx == 0 {
            &vocals.frames[0]
        } else if idx >= vocals.frames.len() {
            &vocals.frames[vocals.frames.len() - 1]
        } else if (vocals.frames[idx].timestamp_secs - t).abs() < (t - vocals.frames[idx - 1].timestamp_secs).abs() {
            &vocals.frames[idx]
        } else {
            &vocals.frames[idx - 1]
        };

        if (nearest.timestamp_secs - t).abs() <= 0.15 {
            nearest.state
        } else {
            VocalActivityState::Unavailable
        }
    }
}
