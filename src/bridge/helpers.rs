//! Request plumbing shared by the bridge request families.

use super::*;

use std::collections::HashMap;

pub(crate) fn order_name(scope: crate::model::Scope, order: usize) -> String {
    match scope {
        crate::model::Scope::Albums | crate::model::Scope::Songs => {
            crate::library::ORDERS[order.min(crate::library::ORDERS.len() - 1)].to_string()
        }
        crate::model::Scope::Artists => crate::library::ARTIST_ORDERS
            [order.min(crate::library::ARTIST_ORDERS.len() - 1)]
        .to_string(),
        crate::model::Scope::Playlists => crate::library::PLAYLIST_ORDERS
            [order.min(crate::library::PLAYLIST_ORDERS.len() - 1)]
        .to_string(),
    }
}

pub(crate) async fn library_rows(
    scope: crate::model::Scope,
    order: usize,
    offline: bool,
) -> anyhow::Result<(Vec<crate::model::Row>, Vec<crate::model::Section>)> {
    use crate::model::Scope;
    let dbs = crate::app::dbs().ok_or_else(|| anyhow::anyhow!("databases not ready"))?;
    match scope {
        Scope::Playlists => {
            let order = crate::library::PLAYLIST_ORDERS
                [order.min(crate::library::PLAYLIST_ORDERS.len() - 1)];
            let downloaded_only = offline || crate::library::is_downloaded_order(order);
            crate::playlists::list_with_sections(&dbs, downloaded_only).await
        }
        Scope::Albums | Scope::Artists | Scope::Songs => {
            anyhow::bail!("library_rows only loads playlists; other scopes use the windowed reader")
        }
    }
}

pub(crate) fn songs_label(count: i64) -> String {
    if count == 1 {
        "1 song".to_string()
    } else {
        format!("{count} songs")
    }
}

/// One page payload: the painted header/rows plus the R2 projection the UI
/// installs on top of them.
pub(crate) struct PageData {
    pub(crate) header: crate::model::PageHeader,
    pub(crate) rows: Vec<crate::model::Row>,
    /// The artist view the payload was built with; `None` on every other page
    /// kind (their payload carries no sub-scope/order).
    pub(crate) artist_view: Option<crate::model::ArtistView>,
    /// Contiguous section spans over `rows`. Empty on surfaces whose sections
    /// are derived UI-side (the album page's `Disc N` headers).
    pub(crate) sections: Vec<crate::model::Section>,
    /// Whether each artist page sub-scope has downloaded rows; defaulted for
    /// non-artist payloads and legacy peers.
    pub(crate) artist_availability: crate::model::ArtistAvailability,
}

impl PageData {
    /// A payload without a sub-scope or backend sections: album, playlist and
    /// radio pages keep their pre-R2 shape.
    fn plain(header: crate::model::PageHeader, rows: Vec<crate::model::Row>) -> Self {
        Self {
            header,
            rows,
            artist_view: None,
            sections: Vec::new(),
            artist_availability: crate::model::ArtistAvailability::ALL,
        }
    }
}

/// The downloaded-catalog lookups the artist page payload and the artist play
/// path need. Production uses the real [`crate::offline::Filter`]; the bridge
/// unit tests inject a fake catalog because the real filter is cached
/// process-wide behind [`crate::offline::load`], whose test serialization lock
/// lives in `src/test/common.rs` (outside this segment's write scope).
pub(crate) trait DownloadedLookup: Sync {
    /// Whether the album has at least one downloaded track.
    fn contains_album(&self, id: &str) -> bool;
    /// Whether the song finished downloading.
    fn contains_song(&self, id: &str) -> bool;
    /// Downloaded track count of an album (`None` when it has none).
    fn album_count(&self, id: &str) -> Option<i64>;
}

impl DownloadedLookup for crate::offline::Filter {
    fn contains_album(&self, id: &str) -> bool {
        crate::offline::Filter::contains_album(self, id)
    }

    fn contains_song(&self, id: &str) -> bool {
        crate::offline::Filter::contains_song(self, id)
    }

    fn album_count(&self, id: &str) -> Option<i64> {
        crate::offline::Filter::album_count(self, id)
    }
}

/// Erase the concrete [`crate::offline::Filter`] behind the testable lookup.
fn optional_lookup(filter: Option<&crate::offline::Filter>) -> Option<&dyn DownloadedLookup> {
    filter.map(|filter| filter as &dyn DownloadedLookup)
}

/// Whether an artist surface must apply the downloaded catalog: offline mode
/// filters every ordering, while the `Downloaded` ordering is a filter even
/// while online (the same predicate the library row readers use).
pub(crate) fn downloaded_order_active(offline: bool, order: &str) -> bool {
    offline || crate::library::is_downloaded_order(order)
}

/// The artist's songs in `order`, retained to the downloaded catalog when it is
/// filtered. Shared by the artist page payload and the artist play path so the
/// painted row index and the played queue index select the same song.
pub(crate) async fn artist_songs_for_view(
    dbs: &crate::db::Dbs,
    artist_id: &str,
    order: &str,
    downloaded: Option<&dyn DownloadedLookup>,
) -> anyhow::Result<Vec<crate::library::SongRow>> {
    let mut songs = crate::library::artist_songs_ordered(&dbs.library, artist_id, order).await?;
    if let Some(downloaded) = downloaded {
        songs.retain(|song| downloaded.contains_song(&song.id));
    }
    Ok(songs)
}

/// The ordered, downloaded-filtered song list `Bridge::play_artist_songs`
/// queues: the same selection the artist page's song scope paints, so the row a
/// caller starts from is the queue row it plays.
pub(crate) async fn artist_songs_playable(
    dbs: &crate::db::Dbs,
    artist_id: &str,
    order: &str,
    offline: bool,
) -> anyhow::Result<Vec<crate::library::SongRow>> {
    let downloaded_only = downloaded_order_active(offline, order);
    let filter = crate::offline::load(dbs, downloaded_only).await?;
    artist_songs_for_view(dbs, artist_id, order, optional_lookup(filter.as_deref())).await
}

/// The section kind one artist order paints; the fallback projection reuses it
/// so a repaired span still carries the right header icon.
fn order_section_kind(order: &str) -> crate::model::SectionKind {
    use crate::model::SectionKind;
    if order == "Year" {
        SectionKind::Year
    } else if order == "Recent" {
        SectionKind::Date
    } else {
        // `Name`, `Downloaded` and the album-major song orders are alphabetical
        // / album-run buckets.
        SectionKind::Letter
    }
}

