use std::sync::Arc;

use crate::eq::{EqProfile, EqRuntime, FilterKind, profile_path};

#[test]
fn parses_parameric_filters_preamp_and_graphic_bands() {
    let profile = EqProfile::parse(
        "Test",
        "Preamp: -6.0 dB\n\
         # comment\n\
         Filter: ON PK Fc 1000 Hz Gain -3.0 dB Q 1.41\n\
         Filter: OFF HP Fc 30 Hz\n\
         GraphicEQ: 20 -3; 100 1.5; 1000 0; 10000 -4.5\n",
    )
    .unwrap();
    assert_eq!(profile.name, "Test");
    assert_eq!(profile.preamp_db, -6.0);
    assert_eq!(profile.filters.len(), 1);
    assert_eq!(profile.filters[0].freq, 1000.0);
    assert!((profile.filters[0].q - 1.41).abs() < 1e-9);
    assert_eq!(profile.graphic_bands.len(), 4);
    assert!((profile.graphic_bands[0].freq - 20.0).abs() < 1e-9);
    assert!((profile.graphic_bands[3].gain_db - (-4.5)).abs() < 1e-9);
}

#[test]
fn parses_autoeq_numbered_filters_bw_oct_lsq_hsq_and_127_band_graphic_eq() {
    let mut text = String::from(
        "Preamp: -5.2 dB\n\
         Stage: pre-mix\n\
         Filter 1: ON LSQ Fc 105 Hz Gain 5.5 dB Q 0.71\n\
         Filter 2: ON PK Fc 250 Hz Gain -2.0 dB BW Oct 1.0\n\
         Filter 3: ON HSQ Fc 10000 Hz Gain -1.5 dB Q 0.71\n\
         GraphicEQ: ",
    );
    for i in 0..127 {
        if i > 0 {
            text.push_str("; ");
        }
        let freq = 20.0 * (1000.0_f64).powf(f64::from(i) / 126.0);
        let gain = if i % 2 == 0 { 1.5 } else { -1.5 };
        text.push_str(&format!("{freq:.1} {gain:.1}"));
    }
    text.push('\n');

    let profile = EqProfile::parse("HD 650", &text).unwrap();
    assert_eq!(profile.filters.len(), 3);
    assert_eq!(profile.filters[0].kind, FilterKind::LowShelf);
    assert_eq!(profile.filters[1].kind, FilterKind::Peak);
    // 1.0 octave bandwidth converts to Q = sqrt(2).
    assert!((profile.filters[1].q - std::f64::consts::SQRT_2).abs() < 1e-3);
    assert_eq!(profile.filters[2].kind, FilterKind::HighShelf);
    assert_eq!(profile.graphic_bands.len(), 127);

    let mut runtime = EqRuntime::new(Arc::new(profile), 48_000, 2);
    let mut pcm = vec![0.25f32; 512 * 2];
    runtime.process(&mut pcm, 512);
    assert!(pcm.iter().all(|sample| sample.is_finite()));
    assert!(pcm.iter().any(|sample| (*sample - 0.25).abs() > 1e-5));
}

#[test]
fn rejects_unknown_directives_and_bad_filters() {
    assert!(EqProfile::parse("x", "Nonsense: 1").is_err());
    assert!(EqProfile::parse("x", "Filter: ON XX Fc 100 Hz").is_err());
    assert!(EqProfile::parse("x", "Filter: ON PK Fc 0 Hz").is_err());
    assert!(EqProfile::parse("x", "GraphicEQ: 20").is_err());
    assert!(EqProfile::parse("x", "Filter: ON PK Fc 1000 Hz Gain -3 dB Q").is_err());
    assert!(EqProfile::parse("x", "Filter: ON PK Fc 1000 Hz stray").is_err());
    assert!(EqProfile::parse("x", "Filter: ON PK Fc 1000 Hz BW Oct 0").is_err());
}

#[test]
fn profile_path_rejects_traversal() {
    for bad in ["../etc/passwd", "a/b", "..", ".", "a\\b", "", "/etc/passwd"] {
        assert!(
            profile_path(bad).is_err(),
            "profile_path({bad:?}) must return Err"
        );
    }
}

#[test]
fn compiles_preamp_parametric_and_graphic_bands_into_dsp_chain() {
    let boost = EqProfile::parse(
        "Boost",
        "Preamp: -3.5 dB\n\
         Filter: ON PK Fc 1000 Hz Gain 6 dB Q 1.0\n\
         GraphicEQ: 60 2.5; 4000 -1.5\n",
    )
    .unwrap();
    assert_eq!(boost.filters.len(), 1);
    assert_eq!(boost.graphic_bands.len(), 2);
    let mut runtime = EqRuntime::new(Arc::new(boost), 48_000, 2);
    let mut pcm = vec![0.25f32; 512 * 2];
    runtime.process(&mut pcm, 512);
    assert!(pcm.iter().all(|sample| sample.is_finite()));
    assert!(pcm.iter().any(|sample| (*sample - 0.25).abs() > 1e-5));

    let preamp_only = EqProfile::parse("Quiet", "Preamp: -6.02 dB").unwrap();
    let gain = f64::from(preamp_only.gain());
    assert!((gain - 10f64.powf(-6.02 / 20.0)).abs() < 1e-6);
    let mut runtime = EqRuntime::new(Arc::new(preamp_only), 48_000, 2);
    let mut pcm = [0.5f32; 4];
    runtime.process(&mut pcm, 2);
    let expected = (0.5 * gain) as f32;
    assert!(pcm.iter().all(|sample| (*sample - expected).abs() < 1e-5));

    let empty = EqProfile::parse("Empty", "# comment only\n").unwrap();
    let mut runtime = EqRuntime::new(Arc::new(empty), 48_000, 2);
    let mut pcm = [0.25f32, -0.25, 0.5, -0.5];
    let before = pcm;
    runtime.process(&mut pcm, 2);
    assert_eq!(pcm, before);
}
