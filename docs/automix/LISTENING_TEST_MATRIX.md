# YTM-RS Extended — 30-Transition Musical Listening Test Matrix
## Phase 6.1: Comprehensive Real-World Genre & Structural Test Suite

---

## 1. Test Suite Overview

This listening test matrix specifies 32 distinct real-world musical transitions across diverse genres (Bollywood, Gujarati, English Pop, EDM, Hip-Hop, Acoustic, Rock, Classical/Cinematic) and edge-case structural conditions (abrupt endings, immediate vocals, tempo deltas, beatless tracks, deliberately clashing keys).

The matrix enables the evaluator to compare:
- **Mode A (Original Upstream):** Standard gapless handoff.
- **Mode B (Fixed 5s Crossfade):** Unintelligent blind overlap.
- **Mode C (Phase 6 Intelligent AutoMix):** Beat, phrase, vocal, and harmonic adaptive blend.

> [!NOTE]
> Song titles and artist names are representative real-world selections familiar in music streaming libraries. You may substitute equivalent songs with similar musical characteristics (tempo, vocal layout, outro/intro style) from your personal playlist.

---

## 2. Test Matrix (32 Transition Pairs)

### Category I: Electronic & EDM (Steady Meter, Long Intros, Club Blends)

| # | Outgoing Track (A) | Incoming Track (B) | Musical Dynamics | Challenge & Expected AutoMix Behavior |
| :-: | :--- | :--- | :--- | :--- |
| **01** | *Strobe* — deadmau5 (128 BPM, Am) | *Titanium* — David Guetta (126 BPM, C) | Close tempo ($\Delta 2$ BPM), long outro/intro beds | **DownbeatAlignedBlend (8-bar/16-bar):** Smooth downbeat lock, seamless bass transition during low-energy breakdown. |
| **02** | *One More Time* — Daft Punk (123 BPM, D) | *Levels* — Avicii (126 BPM, C#m) | Moderate tempo ($\Delta 3$ BPM), Camelot adjacent | **PhraseAlignedBlend (4-bar):** Snaps to phrase start; avoids vocal clash with Daft Punk vocoder outro. |
| **03** | *Clarity* — Zedd (128 BPM, G#m) | *Wake Me Up* — Avicii (124 BPM, Bm) | High energy, outro vocal tail into acoustic guitar intro | **VocalAwareHandoff:** Waits for Foxes' vocal decay tail to finish before bringing in Avicii guitar intro. |
| **04** | *Faded* — Alan Walker (90 BPM, Ebm) | *Animals* — Martin Garrix (128 BPM, Fm) | Large tempo delta ($\Delta 38$ BPM) | **ShortSmoothFade or EnergyAlignedFade:** Large BPM delta prevents long blend without Phase 7 tempo-sync; clean 2-4s fade. |

---

### Category II: Bollywood & Hindi Music (Dynamic Tempo, Rich Vocals, Sitar/Strings)

| # | Outgoing Track (A) | Incoming Track (B) | Musical Dynamics | Challenge & Expected AutoMix Behavior |
| :-: | :--- | :--- | :--- | :--- |
| **05** | *Tum Hi Ho* — Arijit Singh (94 BPM, Fm) | *Kesariya* — Arijit Singh (98 BPM, C) | Acoustic romantic, prominent lead vocals | **VocalAwareHandoff:** Preserves Arijit's emotional vocal decay; blends into *Kesariya* acoustic guitar intro before vocal entry. |
| **06** | *Ghungroo* — Vishal & Shekhar (118 BPM, B) | *Nashe Si Chadh Gayi* — Arijit Singh (112 BPM, F#m) | Groovy dance pop, rhythmic percussion | **DownbeatAlignedBlend:** Locks percussion downbeats; avoids vocal collision between outro ad-libs and incoming verses. |
| **07** | *Channa Mereya* — Pritam (72 BPM, F) | *Kabira* — Tochi Raina (88 BPM, D) | Folk/Acoustic, acoustic outro into immediate vocal | **ShortSmoothFade / VocalAware:** Outgoing emotional alaap tail protected; incoming vocal entry respected. |
| **08** | *Jai Ho* — A.R. Rahman (135 BPM, F#) | *Chaiyya Chaiyya* — Sukhwinder Singh (104 BPM, D) | High-energy percussion, large tempo delta | **EnergyAlignedFade:** Fades during natural energy dip at outro without rhythm clash. |

---

### Category III: Gujarati Music (Folk, Garba, Sugam Sangeet)

| # | Outgoing Track (A) | Incoming Track (B) | Musical Dynamics | Challenge & Expected AutoMix Behavior |
| :-: | :--- | :--- | :--- | :--- |
| **09** | *Chogada* — Darshan Raval (116 BPM, D) | *Kamariya* — Darshan Raval (118 BPM, G) | Modern Garba, 6/8 and 4/4 syncopated dhol beats | **BeatAlignedBlend:** Matches dholak accents; snaps to 4-bar measure boundary cleanly. |
| **10** | *Dholida* — Sanjay Leela Bhansali (105 BPM, Am) | *Nagada Sang Dhol* — Shreya Ghoshal (120 BPM, Dm) | Dynamic orchestral Garba, heavy percussion | **PhraseAlignedBlend:** Bridges percussive outro into heavy opening nagada rolls. |
| **11** | *Vhalam Aavo Ne* — Sachin-Jigar (82 BPM, C) | *Tara Vina Shyam* — Traditional (80 BPM, G) | Sugam Sangeet / Romantic folk, subtle acoustic bed | **VocalAwareHandoff:** Pure acoustic blend; no vocal overlap; natural volume continuity. |
| **12** | *Radha Ne Shyam* — Sachin-Jigar (122 BPM, Em) | *Mor Bani Thanghat Kare* — Osman Mir (110 BPM, Am) | Traditional folk/classical vocal delivery | **EnergyAlignedFade:** Accommodates classical improvisational phrasing without jarring cuts. |

---

### Category IV: English Pop (Vocal-Centric, Standard Song Structures)

| # | Outgoing Track (A) | Incoming Track (B) | Musical Dynamics | Challenge & Expected AutoMix Behavior |
| :-: | :--- | :--- | :--- | :--- |
| **13** | *Blinding Lights* — The Weeknd (171 BPM, F#m) | *Levitating* — Dua Lipa (103 BPM, Bm) | Metric ratio ($\approx 171 \approx 2 \times 85.5$, vs 103) | **EnergyAlignedFade:** Bypasses trainwreck; executes clean structural fade at natural outro drop. |
| **14** | *Shape of You* — Ed Sheeran (96 BPM, C#m) | *Despacito* — Luis Fonsi (89 BPM, Bm) | Steady groove, marimba/percussion bed | **BeatAlignedBlend (2-bar/4-bar):** Locks 4/4 downbeats; bridges rhythmic instrumental beds. |
| **15** | *Bad Guy* — Billie Eilish (135 BPM, Gm) | *Anti-Hero* — Taylor Swift (97 BPM, E) | Minimalist bass outro into immediate synth pop | **ShortSmoothFade:** Tight volume matching; avoids jarring volume drop from Billie's sub-bass outro. |
| **16** | *Stay* — The Kid LAROI & Justin Bieber (170 BPM, C#) | *As It Was* — Harry Styles (174 BPM, A) | Matching tempos ($\Delta 4$ BPM, 170 vs 174) | **DownbeatAlignedBlend (4-bar):** Excellent tempo match; bar-accurate rhythmic synchronization. |

---

### Category V: Hip-Hop & Rap (Boom-Bap, Trap Hi-Hats, Vocal Skits)

| # | Outgoing Track (A) | Incoming Track (B) | Musical Dynamics | Challenge & Expected AutoMix Behavior |
| :-: | :--- | :--- | :--- | :--- |
| **17** | *HUMBLE.* — Kendrick Lamar (150 / 75 BPM, F#m) | *SICKO MODE* — Travis Scott (155 / 77.5 BPM, Bbm) | Half-time trap beat, heavy 808 sub-bass | **DownbeatAlignedBlend:** Locks half-time downbeat; prevents 808 sub-bass clash via bass penalty scoring. |
| **18** | *God's Plan* — Drake (77 BPM, Am) | *Rockstar* — Post Malone (80 BPM, F) | Close tempo ($\Delta 3$ BPM), rolling hi-hats | **PhraseAlignedBlend:** Aligns 4-bar vocal hook with incoming intro bed. |
| **19** | *Lose Yourself* — Eminem (86 BPM, Dm) | *In Da Club* — 50 Cent (90 BPM, F#m) | Heavy punchy boom-bap drums | **BeatAlignedBlend (4-bar):** Tight rhythmic alignment of classic 4/4 hip-hop drum loops. |
| **20** | *Industry Baby* — Lil Nas X (150 / 75 BPM, Ebm) | *Congratulations* — Post Malone (123 / 61.5 BPM, F#) | Outgoing brass horns into synth intro | **EnergyAlignedFade:** Bridges fanfare outro into chill intro bed without phase cancellation. |

---

### Category VI: Acoustic, Romantic & Ambient (Beatless, Piano, Fading Tails)

| # | Outgoing Track (A) | Incoming Track (B) | Musical Dynamics | Challenge & Expected AutoMix Behavior |
| :-: | :--- | :--- | :--- | :--- |
| **21** | *Someone Like You* — Adele (67 BPM, A) | *All of Me* — John Legend (63 BPM, Ab) | Solo piano, rubato feel, vocal decays | **VocalAwareHandoff (No Rhythm):** Adapts to beatless/rubato context; clean piano handoff without rigid beat snapping. |
| **22** | *Let Her Go* — Passenger (75 BPM, G) | *Say You Won't Let Go* — James Arthur (85 BPM, Bb) | Fingerstyle acoustic guitar, quiet vocals | **VocalAwareHandoff:** Preserves Passenger's delicate acoustic fade; enters cleanly on James Arthur's intro. |
| **23** | *Photograph* — Ed Sheeran (108 BPM, E) | *Perfect* — Ed Sheeran (63 / 95 BPM in 12/8, Ab) | 4/4 straight vs 12/8 compound meter | **Meter Mismatch Detection:** Prevents rhythmic trainwreck; falls back to smooth energy-aligned fade. |
| **24** | *Experience* — Ludovico Einaudi (180 / 90 BPM, F#m) | *Nuvole Bianche* — Ludovico Einaudi (120 BPM, Fm) | Classical / Neo-Classical solo piano, rubato | **Naturalness Heuristic (No Rhythm):** Harmonically sensitive fade-out; zero artificial clicks. |

---

### Category VII: Rock & Alternative (Live Drums, Guitar Distortion, Abrupt Stops)

| # | Outgoing Track (A) | Incoming Track (B) | Musical Dynamics | Challenge & Expected AutoMix Behavior |
| :-: | :--- | :--- | :--- | :--- |
| **25** | *Smells Like Teen Spirit* — Nirvana (117 BPM, F) | *In the End* — Linkin Park (105 BPM, Ebm) | Live rock drums, distorted outro feedback | **EnergyAlignedFade:** Manages loud feedback decay without clipping; transitions into piano riff. |
| **26** | *Sweet Child O' Mine* — Guns N' Roses (125 BPM, D) | *Livin' on a Prayer* — Bon Jovi (123 BPM, Em) | High energy 80s rock, drum fills | **DownbeatAlignedBlend:** Locks 123-125 BPM drum beats; Camelot adjacent keys ($10B \to 9A$). |
| **27** | *Boulevard of Broken Dreams* — Green Day (84 BPM, Fm) | *Radioactive* — Imagine Dragons (136 BPM, Bm) | Medium tempo into explosive modern rock | **ShortSmoothFade:** Tight 2-second blend at outro transition point. |
| **28** | *Chop Suey!* — System of a Down (127 BPM, Gm) | *Killing in the Name* — Rage Against the Machine (88 BPM, Dm) | Metal, erratic tempo changes and abrupt stop | **ColdEnding / GaplessHandoff:** Detects abrupt ending; triggers instantaneous cut with $\le 10\text{ ms}$ anti-click micro-ramp. |

---

### Category VIII: Deliberately Challenging & Incompatible Pairs (Edge-Case Stress)

| # | Outgoing Track (A) | Incoming Track (B) | Incompatibility Condition | Expected Safety Behavior |
| :-: | :--- | :--- | :--- | :--- |
| **29** | *Bohemian Rhapsody* — Queen (72-144 BPM variable) | *Flight of the Bumblebee* — Rimsky-Korsakov (160+ BPM) | Highly variable tempo, rubato, non-stationary | **Graceful Degradation:** Avoids phase lock; executes smooth energy fade during operatic outro drop. |
| **30** | *Clash A (Active Singing)* — Outgoing Chorus | *Clash B (Immediate Singing)* — Incoming Chorus | Both tracks contain active, loud singing at window | **Vocal Clash Penalization:** Rejects long blend; limits blend duration to $\le 2.0\text{ s}$ or executes post-vocal handoff. |
| **31** | *Severe Key Dissonance* (e.g., C Major) | *Tritone Key Clash* (e.g., F# Major) | Maximum Camelot distance ($8B \to 2B$, tritone clash) | **Harmonic Penalty:** Disfavors long harmonic blend; selects short fade or low-energy transition point. |
| **32** | *Track with 10s Digital Silence Tail* | *Track with 0s Cold Vocal Start* | Silent outro padding followed by instant loud entry | **Silence Trimming:** Truncates trailing silence cleanly; starts incoming track without dead air. |

---

## 3. Evaluation Scoring Reference

For each test in the matrix, compare across the 3 modes and rate on a 1–5 scale:

```text
Score 5: Flawless / Professional DJ Quality (seamless downbeat lock, perfect vocal separation, natural flow)
Score 4: Good Musical Blend (minor tempo drift or slight low-end buildup, but pleasant)
Score 3: Acceptable Casual Blend (audibly overlapping but not jarring)
Score 2: Flawed (noticeable vocal clash, audible beat flamming/drift, or volume dip)
Score 1: Severe Failure (cacophonous trainwreck, loud click/pop, or audio dropout)
```