/// The section/row alignment invariant: `sections` must partition exactly
/// `row_count` rows with contiguous `data_start`s, because `SectionIndex`
/// derives every painted position from those spans.
///
/// The grouped section queries and the ordered row queries read the database at
/// different instants, so a concurrent library sync can make the two disagree.
/// Rather than ship a misaligned projection (headers over the wrong rows, rows
/// no header can address), fall back to one span over the ordered rows; its
/// header is labeled with the active `order` because the row payloads do not
/// carry the bucket key (e.g. the `created` month). The fallback is defensive:
/// in a stable catalog the grouped spans always line up.
fn aligned_sections(
    sections: Vec<crate::model::Section>,
    row_count: usize,
    order: &str,
) -> Vec<crate::model::Section> {
    let mut start = 0usize;
    let mut aligned = sections.iter().all(|section| {
        let contiguous = section.data_start == start && section.count > 0;
        start += section.count;
        contiguous
    });
    aligned &= start == row_count;
    if aligned {
        return sections;
    }
    if row_count == 0 {
        return Vec::new();
    }
    vec![crate::model::Section {
        label: order.to_string(),
        kind: order_section_kind(order),
        data_start: 0,
        count: row_count,
    }]
}

/// The downloaded track counts `rows::album_rows` displays in a filtered artist
/// album grid (N-08): the filter's per-album count, not the server's full
/// `song_count`.
fn album_downloaded_counts(
    albums: &[crate::library::AlbumRow],
    downloaded: &dyn DownloadedLookup,
) -> HashMap<String, i64> {
    albums
        .iter()
        .filter_map(|album| {
            downloaded
                .album_count(&album.id)
                .map(|count| (album.id.clone(), count))
        })
        .collect()
}

pub(crate) async fn page_data(
    descriptor: &crate::model::PageDescriptor,
    offline: bool,
) -> anyhow::Result<(crate::model::PageHeader, Vec<crate::model::Row>)> {
    let dbs = crate::app::dbs().ok_or_else(|| anyhow::anyhow!("databases not ready"))?;
    let data = page_data_on(&dbs, descriptor, None, offline).await?;
    Ok((data.header, data.rows))
}

/// The view-aware page payload: artist pages resolve their sub-scope/order and
/// ship the backend section spans; every other kind keeps its pre-R2 shape (no
/// view, no backend sections).
pub(crate) async fn page_data_with_view(
    descriptor: &crate::model::PageDescriptor,
    artist_view: Option<crate::model::ArtistView>,
    offline: bool,
) -> anyhow::Result<PageData> {
    if descriptor.kind != crate::model::PageKind::Artist {
        let (header, rows) = page_data(descriptor, offline).await?;
        return Ok(PageData::plain(header, rows));
    }
    let dbs = crate::app::dbs().ok_or_else(|| anyhow::anyhow!("databases not ready"))?;
    artist_page_data(&dbs, descriptor, artist_view.unwrap_or_default(), offline).await
}

/// The page payloads on an explicit database set: the testable core under
/// [`page_data`] / [`page_data_with_view`], so bridge tests can use in-memory
/// fixtures instead of the global start-up databases.
pub(crate) async fn page_data_on(
    dbs: &crate::db::Dbs,
    descriptor: &crate::model::PageDescriptor,
    artist_view: Option<crate::model::ArtistView>,
    offline: bool,
) -> anyhow::Result<PageData> {
    use crate::model::{PageHeader, PageKind, Row, RowKind};
    match descriptor.kind {
        PageKind::Album => {
            let album = crate::library::album(&dbs.library, &descriptor.id)
                .await?
                .ok_or_else(|| anyhow::anyhow!("album not found"))?;
            let mut songs = crate::library::album_songs(&dbs.library, &descriptor.id).await?;
            crate::offline::retain_songs(dbs, offline, &mut songs).await?;
            let shown_tracks = songs.len() as i64;
            let mut ids: Vec<&Option<String>> = songs.iter().map(|song| &song.cover_art).collect();
            ids.push(&album.cover_art);
            let covers = crate::covers::url_map_for(dbs, ids.iter().copied()).await?;
            let remotes = crate::covers::remote_map_for(dbs, ids.iter().copied()).await?;
            let cover_remote = album
                .cover_art
                .as_deref()
                .and_then(|id| remotes.get(id))
                .cloned()
                .unwrap_or_default();
            let header = PageHeader {
                title: album.title,
                subtitle: album.artist.unwrap_or_default(),
                meta: format!(
                    "{} Tracks{}{}",
                    if offline {
                        shown_tracks
                    } else {
                        album.song_count
                    },
                    album
                        .year
                        .map(|year| format!(" · {year}"))
                        .unwrap_or_default(),
                    if album.duration > 0 {
                        format!(" · {} Minutes", (album.duration + 59) / 60)
                    } else {
                        String::new()
                    }
                ),
                // Hero surfaces paint the untouched original; the row covers
                // further down keep their thumbnail URLs.
                cover_url: crate::covers::url_for(album.cover_art.as_deref(), &covers),
                cover_remote,
                collage: Vec::new(),
                collage_remote: Vec::new(),
                collage_art: Vec::new(),
                cover_art: album.cover_art.unwrap_or_default(),
                rating: album.rating,
                starred: album.starred.is_some(),
            };
            let rows = songs
                .into_iter()
                .map(|song| Row {
                    item: crate::model::ItemMeta {
                        id: song.id.clone(),
                        title: song.title,
                        cover_url: crate::covers::url_for(song.cover_art.as_deref(), &covers),
                        cover_remote: song
                            .cover_art
                            .as_deref()
                            .and_then(|id| remotes.get(id))
                            .cloned()
                            .unwrap_or_default(),
                        album_id: descriptor.id.clone(),
                    },
                    track: song
                        .track
                        .map(|track| track.to_string())
                        .unwrap_or_default(),
                    disc_number: song.disc_number,
                    kind: RowKind::Song,
                    subtitle: song.artist.unwrap_or_default(),
                    meta: song
                        .duration
                        .map(|seconds| crate::browse::rows::format_duration(Some(seconds)))
                        .unwrap_or_default(),
                    song_id: song.id,
                    starred: song.starred.is_some(),
                    rating: 0,
                })
                .collect();
            Ok(PageData::plain(header, rows))
        }
        PageKind::Artist => {
            artist_page_data(dbs, descriptor, artist_view.unwrap_or_default(), offline).await
        }
        PageKind::Radio => {
            let seed_kind = descriptor.radio_seed_kind.as_deref().unwrap_or("album");
            let (header, rows) =
                crate::radio::page(dbs, seed_kind, &descriptor.id, offline).await?;
            Ok(PageData::plain(header, rows))
        }
        PageKind::Playlist => {
            let (header, rows) = crate::playlists::page(dbs, &descriptor.id, offline).await?;
            Ok(PageData::plain(header, rows))
        }
    }
}

