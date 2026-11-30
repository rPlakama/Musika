//! Download-format reconciliation (the "upgrade" pass).
//!
//! When the configured download profile changes, every existing config-tier
//! download whose recorded profile no longer matches is fetched again with
//! the new profile. The fetch is download-first/replace-after, so a failed
//! replacement leaves the old, playable blob (and its `done` ledger state) in
//! place. Playback/rolling cache tiers are never touched.
//!
//! Passes are coalesced with [`DownloadUpgradeGate`]: a profile change while a
//! pass is running schedules exactly one follow-up pass instead of spawning a
//! second pass over the same library.

use std::sync::{Mutex, PoisonError};

use super::*;

/// Coalesces overlapping reconcile requests. One pass runs at a time; any
/// request that arrives meanwhile is remembered and replayed once.
#[derive(Default)]
pub(super) struct DownloadUpgradeGate {
    state: Mutex<GateState>,
}

#[derive(Default)]
struct GateState {
    running: bool,
    pending: bool,
}

impl DownloadUpgradeGate {
    /// Records a request. Returns `true` when the caller must spawn the driver.
    fn request(&self) -> bool {
        let mut state = self.lock();
        if state.running {
            state.pending = true;
            false
        } else {
            state.running = true;
            true
        }
    }

    /// Claims the pending re-run after a pass; returns `false` when the driver
    /// can exit (and releases the slot in the same lock so a request racing
    /// the exit is never stranded).
    fn next(&self) -> bool {
        let mut state = self.lock();
        if state.pending {
            state.pending = false;
            true
        } else {
            state.running = false;
            false
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, GateState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UpgradeOutcome {
    /// A mismatched blob was replaced with the configured profile.
    Updated,
    /// Another writer already owned the song, or it already matched.
    Skipped,
    /// The account/connectivity changed under the pass: stop quietly.
    Aborted,
}

impl Bridge {
    /// Reconciles existing downloads against the configured download format.
    ///
    /// Safe to call repeatedly: it scans for mismatches first and returns
    /// without network work when there is nothing to do. At most one pass runs
    /// at a time; overlapping calls coalesce into one follow-up pass.
    pub fn reconcile_downloads(&self) {
        if !self.download_upgrades.request() {
            return;
        }
        let gate = Arc::clone(&self.download_upgrades);
        let tx = self.tx.clone();
        crate::app::runtime().spawn(async move {
            loop {
                run_download_upgrade(&tx).await;
                // A pended request (a profile change made while the pass was
                // running, or an account switch that will retrigger) claims
                // the next pass; otherwise this releases the gate.
                if !gate.next() {
                    break;
                }
            }
        });
    }
}

/// Runs one reconcile pass. The caller decides whether to run another: the
/// account/connectivity checks abort the remaining fetches but never emit a
/// misleading result.
async fn run_download_upgrade(tx: &UnboundedSender<Event>) {
    let Some(dbs) = crate::app::dbs() else {
        return;
    };
    let Some(identity) = crate::accounts::active_identity() else {
        return;
    };
    if !crate::session::online() {
        return;
    }
    let format = crate::playback_settings::current().download_format;
    let quality = format.quality_key();
    let songs = match crate::media::config_download_mismatches(&dbs.media, &quality).await {
        Ok(songs) => songs,
        Err(err) => {
            eprintln!("download upgrade: could not scan the download ledger: {err:#}");
            return;
        }
    };
    if songs.is_empty() {
        crate::debug_log!("download upgrade: every download already uses {quality}");
        return;
    }
    crate::debug_log!(
        "download upgrade: reconciling {} download(s) to {quality}",
        songs.len()
    );

    let dbs = crate::db::Dbs::clone(&dbs);
    let expected_identity = identity.clone();
    let mut updated = 0usize;
    let mut failed = 0usize;
    let mut aborted = false;
    crate::fanout::for_each_windowed(
        &songs,
        crate::playback_settings::current().download_window(),
        move |song_id| {
            let dbs = crate::db::Dbs::clone(&dbs);
            let expected_identity = expected_identity.clone();
            async move {
                // A long pass must not keep writing into a data root the user
                // just switched away from, and a mid-pass offline transition
                // is retried by the next connectivity probe instead of being
                // recorded as per-song failures.
                if !crate::session::online()
                    || crate::accounts::active_identity().as_ref() != Some(&expected_identity)
                {
                    return Ok(UpgradeOutcome::Aborted);
                }
                match crate::media_actions::download_one_as(&dbs, &song_id, format).await {
                    Ok(crate::download::DONE) => Ok(UpgradeOutcome::Updated),
                    Ok(_) => Ok(UpgradeOutcome::Skipped),
                    Err(err) => Err(err),
                }
            }
        },
        |song_id, result| match result {
            Ok(UpgradeOutcome::Updated) => updated += 1,
            Ok(UpgradeOutcome::Skipped) => {}
            Ok(UpgradeOutcome::Aborted) => aborted = true,
            Err(err) => {
                failed += 1;
                eprintln!("download upgrade: {song_id} failed: {err:#}");
            }
        },
    )
    .await;

    if aborted || crate::accounts::active_identity().as_ref() != Some(&identity) {
        return;
    }
    if updated + failed > 0 {
        _ = tx.send(Event::DownloadsUpgraded { updated, failed });
    }
}
