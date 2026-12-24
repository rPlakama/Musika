use super::common::*;

#[tokio::test]
async fn playback_settings_default_round_trip_and_sanitize() {
    let pool = status_pool().await;
    let defaults = crate::playback_settings::load(&pool).await;
    assert_eq!(defaults.repeat, 0);
    assert_eq!(defaults.normalization, 0);
    assert_eq!(defaults.stream_cache_mib, 2048);
    assert!(defaults.stream_cache);
    assert!(defaults.follow_default);
    assert!(defaults.scrobble);
    assert!((defaults.color_contrast - 0.4).abs() < f64::EPSILON);
    assert!((defaults.color_saturation).abs() < f64::EPSILON);

    let mut changed = defaults.clone();
    changed.repeat = 2;
    changed.shuffle = true;
    changed.normalization = 9;
    changed.stream_max_bitrate = 99_999;
    changed.stream_cache_mib = 1;
    changed.output_device = Some("sink.one".to_string());
    changed.eq_profile = Some("Rock".to_string());
    changed.exclusive = true;
    changed.bit_perfect = true;
    changed.color_contrast = 9.0;
    changed.color_saturation = -1.4;
    changed.output_backend = crate::playback_settings::OutputBackend::Alsa;
    changed.alsa_device = "hw:0,0".to_string();
    changed.follow_default = false;
    crate::playback_settings::save(&pool, &changed)
        .await
        .unwrap();

    let loaded = crate::playback_settings::load(&pool).await;
    assert_eq!(loaded.repeat, 2);
    assert!(loaded.shuffle);
    // Clamped/sanitized on the way in and out.
    assert_eq!(loaded.normalization, 2);
    assert_eq!(loaded.stream_max_bitrate, 512);
    assert_eq!(loaded.stream_cache_mib, 64);
    assert_eq!(loaded.output_device.as_deref(), Some("sink.one"));
    assert_eq!(loaded.eq_profile.as_deref(), Some("Rock"));
    assert!(loaded.exclusive);
    assert!(loaded.bit_perfect);
    assert!((loaded.color_contrast - 1.0).abs() < f64::EPSILON);
    assert!((loaded.color_saturation + 1.0).abs() < f64::EPSILON);
    assert_eq!(
        loaded.output_backend,
        crate::playback_settings::OutputBackend::Alsa
    );
    assert_eq!(loaded.alsa_device, "hw:0,0");
    assert!(!loaded.follow_default);
}

#[tokio::test]
async fn legacy_crossfade_fields_in_settings_row_are_ignored_cleanly() {
    let pool = status_pool().await;
    sqlx::query(
        "INSERT INTO playback_settings (key, value) VALUES ('playback', '{\"repeat\":1,\"crossfade\":true,\"crossfade_seconds\":7.0,\"normalization\":2}')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let loaded = crate::playback_settings::load(&pool).await;
    assert_eq!(loaded.repeat, 1);
    assert_eq!(loaded.normalization, 2);
}

#[tokio::test]
async fn corrupt_playback_settings_fall_back_to_defaults() {
    let pool = status_pool().await;
    sqlx::query("INSERT INTO playback_settings (key, value) VALUES ('playback', 'not-json')")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        crate::playback_settings::load(&pool).await,
        crate::playback_settings::PlaybackSettings::default()
    );
}

#[test]
fn stream_changes_apply_one_field_and_keys_match_the_request() {
    use crate::playback_settings::{PlaybackSettings, StreamChange};

    let mut settings = PlaybackSettings::default();
    assert!(settings.stream_is_original());
    assert_eq!(settings.stream_quality_key(), "original");

    StreamChange::Quality(128).apply(&mut settings);
    StreamChange::Format(Some("OPUS".to_string())).apply(&mut settings);
    assert!(!settings.stream_is_original());
    assert_eq!(settings.stream_format.as_deref(), Some("opus"));
    assert_eq!(settings.stream_quality_key(), "stream:128:opus");

    StreamChange::Format(None).apply(&mut settings);
    StreamChange::Quality(0).apply(&mut settings);
    assert!(settings.stream_is_original());

    StreamChange::Cache(false).apply(&mut settings);
    assert!(!settings.stream_cache);
    StreamChange::CacheSize(1).apply(&mut settings);
    assert_eq!(settings.stream_cache_mib, 64);
    StreamChange::FixedRate(Some(96_000)).apply(&mut settings);
    assert!(settings.fixed_pipeline_rate);
    assert_eq!(settings.fixed_pipeline_hz, 96_000);
    StreamChange::FixedRate(None).apply(&mut settings);
    assert!(!settings.fixed_pipeline_rate);
}

#[test]
fn download_formats_cycle_and_name_their_stored_profile() {
    use crate::playback_settings::DownloadFormat;

    assert_eq!(
        DownloadFormat::ALL.map(DownloadFormat::label),
        [
            "Original",
            "MP3 128 kbps",
            "MP3 192 kbps",
            "MP3 320 kbps",
            "Opus 128 kbps",
            "Opus 256 kbps",
            "Opus 320 kbps",
        ]
    );
    // Enter cycles forward through the list; h steps back through it.
    let mut format = DownloadFormat::Original;
    for expected in [
        DownloadFormat::Mp3128,
        DownloadFormat::Mp3192,
        DownloadFormat::Mp3320,
        DownloadFormat::Opus128,
        DownloadFormat::Opus256,
        DownloadFormat::Opus320,
        DownloadFormat::Original,
    ] {
        format = format.next();
        assert_eq!(format, expected);
    }
    assert_eq!(DownloadFormat::Original.prev(), DownloadFormat::Opus320);

    assert_eq!(DownloadFormat::Original.quality_key(), "original");
    assert_eq!(DownloadFormat::Original.codec(), None);
    assert_eq!(DownloadFormat::Original.bitrate(), None);
    assert_eq!(DownloadFormat::Mp3192.quality_key(), "download:mp3:192");
    assert_eq!(DownloadFormat::Mp3192.extension(), Some("mp3"));
    assert_eq!(DownloadFormat::Opus256.quality_key(), "download:opus:256");
    assert_eq!(DownloadFormat::Opus256.extension(), Some("opus"));
    assert_eq!(DownloadFormat::Opus320.bitrate(), Some(320));
}

