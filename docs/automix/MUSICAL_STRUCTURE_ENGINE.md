# Native Musical Structure Intelligence Engine

## 1. Executive Summary & Design Principles

The Native Musical Structure Intelligence Engine partitions musical audio tracks into discrete functional sections (Intro, Verse, Chorus, Build-Up, Drop, Breakdown, Repeated Section, Outro) and detects structural boundary transitions with rhythmic and harmonic support.

### Architectural Invariants:
1. **$O(B)$ Bounded Memory Footprint:** Traditional music information retrieval (MIR) algorithms compute full frame-by-frame self-similarity matrices ($S \in \mathbb{R}^{N \times N}$). For a 5-minute track at 43 fps ($N = 12,900$ frames), storing $S$ as 32-bit floats consumes over **665 MiB of RAM**, completely violating Category A/B hardware budgets. The engine bypasses this by pooling features into **beat-synchronous feature vectors** ($B \approx 600$ beats for 5 minutes), reducing matrix requirements by **99.78%** ($B^2 \times 4\text{ bytes} \approx 1.4\text{ MiB}$), with localized novelty convolution computed on-the-fly in $O(B)$ space.
2. **Beat & Downbeat Metric Snapping:** Rather than producing arbitrary millisecond transition cuts, structural boundaries snap to metric measure starts (downbeats, $\pm 0.05\text{ s}$) or beats ($\pm 0.08\text{ s}$), guaranteeing musical phrase alignment during transitions.
3. **Cross-Feature Evidence Synthesis:** Synthesizes chroma profiles, broadband RMS energy, bass ratio, and vocal activity state into unified structural novelty curves.

---

## 2. Beat-Synchronous Feature Representation

When rhythmic beat tracking is available, the engine pools STFT spectral and acoustic frames across each detected beat interval $[t_{b}, t_{b+1})$ into a compact `BeatFeatureVector`:

```rust
pub struct BeatFeatureVector {
    pub timestamp_secs: f32,
    pub beat_index: usize,
    pub chroma: [f32; 12],
    pub energy: f32,
    pub bass_ratio: f32,
    pub vocal_presence: f32,
}
```

If rhythmic tracking is absent or unmetered, the engine falls back to a uniform $0.5\text{ s}$ time grid.

### Similarity Function:
Between any two beat vectors $u$ and $v$:
$$\text{Sim}(u, v) = 0.60 \cdot \text{Cosine}(\vec{c}_u, \vec{c}_v) + 0.25 \cdot \left(1.0 - \frac{|e_u - e_v|}{\max(e_u, e_v) + \epsilon}\right) + 0.15 \cdot (1.0 - |v_u - v_v|)$$

---

## 3. Structural Novelty Curve & Peak Picking

To locate structural transitions, the engine convolves the beat similarity matrix along the main diagonal with a Foote checkerboard kernel of radius $L$ (default $L = 4$ beats = 1 measure in 4/4):

$$K(u, v) = \text{sign}(u \cdot v) \quad \text{for } -L \le u, v < L$$
$$\text{Nov}_{\text{Foote}}(i) = \frac{1}{2 L^2} \sum_{u=-L}^{L-1} \sum_{v=-L}^{L-1} K(u, v) \cdot \text{Sim}(i+u, i+v)$$

The novelty curve also integrates step changes in local energy and vocal activity:
$$\Delta E(i) = |E_{\text{post}} - E_{\text{pre}}|, \quad \Delta V(i) = |V_{\text{post}} - V_{\text{pre}}|$$
$$\text{Novelty}(i) = 0.60 \cdot \text{Nov}_{\text{Foote}}(i) + 0.25 \cdot \Delta E(i) + 0.15 \cdot \Delta V(i)$$

Prominent peaks in the novelty curve are identified using local prominence thresholding ($\ge 0.10$) and non-maximum suppression with a minimum peak distance of 8 beats (2 measures).

---

## 4. Structural Boundary Snapping & Classification

Candidate peaks are refined into discrete `StructuralBoundary` structures:
- **Rhythmic Snapping:** Snaps to the nearest downbeat within $200\text{ ms}$ (setting `rhythmic_support = 1.0` and uncertainty $\pm 0.05\text{ s}$), or nearest beat within $150\text{ ms}$ (`rhythmic_support = 0.85`).
- **Vocal Alignment:** Correlates boundary timestamps with first vocal entry, final vocal exit, and phrase boundaries (`vocal_support = 0.85 - 0.95`).
- **Classification Categories:**
  - `IntroToEndOfIntro`: Early transition boundary preceding vocals or high-energy drop.
  - `BuildUpToDrop`: Transition characterized by a sharp positive energy jump ($\Delta E > +0.25$).
  - `BreakdownStart`: Transition characterized by a sharp negative energy decline ($\Delta E < -0.25$).
  - `OutroStart`: Trailing transition boundary in the final $25\%$ of track duration with declining energy.
  - `AbruptCut`: Sudden cutoff directly into silence.
  - `SectionChange`: Standard section demarcation.

---

## 5. Musical Section Categorization & Repetition Discovery

The track duration is partitioned between consecutive boundaries into `StructuralSegment` elements:
- `SegmentKind::Intro`: Initial segment before vocal entry or major drop with low-to-medium energy.
- `SegmentKind::Outro`: Concluding segment extending to track end after final vocal exit.
- `SegmentKind::HighEnergy`: Segments with energy $> 0.45$ and low vocal density ($< 0.20$).
- `SegmentKind::VocalActive`: Segments with vocal density $\ge 0.35$.
- `SegmentKind::InstrumentalBed`: Segments with vocal density $\le 0.15$ and moderate energy.
- `SegmentKind::Breakdown`: Mid-track low-energy segment ($< 0.20$).
- `SegmentKind::RepeatedSection`: Non-adjacent middle segments exhibiting pairwise chroma cosine similarity $> 0.80$ (e.g. Chorus 2 repeating Chorus 1).
- `SegmentKind::Silence`: Segments with RMS $< -60\text{ dBFS}$.
