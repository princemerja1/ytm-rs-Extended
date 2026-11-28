# Melodic and Psychoacoustic Compatibility Engine

## 1. Dominant Melodic Pitch Tracking (`melody.rs`)

1. **Vocal & Lead Register Extraction:** Filters spectral peaks within the $150 - 2000\text{ Hz}$ vocal and lead instrument band.
2. **Harmonic Salience & Contour:** Computes pitch class, cents offset, salience confidence, and melodic slope ($\Delta \text{cents} / \Delta t$).
3. **Consonance Scoring:** Evaluates pairwise pitch interval consonance across overlapping tracks using Western musical interval tables:
   - Perfect Unison, Octave, Perfect 5th: $1.00$
   - Major/Minor 3rd, Major/Minor 6th: $0.90$
   - Perfect 4th: $0.75$
   - Major 2nd, Minor 7th: $0.50$
   - Minor 2nd, Major 7th, Tritone: $0.15$
4. **Sustained Conflict Penalization:** Consecutive conflicting melodic frames incur non-linear penalties, avoiding prolonged auditory clashes.

---

## 2. Psychoacoustic Dissonance Evaluation (`dissonance.rs`)

Implements bounded Plomp-Levelt psychoacoustic roughness over the top $N \le 8$ spectral peaks:

For two sinusoids at frequencies $f_1 < f_2$ and amplitudes $a_1, a_2$:
$$s = \frac{0.24}{0.021 \cdot f_1 + 19}$$
$$d(f_1, f_2) = (a_1 \cdot a_2)^{0.1} \cdot \left(e^{-3.5 s (f_2 - f_1)} - e^{-5.75 s (f_2 - f_1)}\right)$$

The maximum dissonance occurs when the frequency difference is approximately $25\%$ of the critical bandwidth, capturing sensory roughness and harmonic clashing.

---

## 3. Low-Frequency Bass Compatibility (`bass.rs`)

Low frequencies ($30 - 250\text{ Hz}$) cannot tolerate simultaneous polyphonic clashes without severe phase cancellation and muddy masking:
- Detects dominant bass pitch class and low-frequency energy occupancy.
- Semitone bass collisions (minor 2nd clash) between overlapping tracks receive a severe penalty ($0.05$ score), indicating that single-deck bass isolation or swap is mandatory.
