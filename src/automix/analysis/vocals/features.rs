//! Per-frame vocal evidence representations.

/// Extracted vocal acoustic evidence for a single time frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct VocalFrameFeatures {
    /// Frame timestamp in seconds.
    pub timestamp_secs: f32,
    /// Estimated dominant fundamental pitch candidate in Hz (0.0 if unvoiced/aperiodic).
    pub pitch_hz: f32,
    /// Pitch periodicity confidence score [0.0, 1.0].
    pub pitch_confidence: f32,
    /// Harmonic-to-noise ratio / harmonic salience [0.0, 1.0].
    pub harmonicity: f32,
    /// Energy ratio within the primary human vocal formant region (300 Hz - 3400 Hz) [0.0, 1.0].
    pub formant_energy_ratio: f32,
    /// High-frequency singer's formant concentration ratio (2.5 kHz - 3.5 kHz) [0.0, 1.0].
    pub singers_formant_ratio: f32,
    /// Spectral tilt / slope (high vs low frequency distribution).
    pub spectral_tilt: f32,
    /// Mid-side stereo energy ratio (1.0 = pure center/mono, 0.0 = pure side).
    pub mid_side_ratio: f32,
    /// Syllabic rate amplitude modulation strength (3.0 Hz - 8.0 Hz envelope fluctuations).
    pub syllabic_modulation: f32,
    /// RMS energy of the frame.
    pub rms: f32,
}
