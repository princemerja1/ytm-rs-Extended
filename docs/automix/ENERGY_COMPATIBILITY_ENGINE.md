# Energy and Dynamics Compatibility Engine

## 1. Macro and Micro Energy Trajectories (`energy.rs`)

Tracks dynamic progression across both local beat windows and structural song sections:
1. **Per-frame Energy:**
   - Root Mean Square (RMS) energy.
   - Spectral flux (temporal rate of spectral change).
   - High-Frequency Content (HFC).
2. **Trajectory Slopes:**
   - Intro build slope: Measures how rapidly energy rises from beginning.
   - Outro breakdown slope: Measures how energy declines into track exit.
   - Drop / Breakdown identification: Correlates energy drops with structural transitions.

---

## 2. Loudness Compatibility & Headroom Matching

Transition evaluation models loudness delta and peak headroom between incoming and outgoing tracks:
- **RMS Delta Penalty:** Significant differences in perceived loudness ($> 4\text{ dB}$) reduce compatibility score, requiring gain compensation.
- **Crest Factor Preservation:** Ensures compressed masters and highly dynamic masters can blend without clipping or perceived volume drops.
- **Headroom Monitoring:** Prevents transition summation from exceeding $0.0\text{ dBFS}$ before the limiter stage.

---

## 3. Frequency Band Occupancy & Congestion Risk

Monitors three critical spectral frequency zones during transition overlap:
- **Sub-bass Congestion ($20 - 100\text{ Hz}$):** Dual kicks or simultaneous sustained sub-bass lines trigger severe congestion warnings.
- **Mid-range Masking ($300 - 3000\text{ Hz}$):** Vocal and lead instrument density evaluation to prevent muddy masking.
- **High Treble Wash ($8 - 20\text{ kHz}$):** Excessive hi-hat/cymbal/reverb wash accumulation.