/// The artist page payload core: the ordered rows, the backend section spans
/// that partition them and the hero header, with the downloaded catalog applied
/// when the view is filtered (`offline` or the `Downloaded` ordering).
pub(crate) async fn artist_page_data(
    dbs: &crate::db::Dbs,
    descriptor: &crate::model::PageDescriptor,
    view: crate::model::ArtistView,
    offline: bool,
) -> anyhow::Result<PageData> {
    let downloaded_only = downloaded_order_active(offline, view.order_label());
    let filter = crate::offline::load(dbs, downloaded_only).await?;
    let artist_availability = crate::rows::artist_availability(dbs, &descriptor.id).await?;
    artist_page_data_with_downloaded(
        dbs,
        descriptor,
        view,
        optional_lookup(filter.as_deref()),
        artist_availability,
    )
    .await
}

/// [`artist_page_data`] with the downloaded catalog already resolved, so the
/// filtering matrix can be unit-tested with a fake catalog.
async fn artist_page_data_with_downloaded(
    dbs: &crate::db::Dbs,
    descriptor: &crate::model::PageDescriptor,
    view: crate::model::ArtistView,
    downloaded: Option<&dyn DownloadedLookup>,
    artist_availability: crate::model::ArtistAvailability,
) -> anyhow::Result<PageData> {
    let artist = crate::library::artist(&dbs.library, &descriptor.id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("artist not found"))?;
    let order = view.order_label();
    match view.scope {
        crate::model::ArtistScope::Albums => {
            let mut albums =
                crate::library::artist_albums(&dbs.library, &descriptor.id, order).await?;
            let downloaded_counts = match downloaded {
                Some(downloaded) => {
                    albums.retain(|album| downloaded.contains_album(&album.id));
                    Some(album_downloaded_counts(&albums, downloaded))
                }
                None => None,
            };
            let retained_ids: Vec<&str> = albums.iter().map(|album| album.id.as_str()).collect();
            // A filtered view reports the shown albums; the unfiltered page
            // keeps the server snapshot.
            let subtitle = if downloaded.is_some() {
                albums_label(albums.len() as i64)
            } else {
                albums_label(artist.album_count)
            };
            let header = artist_header(dbs, &artist, subtitle).await?;
            let sections = match downloaded {
                Some(_) => {
                    crate::library::artist_albums_sections_filtered(
                        &dbs.library,
                        &descriptor.id,
                        order,
                        &retained_ids,
                    )
                    .await?
                }
                None => {
                    crate::library::artist_albums_sections(&dbs.library, &descriptor.id, order)
                        .await?
                }
            };
            let rows = crate::rows::album_rows(dbs, albums, downloaded_counts.as_ref()).await?;
            let sections = aligned_sections(sections, rows.len(), order);
            Ok(PageData {
                header,
                rows,
                artist_view: Some(view),
                sections,
                artist_availability,
            })
        }
        crate::model::ArtistScope::Songs => {
            let songs = artist_songs_for_view(dbs, &descriptor.id, order, downloaded).await?;
            let retained_ids: Vec<&str> = songs.iter().map(|song| song.id.as_str()).collect();
            // The album-major orders paint one header per album RUN of this
            // ordered, already filtered list; the grouped orders re-bucket the
            // same row set through the shared section builder.
            let sections = match order {
                "Album" | crate::library::DOWNLOADED_ORDER => {
                    crate::library::song_sections_by_album(&songs)
                }
                _ => match downloaded {
                    Some(_) => {
                        crate::library::artist_songs_sections_filtered(
                            &dbs.library,
                            &descriptor.id,
                            order,
                            &retained_ids,
                        )
                        .await?
                    }
                    None => {
                        crate::library::artist_songs_sections(&dbs.library, &descriptor.id, order)
                            .await?
                    }
                },
            };
            let header = artist_header(dbs, &artist, songs_label(songs.len() as i64)).await?;
            let rows = crate::rows::song_rows(dbs, songs).await?;
            let sections = aligned_sections(sections, rows.len(), order);
            Ok(PageData {
                header,
                rows,
                artist_view: Some(view),
                sections,
                artist_availability,
            })
        }
    }
}

/// The artist page hero: the provider portrait wins over the cover id and the
/// collage stays empty, exactly like the pre-R2 artist header; both sub-scopes
/// share it so Albums ↔ Songs never changes the hero art.
async fn artist_header(
    dbs: &crate::db::Dbs,
    artist: &crate::library::ArtistRow,
    subtitle: String,
) -> anyhow::Result<crate::model::PageHeader> {
    use crate::model::PageHeader;
    let covers = crate::covers::url_map_for(dbs, std::iter::once(&artist.cover_art)).await?;
    let remotes = crate::covers::remote_map_for(dbs, std::iter::once(&artist.cover_art)).await?;
    let cover_remote = artist
        .cover_art
        .as_deref()
        .and_then(|id| remotes.get(id))
        .cloned()
        .unwrap_or_default();
    let artist_images = crate::covers::artist_image_urls(
        dbs,
        &[(
            artist.id.clone(),
            artist.image_url.clone().unwrap_or_default(),
        )],
    )
    .await?;
    let local_artist_image = artist_images.get(&artist.id).cloned();
    Ok(PageHeader {
        title: artist.name.clone(),
        subtitle,
        meta: String::new(),
        // Hero surfaces paint the untouched original; the rows further down
        // keep their thumbnail URLs.
        cover_url: local_artist_image
            .unwrap_or_else(|| crate::covers::url_for(artist.cover_art.as_deref(), &covers)),
        cover_remote: artist.image_url.clone().unwrap_or(cover_remote),
        collage: Vec::new(),
        collage_remote: Vec::new(),
        collage_art: Vec::new(),
        cover_art: artist.cover_art.clone().unwrap_or_default(),
        rating: 0,
        starred: artist.starred.is_some(),
    })
}

