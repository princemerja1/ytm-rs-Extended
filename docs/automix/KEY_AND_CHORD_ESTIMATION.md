# Key and Chord Estimation Algorithms

## 1. Global & Regional Key Estimation (`key.rs`)

Key detection employs Pearson correlation coefficient matching of 12-element normalized chroma vectors against blended tonal profiles.

### 1.1 Blended Tonal Profiles
- **Krumhansl-Schmuckler (KS) Profiles:** Established cognitive hierarchy weights.
- **Temperley Profiles:** Cognitive model weights adapted for modern popular and electronic music.
- **Natural Minor Adaptation:** Classical profiles over-weight the major 7th leading tone ($G\sharp$ in A minor, index 11), causing relative major misclassification in modern electronic music that predominantly utilizes natural minor (subtonic $G\natural$, index 10). The engine boosts natural minor 7th weight ($4.20$ in KS, $3.8$ in Temperley) and scales down classical leading tone weights, achieving $r = 0.961$ on natural minor recordings.

### 1.2 Pearson Correlation Formulation
For rotated candidate chroma vector $x$ and profile template $y$:
$$r = \frac{\sum_{i=0}^{11} (x_i - \bar{x})(y_i - \bar{y})}{\sqrt{\sum_{i=0}^{11} (x_i - \bar{x})^2 \cdot \sum_{i=0}^{11} (y_i - \bar{y})^2}}$$

Key confidence is derived from the correlation of the top candidate and the separation margin to the second candidate:
$$\text{confidence} = \left(r_{\text{top}} \cdot 0.65 + \min((r_{\text{top}} - r_{\text{second}}) \cdot 3.5, 0.35)\right)$$

---

## 2. Local Chord Candidate Recognition (`chords.rs`)

Local chords are recognized at every frame or beat boundary:
- Supported chord classes: Major, Minor, Diminished, Augmented, Sus2, Sus4, Dominant 7th, Major 7th, Minor 7th, NoChord.
- Template matching evaluates binary/weighted harmonic intervals against root candidates.
- Temporal median filtering ($5$-frame window) suppresses spurious transitions.
- Bass pitch confirmation boosts candidate confidence when the detected low-frequency root matches the chord root.

---

## 3. Modulation & Regional Key Tracking (`modulation.rs`)

Tracks key stability across structural boundaries:
- Intro key (first 15–30 seconds), Outro key (last 15–30 seconds), and 16-bar sliding windows.
- Detects key shifts, relative major/minor modulations, and trucks-driver modulations (direct half-step / whole-step key lifts).