#[tokio::test]
async fn download_format_defaults_to_original_and_survives_a_round_trip() {
    use crate::playback_settings::DownloadFormat;

    let pool = status_pool().await;
    // A row written before configurable downloads has no `download_format`.
    sqlx::query("INSERT INTO playback_settings (key, value) VALUES ('playback', '{\"repeat\":1}')")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        crate::playback_settings::load(&pool).await.download_format,
        DownloadFormat::Original
    );

    let settings = crate::playback_settings::PlaybackSettings {
        download_format: DownloadFormat::Opus320,
        ..Default::default()
    };
    crate::playback_settings::save(&pool, &settings)
        .await
        .unwrap();
    assert_eq!(
        crate::playback_settings::load(&pool).await.download_format,
        DownloadFormat::Opus320
    );

    // The enum's wire names are the documented settings values.
    assert_eq!(
        serde_json::to_string(&DownloadFormat::Mp3320).unwrap(),
        "\"mp3-320\""
    );
    assert_eq!(
        serde_json::from_str::<DownloadFormat>("\"opus-256\"").unwrap(),
        DownloadFormat::Opus256
    );
}

#[test]
fn download_concurrency_ladder_clamps_and_cycles() {
    use crate::playback_settings::{
        DOWNLOAD_CONCURRENCY_STEPS, PlaybackSettings, clamp_download_concurrency,
        next_download_concurrency, prev_download_concurrency,
    };

    assert_eq!(DOWNLOAD_CONCURRENCY_STEPS, [1, 2, 3, 4, 6, 8, 12, 16]);
    assert_eq!(clamp_download_concurrency(0), 1);
    assert_eq!(clamp_download_concurrency(3), 3);
    assert_eq!(clamp_download_concurrency(99), 16);

    // Enter cycles forward and wraps; h/l walk the same ladder backwards.
    assert_eq!(next_download_concurrency(1), 2);
    assert_eq!(next_download_concurrency(3), 4);
    assert_eq!(next_download_concurrency(12), 16);
    assert_eq!(next_download_concurrency(16), 1);
    // A hand-edited value between steps moves to the neighbouring step.
    assert_eq!(next_download_concurrency(5), 6);
    assert_eq!(prev_download_concurrency(5), 4);
    assert_eq!(prev_download_concurrency(1), 16);

    // Bulk passes always get a valid window even from an un-sanitized value.
    assert_eq!(
        PlaybackSettings {
            download_concurrency: 0,
            ..Default::default()
        }
        .download_window(),
        1
    );
    assert_eq!(
        PlaybackSettings {
            download_concurrency: 99,
            ..Default::default()
        }
        .download_window(),
        16
    );
}

#[tokio::test]
async fn download_concurrency_defaults_to_three_and_round_trips() {
    use crate::consts::DEFAULT_DOWNLOAD_CONCURRENCY;
    use crate::playback_settings::{PlaybackSettings, clamp_download_concurrency};

    let pool = status_pool().await;
    assert_eq!(
        crate::playback_settings::load(&pool)
            .await
            .download_concurrency,
        DEFAULT_DOWNLOAD_CONCURRENCY
    );
    assert_eq!(DEFAULT_DOWNLOAD_CONCURRENCY, 3);

    // A row written before the setting existed falls back to the default.
    sqlx::query("INSERT INTO playback_settings (key, value) VALUES ('playback', '{\"repeat\":1}')")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        crate::playback_settings::load(&pool)
            .await
            .download_concurrency,
        DEFAULT_DOWNLOAD_CONCURRENCY
    );

    let settings = PlaybackSettings {
        download_concurrency: 8,
        ..Default::default()
    };
    crate::playback_settings::save(&pool, &settings)
        .await
        .unwrap();
    assert_eq!(
        crate::playback_settings::load(&pool)
            .await
            .download_concurrency,
        8
    );

    // The loader sanitizes hand-edited out-of-range values too.
    sqlx::query(
        "INSERT INTO playback_settings (key, value) VALUES ('playback', '{\"download_concurrency\":99}')
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        crate::playback_settings::load(&pool)
            .await
            .download_concurrency,
        clamp_download_concurrency(99)
    );
}

#[tokio::test]
async fn download_path_persists_and_trims_empty() {
    use crate::playback_settings::PlaybackSettings;

    let pool = library_pool().await;
    assert_eq!(
        crate::playback_settings::load(&pool).await.download_path,
        None
    );

    let settings = PlaybackSettings {
        download_path: Some("  /mnt/music  ".to_string()),
        ..Default::default()
    };
    crate::playback_settings::save(&pool, &settings)
        .await
        .unwrap();
    assert_eq!(
        crate::playback_settings::load(&pool)
            .await
            .download_path
            .as_deref(),
        Some("/mnt/music")
    );

    let empty = PlaybackSettings {
        download_path: Some("   ".to_string()),
        ..Default::default()
    };
    crate::playback_settings::save(&pool, &empty).await.unwrap();
    assert_eq!(
        crate::playback_settings::load(&pool).await.download_path,
        None
    );
}