pub(crate) async fn search_rows(
    query: &str,
    offline: bool,
    limit: usize,
) -> anyhow::Result<(Vec<crate::model::Row>, bool)> {
    use crate::model::{Row, RowKind};

    let dbs = crate::app::dbs().ok_or_else(|| anyhow::anyhow!("databases not ready"))?;
    let results = crate::browse::search(&dbs, query, offline, limit.max(1)).await?;
    let most_played = results.most_played;
    let mut rows = Vec::new();

    for artist in results.artists.iter().take(limit) {
        rows.push(Row {
            item: crate::model::ItemMeta {
                id: artist.id.clone(),
                title: artist.name.clone(),
                cover_url: artist.cover.clone(),
                cover_remote: artist.cover_remote.clone(),
                album_id: String::new(),
            },
            track: String::new(),
            disc_number: None,
            kind: RowKind::Artist,
            subtitle: artist.meta(),
            meta: String::new(),
            song_id: String::new(),
            starred: artist.starred,
            rating: artist.rating,
        });
    }
    for album in results.albums.iter().take(limit) {
        let meta = if album.year > 0 {
            format!("{} · {}", album.year, album.meta())
        } else {
            album.meta()
        };
        rows.push(Row {
            item: crate::model::ItemMeta {
                id: album.id.clone(),
                title: album.title.clone(),
                cover_url: album.cover.clone(),
                cover_remote: album.cover_remote.clone(),
                album_id: album.id.clone(),
            },
            track: String::new(),
            disc_number: None,
            kind: RowKind::Album,
            subtitle: album.artist.clone(),
            meta,
            song_id: String::new(),
            starred: album.starred,
            rating: album.rating,
        });
    }
    for song in results.songs.iter().take(limit) {
        rows.push(Row {
            item: crate::model::ItemMeta {
                id: song.id.clone(),
                title: song.title.clone(),
                cover_url: song.cover.clone(),
                cover_remote: song.cover_remote.clone(),
                album_id: song.album_id.clone().unwrap_or_default(),
            },
            track: song
                .track
                .map(|track| track.to_string())
                .unwrap_or_default(),
            disc_number: None,
            kind: RowKind::Song,
            subtitle: song.subtitle(),
            meta: if most_played {
                if song.play_count == 1 {
                    "1 play".to_string()
                } else {
                    format!("{} plays", song.play_count)
                }
            } else {
                song.meta()
            },
            song_id: song.id.clone(),
            starred: song.starred,
            rating: 0,
        });
    }
    for playlist in results.playlists.iter().take(limit) {
        rows.push(Row {
            item: crate::model::ItemMeta {
                id: playlist.id.clone(),
                title: playlist.name.clone(),
                cover_url: playlist.cover.clone(),
                cover_remote: playlist.cover_remote.clone(),
                album_id: String::new(),
            },
            track: String::new(),
            disc_number: None,
            kind: RowKind::Playlist,
            subtitle: playlist.subtitle.clone(),
            meta: playlist.meta.clone(),
            song_id: String::new(),
            starred: false,
            rating: 0,
        });
    }
    Ok((rows, most_played))
}

pub(crate) async fn queue_for_song(
    song_id: &str,
    order: &str,
    offline: bool,
) -> anyhow::Result<(Vec<crate::player::Track>, usize)> {
    let dbs = crate::app::dbs().ok_or_else(|| anyhow::anyhow!("databases not ready"))?;
    crate::queue::library_queue(&dbs, song_id, order, offline).await
}

pub(crate) fn send_event(tx: &UnboundedSender<Event>, event: Event) {
    _ = tx.send(event);
}

/// Emits `DownloadSettled` after dropping the downloaded-catalog cache: the
/// ledger just changed, and a `Downloaded` / offline reload triggered by the
/// UI must see the new rows immediately rather than a stale 2 s snapshot.
pub(crate) fn send_download_settled(tx: &UnboundedSender<Event>) {
    crate::offline::clear_cache();
    send_event(tx, Event::DownloadSettled);
}

/// RAII guard that guarantees [`send_download_settled`] is emitted when a
/// download task exits on any branch (including early returns and cancellation).
pub(crate) struct DownloadSettledGuard {
    tx: UnboundedSender<Event>,
}

impl DownloadSettledGuard {
    pub(crate) fn new(tx: UnboundedSender<Event>) -> Self {
        Self { tx }
    }
}

impl Drop for DownloadSettledGuard {
    fn drop(&mut self) {
        send_download_settled(&self.tx);
    }
}

pub(crate) fn emit_queue(
    tx: &UnboundedSender<Event>,
    result: Result<Vec<crate::player::Track>, anyhow::Error>,
    start: usize,
    context: &str,
) {
    match result {
        Ok(tracks) => send_event(tx, Event::Queue { tracks, start }),
        Err(err) => send_event(tx, Event::Error(format!("{context}: {err:#}"))),
    }
}

pub(crate) fn emit_queue_pair(
    tx: &UnboundedSender<Event>,
    result: Result<(Vec<crate::player::Track>, usize), anyhow::Error>,
    context: &str,
) {
    match result {
        Ok((tracks, start)) => emit_queue(tx, Ok(tracks), start, context),
        Err(err) => emit_queue(tx, Err(err), 0, context),
    }
}

pub(crate) fn emit_append(
    tx: &UnboundedSender<Event>,
    result: Result<Vec<crate::player::Track>, anyhow::Error>,
    context: &str,
) {
    match result {
        Ok(tracks) => send_event(tx, Event::QueueAppend { tracks }),
        Err(err) => send_event(tx, Event::Error(format!("{context}: {err:#}"))),
    }
}

fn html_tag_len(after_lt: &str) -> Option<usize> {
    let mut chars = after_lt.chars();
    let first = chars.next()?;
    let valid_start = first.is_ascii_alphabetic()
        || first == '!'
        || (first == '/' && chars.next().is_some_and(|ch| ch.is_ascii_alphabetic()));
    if !valid_start {
        return None;
    }
    let close = after_lt.find('>')?;
    if after_lt[..close].contains('<') {
        return None;
    }
    Some(close + 1)
}

pub(crate) fn plain_notes(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(lt) = rest.find('<') {
        out.push_str(&rest[..lt]);
        let after_lt = &rest[lt + 1..];
        if let Some(tag_len) = html_tag_len(after_lt) {
            rest = &after_lt[tag_len..];
        } else {
            out.push('<');
            rest = after_lt;
        }
    }
    out.push_str(rest);
    out.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::collections::{HashMap, HashSet};
    use std::str::FromStr as _;

    use crate::model::{
        ArtistScope, ArtistView, PageDescriptor, PageKind, Row, RowKind, Section, SectionKind,
    };

    #[test]
    fn plain_notes_preserves_literal_angle_brackets_and_strips_valid_tags() {
        assert_eq!(plain_notes("A <3 B and <b>bold</b>"), "A <3 B and bold");
        assert_eq!(
            plain_notes("Bio with trailing <unclosed tag"),
            "Bio with trailing <unclosed tag"
        );
        assert_eq!(
            plain_notes("<p>Hello <a href=\"https://example.test\">world</a> &amp; friends!</p>"),
            "Hello world & friends!"
        );
    }

    #[test]
    fn download_settled_guard_emits_on_early_drop() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        {
            let _guard = DownloadSettledGuard::new(tx);
        }
        assert!(matches!(rx.try_recv(), Ok(Event::DownloadSettled)));
    }

    // ------------------------------------------------------------------
    // ArtistEntry (R2): artist page payload, orders, filters and alignment.
    // ------------------------------------------------------------------

    /// A migrated in-memory `library.db` (artists/albums/songs, the tables the
    /// artist page reads).
    async fn library_pool() -> sqlx::SqlitePool {
        let options = sqlx::sqlite::SqliteConnectOptions::from_str("sqlite::memory:")
            .expect("memory database url");
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("memory pool");
        sqlx::migrate!("./migrations_library")
            .run(&pool)
            .await
            .expect("library migrations");
        // The artist page payload reads the download ledger for its
        // availability snapshot; the single-pool fixture mirrors that table.
        sqlx::raw_sql(
            "CREATE TABLE download (
                song_id TEXT PRIMARY KEY,
                state TEXT NOT NULL,
                error TEXT,
                rule_id TEXT,
                requested_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            )",
        )
        .execute(&pool)
        .await
        .expect("download table");
        pool
    }

    /// Every [`crate::db::Dbs`] surface on one migrated library pool. The
    /// fixtures carry no cover ids, so the cover maps stay empty and never
    /// touch the media schema.
    fn dbs_on(pool: &sqlx::SqlitePool) -> crate::db::Dbs {
        crate::db::Dbs {
            credentials: pool.clone(),
            library: pool.clone(),
            sync: pool.clone(),
            search: pool.clone(),
            covers: pool.clone(),
            media: pool.clone(),
            lyrics: pool.clone(),
            colors: pool.clone(),
            status: pool.clone(),
            artist_user: pool.clone(),
            download: pool.clone(),
            playlist: pool.clone(),
        }
    }

    /// The fake downloaded catalog the payload tests inject. The real
    /// [`crate::offline::Filter`] is only reachable through the process-wide
    /// [`crate::offline::load`] cache, whose serialization lock lives in
    /// `src/test/common.rs` (out of this segment's write scope).
    #[derive(Default)]
    struct FakeDownloaded {
        albums: HashMap<String, i64>,
        songs: HashSet<String>,
    }

    impl FakeDownloaded {
        fn albums(counts: &[(&str, i64)]) -> Self {
            Self {
                albums: counts
                    .iter()
                    .map(|(id, count)| ((*id).to_string(), *count))
                    .collect(),
                songs: HashSet::new(),
            }
        }

        fn songs(ids: &[&str]) -> Self {
            Self {
                albums: HashMap::new(),
                songs: ids.iter().map(|id| (*id).to_string()).collect(),
            }
        }
    }

    impl DownloadedLookup for FakeDownloaded {
        fn contains_album(&self, id: &str) -> bool {
            self.albums.contains_key(id)
        }

        fn contains_song(&self, id: &str) -> bool {
            self.songs.contains(id)
        }

        fn album_count(&self, id: &str) -> Option<i64> {
            self.albums.get(id).copied()
        }
    }

    fn row_ids(rows: &[Row]) -> Vec<&str> {
        rows.iter().map(|row| row.id.as_str()).collect()
    }

    fn section_pairs(sections: &[Section]) -> Vec<(&str, usize)> {
        sections
            .iter()
            .map(|section| (section.label.as_str(), section.count))
            .collect()
    }

    /// Section spans must partition the painted rows exactly: contiguous
    /// `data_start`, positive counts and `sum(count) == rows`.
    fn assert_sections_partition(sections: &[Section], rows: usize) {
        assert_eq!(
            sections.iter().map(|section| section.count).sum::<usize>(),
            rows,
            "section counts must cover every data row"
        );
        let mut start = 0usize;
        for section in sections {
            assert!(section.count > 0, "empty section {:?}", section.label);
            assert_eq!(
                section.data_start, start,
                "section {:?} is not contiguous",
                section.label
            );
            start += section.count;
        }
        assert_eq!(start, rows);
    }

    fn album_order_index(order: &str) -> usize {
        crate::library::ARTIST_ALBUM_ORDERS
            .iter()
            .position(|candidate| *candidate == order)
            .expect("artist album order")
    }

    fn song_order_index(order: &str) -> usize {
        crate::library::ARTIST_SONG_ORDERS
            .iter()
            .position(|candidate| *candidate == order)
            .expect("artist song order")
    }

    /// Four albums across years/letters/months, an empty artist and another
    /// artist's album.
    async fn seed_albums(pool: &sqlx::SqlitePool) {
        for (id, name, album_count) in [
            ("ar1", "Radiohead", 4),
            ("ar2", "Other", 1),
            ("ar-empty", "Nobody", 0),
        ] {
            sqlx::query("INSERT INTO artists (id, name, album_count) VALUES (?1, ?2, ?3)")
                .bind(id)
                .bind(name)
                .bind(album_count)
                .execute(pool)
                .await
                .expect("insert artist");
        }
        // (id, artist_id, title, year, created, song_count)
        for (id, artist_id, title, year, created, song_count) in [
            (
                "al-name",
                "ar1",
                "Amnesiac",
                Some(2001),
                Some("2024-05-01T00:00:00Z"),
                3,
            ),
            (
                "al-kid",
                "ar1",
                "Kid A",
                Some(2000),
                Some("2026-01-15T00:00:00Z"),
                5,
            ),
            ("al-hash", "ar1", "10 Steps", Some(0), Some(""), 1),
            (
                "al-untitled",
                "ar1",
                "",
                None,
                Some("2026-01-20T00:00:00Z"),
                2,
            ),
            (
                "al-other",
                "ar2",
                "The Bends",
                Some(1995),
                Some("1995-01-01T00:00:00Z"),
                12,
            ),
        ] {
            sqlx::query(
                "INSERT INTO albums (id, artist_id, name, artist, year, song_count, created)
                 VALUES (?1, ?2, ?3, 'Radiohead', ?4, ?5, ?6)",
            )
            .bind(id)
            .bind(artist_id)
            .bind(title)
            .bind(year)
            .bind(song_count)
            .bind(created)
            .execute(pool)
            .await
            .expect("insert album");
        }
    }

    /// Six songs by `ar1` across three albums plus another artist's song.
    async fn seed_songs(pool: &sqlx::SqlitePool) {
        for (id, name, album_count) in [
            ("ar1", "Radiohead", 3),
            ("ar2", "Other", 1),
            ("ar-empty", "Nobody", 0),
        ] {
            sqlx::query("INSERT INTO artists (id, name, album_count) VALUES (?1, ?2, ?3)")
                .bind(id)
                .bind(name)
                .bind(album_count)
                .execute(pool)
                .await
                .expect("insert artist");
        }
        for (id, artist_id, name) in [
            ("al-empty", "ar1", ""),
            ("al-alpha", "ar1", "Alpha Album"),
            ("al-beta", "ar1", "Beta Album"),
            ("al-foreign", "ar2", "Foreign"),
        ] {
            sqlx::query(
                "INSERT INTO albums (id, artist_id, name, artist) VALUES (?1, ?2, ?3, 'Radiohead')",
            )
            .bind(id)
            .bind(artist_id)
            .bind(name)
            .execute(pool)
            .await
            .expect("insert album");
        }
        // (id, album_id, album text, disc, track, title, year, created)
        for (id, album_id, album, disc, track, title, year, created) in [
            (
                "s-zulu",
                "al-empty",
                None,
                None,
                1,
                "Zulu",
                Some(2026),
                Some("2026-01-20T00:00:00Z"),
            ),
            (
                "s-beta",
                "al-alpha",
                Some("Alpha Album"),
                Some(1),
                1,
                "Beta",
                Some(2001),
                Some("2024-05-01T00:00:00Z"),
            ),
            (
                "s-gamma",
                "al-alpha",
                Some("Alpha Album"),
                Some(2),
                1,
                "Gamma",
                Some(2000),
                Some("2026-01-15T00:00:00Z"),
            ),
            (
                "s-alpha",
                "al-beta",
                Some("Beta Album"),
                None,
                1,
                "alpha",
                None,
                Some(""),
            ),
            (
                "s-epsilon",
                "al-beta",
                Some("Beta Album"),
                Some(1),
                1,
                "Charlie",
                Some(2025),
                Some("2024-05-09T00:00:00Z"),
            ),
            (
                "s-delta",
                "al-beta",
                Some("Beta Album"),
                Some(0),
                2,
                "Delta",
                Some(0),
                None,
            ),
            (
                "s-foreign",
                "al-foreign",
                Some("Foreign"),
                Some(1),
                1,
                "Foreign Song",
                Some(2026),
                Some("2026-02-01T00:00:00Z"),
            ),
        ] {
            sqlx::query(
                "INSERT INTO songs
                     (id, album_id, artist_id, title, artist, album, disc_number, track, year, created)
                 VALUES (?1, ?2, 'ar1', ?3, 'Radiohead', ?4, ?5, ?6, ?7, ?8)",
            )
            .bind(id)
            .bind(album_id)
            .bind(title)
            .bind(album)
            .bind(disc)
            .bind(track)
            .bind(year)
            .bind(created)
            .execute(pool)
            .await
            .expect("insert song");
        }
    }

    /// R2 §2.1: the artist page's album scope honours every ARTIST_ALBUM_ORDERS
    /// order and ships sections that partition its rows.
    #[tokio::test]
    async fn artist_album_payload_orders_rows_and_sections() {
        let pool = library_pool().await;
        seed_albums(&pool).await;
        let dbs = dbs_on(&pool);
        let descriptor = PageDescriptor::new(PageKind::Artist, "ar1");
        for (order, expected_rows, expected_sections) in [
            (
                "Year",
                vec!["al-name", "al-kid", "al-untitled", "al-hash"],
                vec![("2001", 1), ("2000", 1), ("Unknown Year", 2)],
            ),
            (
                "Name",
                vec!["al-hash", "al-name", "al-kid", "al-untitled"],
                vec![("#", 1), ("A", 1), ("K", 1), ("Unknown Album", 1)],
            ),
            (
                "Recent",
                vec!["al-untitled", "al-kid", "al-name", "al-hash"],
                vec![("January 2026", 2), ("May 2024", 1), ("Unknown Date", 1)],
            ),
        ] {
            let view = ArtistView::new(ArtistScope::Albums, album_order_index(order));
            let data = artist_page_data(&dbs, &descriptor, view, false)
                .await
                .expect("artist album payload");
            assert_eq!(data.artist_view, Some(view), "{order} view");
            assert_eq!(row_ids(&data.rows), expected_rows, "{order} row order");
            assert_eq!(
                section_pairs(&data.sections),
                expected_sections,
                "{order} sections"
            );
            assert_sections_partition(&data.sections, data.rows.len());
            assert!(data.rows.iter().all(|row| row.kind == RowKind::Album));
            assert_eq!(data.header.title, "Radiohead");
            assert_eq!(
                data.header.subtitle,
                albums_label(4),
                "{order} keeps the artist album count"
            );
            // The shared row builder formats album rows exactly like the
            // library (N-08 metadata parity).
            let kid = data
                .rows
                .iter()
                .find(|row| row.id == "al-kid")
                .expect("Kid A row");
            assert_eq!(kid.subtitle, "Radiohead · 2000");
            assert_eq!(kid.meta, "5 tracks");
        }

        // The empty artist paints an empty projection; an unknown id is an
        // error instead of a blank page.
        let empty = artist_page_data(
            &dbs,
            &PageDescriptor::new(PageKind::Artist, "ar-empty"),
            ArtistView::default(),
            false,
        )
        .await
        .expect("empty artist payload");
        assert!(empty.rows.is_empty());
        assert!(empty.sections.is_empty());
        assert_eq!(empty.header.subtitle, albums_label(0));
        assert!(
            artist_page_data(
                &dbs,
                &PageDescriptor::new(PageKind::Artist, "missing"),
                ArtistView::default(),
                false,
            )
            .await
            .is_err()
        );
    }

    /// R2 §2.1: the artist page's song scope honours every ARTIST_SONG_ORDERS
    /// order — album runs for `Album`, bucketed headers for the rest — with the
    /// section spans partitioning the rows.
    #[tokio::test]
    async fn artist_song_payload_orders_rows_and_sections() {
        let pool = library_pool().await;
        seed_songs(&pool).await;
        let dbs = dbs_on(&pool);
        let descriptor = PageDescriptor::new(PageKind::Artist, "ar1");
        for (order, expected_rows, expected_sections) in [
            (
                "Album",
                vec![
                    "s-zulu",
                    "s-beta",
                    "s-gamma",
                    "s-alpha",
                    "s-epsilon",
                    "s-delta",
                ],
                vec![("Unknown Album", 1), ("Alpha Album", 2), ("Beta Album", 3)],
            ),
            (
                "Name",
                vec![
                    "s-alpha",
                    "s-beta",
                    "s-epsilon",
                    "s-delta",
                    "s-gamma",
                    "s-zulu",
                ],
                vec![("A", 1), ("B", 1), ("C", 1), ("D", 1), ("G", 1), ("Z", 1)],
            ),
            (
                "Year",
                vec![
                    "s-zulu",
                    "s-epsilon",
                    "s-beta",
                    "s-gamma",
                    "s-alpha",
                    "s-delta",
                ],
                vec![
                    ("2026", 1),
                    ("2025", 1),
                    ("2001", 1),
                    ("2000", 1),
                    ("Unknown Year", 2),
                ],
            ),
            (
                "Recent",
                vec![
                    "s-zulu",
                    "s-gamma",
                    "s-epsilon",
                    "s-beta",
                    "s-alpha",
                    "s-delta",
                ],
                vec![("January 2026", 2), ("May 2024", 2), ("Unknown Date", 2)],
            ),
        ] {
            let view = ArtistView::new(ArtistScope::Songs, song_order_index(order));
            let data = artist_page_data(&dbs, &descriptor, view, false)
                .await
                .expect("artist song payload");
            assert_eq!(data.artist_view, Some(view), "{order} view");
            assert_eq!(row_ids(&data.rows), expected_rows, "{order} row order");
            assert_eq!(
                section_pairs(&data.sections),
                expected_sections,
                "{order} sections"
            );
            assert_sections_partition(&data.sections, data.rows.len());
            assert!(data.rows.iter().all(|row| row.kind == RowKind::Song));
            assert_eq!(data.header.title, "Radiohead");
            assert_eq!(data.header.subtitle, songs_label(6));
            let beta = data
                .rows
                .iter()
                .find(|row| row.song_id == "s-beta")
                .expect("Beta row");
            assert_eq!(beta.subtitle, "Radiohead · Alpha Album");
            assert_eq!(beta.meta, "0:00");
        }

        let empty = artist_page_data(
            &dbs,
            &PageDescriptor::new(PageKind::Artist, "ar-empty"),
            ArtistView::new(ArtistScope::Songs, 0),
            false,
        )
        .await
        .expect("empty artist payload");
        assert!(empty.rows.is_empty());
        assert!(empty.sections.is_empty());
        assert_eq!(empty.header.subtitle, songs_label(0));
    }

    /// R2 §2.1: the album scope's `Downloaded` view filters the rows to the
    /// downloaded subset, reports downloaded track counts (N-08) and keeps the
    /// section spans aligned; offline mode takes the same path under any order.
    #[tokio::test]
    async fn artist_album_payload_downloaded_filter_and_counts() {
        let pool = library_pool().await;
        seed_albums(&pool).await;
        let dbs = dbs_on(&pool);
        let descriptor = PageDescriptor::new(PageKind::Artist, "ar1");
        let downloaded = FakeDownloaded::albums(&[("al-kid", 1), ("al-untitled", 3)]);
        let downloaded = &downloaded as &dyn DownloadedLookup;

        // `Downloaded`: alphabetical (the artist page's own Downloaded order)
        // filtered to the downloaded album subset.
        let view = ArtistView::new(
            ArtistScope::Albums,
            album_order_index(crate::library::DOWNLOADED_ORDER),
        );
        let data = artist_page_data_with_downloaded(
            &dbs,
            &descriptor,
            view,
            Some(downloaded),
            crate::model::ArtistAvailability::ALL,
        )
        .await
        .expect("downloaded album payload");
        assert_eq!(data.artist_view, Some(view));
        assert_eq!(row_ids(&data.rows), ["al-kid", "al-untitled"]);
        assert_eq!(
            section_pairs(&data.sections),
            [("K", 1), ("Unknown Album", 1)]
        );
        assert_sections_partition(&data.sections, data.rows.len());
        // N-08: the row meta reports the downloaded tracks, not the server's
        // full album size (`al-kid` has 5 songs, only 1 downloaded).
        let kid = data
            .rows
            .iter()
            .find(|row| row.id == "al-kid")
            .expect("Kid A row");
        assert_eq!(kid.meta, "1 tracks");
        let untitled = data
            .rows
            .iter()
            .find(|row| row.id == "al-untitled")
            .expect("untitled row");
        assert_eq!(untitled.meta, "3 tracks");
        assert_eq!(data.header.subtitle, albums_label(2));

        // Offline mode keeps the active order and only filters: `Year` over the
        // same downloaded subset stays year-descending.
        let view = ArtistView::new(ArtistScope::Albums, album_order_index("Year"));
        let data = artist_page_data_with_downloaded(
            &dbs,
            &descriptor,
            view,
            Some(downloaded),
            crate::model::ArtistAvailability::ALL,
        )
        .await
        .expect("offline artist album payload");
        assert_eq!(row_ids(&data.rows), ["al-kid", "al-untitled"]);
        assert_eq!(
            section_pairs(&data.sections),
            [("2000", 1), ("Unknown Year", 1)]
        );
        assert_sections_partition(&data.sections, data.rows.len());
        assert_eq!(data.header.subtitle, albums_label(2));

        // An empty downloaded subset paints no rows and no headers, but still
        // carries the active view so the UI's order strip keeps working.
        let empty = FakeDownloaded::default();
        let data = artist_page_data_with_downloaded(
            &dbs,
            &descriptor,
            view,
            Some(&empty as &dyn DownloadedLookup),
            crate::model::ArtistAvailability::ALL,
        )
        .await
        .expect("empty downloaded payload");
        assert!(data.rows.is_empty());
        assert!(data.sections.is_empty());
        assert_eq!(data.artist_view, Some(view));
        assert_eq!(data.header.subtitle, albums_label(0));

        // The filter decision mirrors the library row readers.
        assert!(downloaded_order_active(true, "Year"));
        assert!(downloaded_order_active(
            false,
            crate::library::DOWNLOADED_ORDER
        ));
        assert!(!downloaded_order_active(false, "Year"));
    }

    /// R2 §2.1: the song scope's `Downloaded` view keeps the album-major order
    /// (one header per album run of the retained list); a filtered grouped
    /// order buckets the same subset (the shape offline mode takes).
    #[tokio::test]
    async fn artist_song_payload_downloaded_filter_and_album_runs() {
        let pool = library_pool().await;
        seed_songs(&pool).await;
        let dbs = dbs_on(&pool);
        let descriptor = PageDescriptor::new(PageKind::Artist, "ar1");
        let downloaded = FakeDownloaded::songs(&["s-alpha", "s-beta", "s-gamma"]);
        let downloaded = &downloaded as &dyn DownloadedLookup;

        let view = ArtistView::new(
            ArtistScope::Songs,
            song_order_index(crate::library::DOWNLOADED_ORDER),
        );
        let data = artist_page_data_with_downloaded(
            &dbs,
            &descriptor,
            view,
            Some(downloaded),
            crate::model::ArtistAvailability::ALL,
        )
        .await
        .expect("downloaded song payload");
        assert_eq!(data.artist_view, Some(view));
        assert_eq!(row_ids(&data.rows), ["s-beta", "s-gamma", "s-alpha"]);
        assert_eq!(
            section_pairs(&data.sections),
            [("Alpha Album", 2), ("Beta Album", 1)]
        );
        assert_sections_partition(&data.sections, data.rows.len());
        assert_eq!(data.header.subtitle, songs_label(3));

        // `Name` while offline (or kept from before going offline): the same
        // retained subset, bucketed by the grouped section builder.
        let view = ArtistView::new(ArtistScope::Songs, song_order_index("Name"));
        let data = artist_page_data_with_downloaded(
            &dbs,
            &descriptor,
            view,
            Some(downloaded),
            crate::model::ArtistAvailability::ALL,
        )
        .await
        .expect("offline artist song payload");
        assert_eq!(row_ids(&data.rows), ["s-alpha", "s-beta", "s-gamma"]);
        assert_eq!(
            section_pairs(&data.sections),
            [("A", 1), ("B", 1), ("G", 1)]
        );
        assert_sections_partition(&data.sections, data.rows.len());

        let empty = FakeDownloaded::default();
        let data = artist_page_data_with_downloaded(
            &dbs,
            &descriptor,
            view,
            Some(&empty as &dyn DownloadedLookup),
            crate::model::ArtistAvailability::ALL,
        )
        .await
        .expect("empty downloaded payload");
        assert!(data.rows.is_empty());
        assert!(data.sections.is_empty());
        assert_eq!(data.artist_view, Some(view));
        assert_eq!(data.header.subtitle, songs_label(0));
    }

    /// The play path queues the same ordered, downloaded-filtered selection the
    /// artist page paints, so a clicked row's index names the played track.
    #[tokio::test]
    async fn play_artist_songs_selection_matches_the_page() {
        let pool = library_pool().await;
        seed_songs(&pool).await;
        let dbs = dbs_on(&pool);

        let songs = artist_songs_playable(&dbs, "ar1", "Name", false)
            .await
            .expect("playable artist songs");
        let played: Vec<&str> = songs.iter().map(|song| song.id.as_str()).collect();
        let view = ArtistView::new(ArtistScope::Songs, song_order_index("Name"));
        let data = artist_page_data(
            &dbs,
            &PageDescriptor::new(PageKind::Artist, "ar1"),
            view,
            false,
        )
        .await
        .expect("artist song payload");
        assert_eq!(played, row_ids(&data.rows));

        // A downloaded subset keeps the active order in both paths.
        let downloaded = FakeDownloaded::songs(&["s-alpha", "s-beta", "s-gamma"]);
        let filtered = artist_songs_for_view(
            &dbs,
            "ar1",
            "Name",
            Some(&downloaded as &dyn DownloadedLookup),
        )
        .await
        .expect("filtered artist songs");
        let filtered: Vec<&str> = filtered.iter().map(|song| song.id.as_str()).collect();
        assert_eq!(filtered, ["s-alpha", "s-beta", "s-gamma"]);
    }

    /// Non-artist pages keep their pre-R2 payload shape: no artist view and no
    /// backend sections (the album page's `Disc N` headers are built UI-side).
    #[tokio::test]
    async fn non_artist_page_payload_has_no_artist_view_or_sections() {
        let pool = library_pool().await;
        seed_songs(&pool).await;
        let dbs = dbs_on(&pool);
        let payload = page_data_on(
            &dbs,
            &PageDescriptor::new(PageKind::Album, "al-alpha"),
            None,
            false,
        )
        .await
        .expect("album page payload");
        assert_eq!(payload.header.title, "Alpha Album");
        assert_eq!(payload.rows.len(), 2);
        assert_eq!(payload.artist_view, None);
        assert!(
            payload.sections.is_empty(),
            "the album page's Disc headers are built UI-side"
        );
    }

    /// A stale grouped projection (the section query and the row query saw
    /// different catalog states) is repaired into one aligned span instead of
    /// shipping headers that disagree with the rows.
    #[test]
    fn misaligned_section_projection_falls_back_to_one_span() {
        let stale = vec![Section {
            label: "A".to_string(),
            kind: SectionKind::Letter,
            data_start: 0,
            count: 1,
        }];
        let repaired = aligned_sections(stale, 3, "Name");
        assert_eq!(
            section_pairs(&repaired),
            [("Name", 3)],
            "the fallback covers every ordered row"
        );
        assert_eq!(repaired[0].kind, SectionKind::Letter);
        assert_sections_partition(&repaired, 3);

        let year_fallback = aligned_sections(Vec::new(), 2, "Year");
        assert_eq!(year_fallback[0].kind, SectionKind::Year);
        assert_sections_partition(&year_fallback, 2);

        // A consistent projection (including the empty catalog) is untouched.
        let aligned = vec![Section {
            label: "A".to_string(),
            kind: SectionKind::Letter,
            data_start: 0,
            count: 2,
        }];
        assert_eq!(aligned_sections(aligned.clone(), 2, "Name"), aligned);
        assert!(aligned_sections(Vec::new(), 0, "Name").is_empty());
    }
}
