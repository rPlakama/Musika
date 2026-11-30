// Musika — a keyboard-driven music player.
// Copyright (C) 2026 rPlakama <rPlakama@proton.me>
//
// This program is free software; you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation; either version 2 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program; if not, see <https://www.gnu.org/licenses/>.

//! Typed wrappers for the [Subsonic REST API](https://www.subsonic.org/pages/api.jsp)
//! (protocol version 1.16.1), trimmed to the endpoints the tree actually
//! calls (ARC-7): browsing (`getIndexes`/`getArtist`/`getAlbum`, artist and
//! album info), lyrics (`getLyrics`, `getLyricsBySongId`, the extension
//! probe), favourites/ratings (`star`/`unstar`/`setRating`), `ping` and the
//! `stream` URL builder. Everything else was deleted with its response types;
//! the module carries no `allow(dead_code)` and `cargo check` is
//! warning-free.

use anyhow::{Context, Result};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::http_client::SubsonicClient;

// ---------------------------------------------------------------------------
// Deserialization helpers
// ---------------------------------------------------------------------------

/// Accepts both a single object and an array of objects for list fields.
fn one_or_many<'de, D, T>(deserializer: D) -> std::result::Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany<T> {
        // Many must be tried first: a JSON array (including `[]`) has to stay
        // an array. Serde can deserialize a struct from a sequence, so a
        // `One`-first definition turned `"album": []` into one default row
        // (an empty id) — which then failed every fetch in the sync.
        Many(Vec<T>),
        One(T),
    }

    Ok(match OneOrMany::deserialize(deserializer)? {
        OneOrMany::One(value) => vec![value],
        OneOrMany::Many(values) => values,
    })
}

/// Builds the query-pairs slice, skipping absent (`None`) options.
pub(crate) fn query(pairs: &[(&'static str, Option<String>)]) -> Vec<(&'static str, String)> {
    pairs
        .iter()
        .filter_map(|(key, value)| value.as_ref().map(|value| (*key, value.clone())))
        .collect()
}

/// Adds every value under `key` to `params`, preserving order.
fn push_all(
    params: &mut Vec<(&'static str, String)>,
    key: &'static str,
    values: impl IntoIterator<Item = impl ToString>,
) {
    for value in values {
        params.push((key, value.to_string()));
    }
}

/// Pulls `key` out of a response body and deserializes it, defaulting to an
/// empty model when the element is absent.
pub(crate) fn extract<T: DeserializeOwned + Default>(body: Value, key: &str) -> Result<T> {
    Ok(extract_opt(body, key)?.unwrap_or_default())
}

fn extract_opt<T: DeserializeOwned>(body: Value, key: &str) -> Result<Option<T>> {
    match body.get(key) {
        Some(value) if !value.is_null() => serde_json::from_value(value.clone())
            .with_context(|| format!("malformed `{key}` in response"))
            .map(Some),
        _ => Ok(None),
    }
}

impl SubsonicClient {
    async fn get_key<T: DeserializeOwned + Default>(
        &self,
        method: &str,
        params: &[(&str, String)],
        key: &str,
    ) -> Result<T> {
        let body = self.call::<Value>(method, params).await?;
        extract(body, key)
    }

    async fn get_key_opt<T: DeserializeOwned>(
        &self,
        method: &str,
        params: &[(&str, String)],
        key: &str,
    ) -> Result<Option<T>> {
        let body = self.call::<Value>(method, params).await?;
        extract_opt(body, key)
    }

    async fn call_ok(&self, method: &str, params: &[(&str, String)]) -> Result<()> {
        self.call::<Value>(method, params).await.map(|_| ())
    }
}

// ---------------------------------------------------------------------------
// Response models
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Indexes {
    #[serde(deserialize_with = "one_or_many")]
    pub shortcut: Vec<Artist>,
    #[serde(deserialize_with = "one_or_many")]
    pub index: Vec<Index>,
    #[serde(deserialize_with = "one_or_many")]
    pub child: Vec<Child>,
    pub last_modified: i64,
    pub ignored_articles: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Index {
    pub name: String,
    #[serde(deserialize_with = "one_or_many")]
    pub artist: Vec<Artist>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Artist {
    pub id: String,
    pub name: String,
    pub artist_image_url: Option<String>,
    pub starred: Option<String>,
    pub user_rating: Option<i32>,
    pub average_rating: Option<f64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ArtistID3 {
    pub id: String,
    pub name: String,
    pub cover_art: Option<String>,
    pub artist_image_url: Option<String>,
    pub album_count: i32,
    pub starred: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ArtistWithAlbumsID3 {
    #[serde(flatten)]
    pub artist: ArtistID3,
    #[serde(deserialize_with = "one_or_many")]
    pub album: Vec<AlbumID3>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AlbumID3 {
    pub id: String,
    pub name: String,
    pub artist: Option<String>,
    pub artist_id: Option<String>,
    pub cover_art: Option<String>,
    pub song_count: i32,
    pub duration: i32,
    pub play_count: Option<i64>,
    pub created: Option<String>,
    pub starred: Option<String>,
    pub user_rating: Option<i32>,
    pub year: Option<i32>,
    pub genre: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AlbumWithSongsID3 {
    #[serde(flatten)]
    pub album: AlbumID3,
    #[serde(deserialize_with = "one_or_many")]
    pub song: Vec<Child>,
}

/// The `playlist` element of `getPlaylists`/`getPlaylist` (ARC-44). The
/// dates are the server's ISO-8601 `changed`, used for the staleness check.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PlaylistID3 {
    pub id: String,
    pub name: String,
    pub comment: Option<String>,
    pub owner: Option<String>,
    pub public: Option<bool>,
    pub song_count: Option<i64>,
    pub duration: Option<i64>,
    pub created: Option<String>,
    pub changed: Option<String>,
    pub cover_art: Option<String>,
}

/// The `playlists` wrapper of `getPlaylists`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Playlists {
    #[serde(deserialize_with = "one_or_many")]
    pub playlist: Vec<PlaylistID3>,
}

/// `getPlaylist`: the ordered entries of one playlist. Consumed by the
/// playlist page (ARC-44 M2); the list half only needs `PlaylistID3`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PlaylistWithSongs {
    #[serde(deserialize_with = "one_or_many")]
    pub entry: Vec<Child>,
}

/// `getSimilarSongs` wrapper (ARC-RS-1): the seed song's neighbours.
///
/// Kept for the protocol round-trip tests; nothing calls `getSimilarSongs`
/// in the current radio implementation.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "only the Subsonic protocol tests construct this wrapper"
    )
)]
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SimilarSongs {
    #[serde(deserialize_with = "one_or_many")]
    pub song: Vec<Child>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Child {
    pub id: String,
    pub parent: Option<String>,
    pub is_dir: bool,
    pub title: String,
    pub album: Option<String>,
    pub artist: Option<String>,
    pub track: Option<i32>,
    pub year: Option<i32>,
    pub genre: Option<String>,
    pub cover_art: Option<String>,
    pub size: Option<i64>,
    pub content_type: Option<String>,
    pub suffix: Option<String>,
    pub transcoded_content_type: Option<String>,
    pub transcoded_suffix: Option<String>,
    pub duration: Option<i32>,
    pub bit_rate: Option<i32>,
    pub path: Option<String>,
    pub is_video: Option<bool>,
    pub user_rating: Option<i32>,
    pub average_rating: Option<f64>,
    pub play_count: Option<i64>,
    pub disc_number: Option<i32>,
    pub created: Option<String>,
    pub starred: Option<String>,
    pub album_id: Option<String>,
    pub artist_id: Option<String>,
    #[serde(rename = "type")]
    pub media_type: Option<String>,
    pub bookmark_position: Option<i64>,
    pub original_width: Option<i32>,
    pub original_height: Option<i32>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Lyrics {
    pub artist: Option<String>,
    pub title: Option<String>,
    pub value: String,
}

/// One entry of the OpenSubsonic `songLyrics` extension
/// (`getLyricsBySongId`): per-song lyrics, optionally time-synced.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct StructuredLyrics {
    pub display_artist: Option<String>,
    pub display_title: Option<String>,
    pub lang: Option<String>,
    /// `true` when every `line` carries a `start` timestamp.
    pub synced: bool,
    /// Milliseconds added to every `start` (OpenSubsonic `offset`).
    pub offset: Option<i64>,
    #[serde(deserialize_with = "one_or_many")]
    pub line: Vec<LyricLine>,
}

/// A single lyric line; `start` is present for synced lyrics.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LyricLine {
    pub start: Option<i64>,
    pub value: String,
}

/// Response payload of `getLyricsBySongId`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LyricsList {
    #[serde(deserialize_with = "one_or_many")]
    pub structured_lyrics: Vec<StructuredLyrics>,
}

/// An OpenSubsonic API extension advertised by `getOpenSubsonicExtensions`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct OpenSubsonicExtension {
    pub name: String,
    pub versions: Vec<i64>,
}

/// The `tokenInfo` payload of the OpenSubsonic `apiKeyAuthentication`
/// extension: the account that owns the presented API key.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TokenInfo {
    pub username: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AlbumInfo {
    pub notes: Option<String>,
    pub music_brainz_id: Option<String>,
    pub last_fm_url: Option<String>,
    pub small_image_url: Option<String>,
    pub medium_image_url: Option<String>,
    pub large_image_url: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ArtistInfoBase {
    pub biography: Option<String>,
    pub music_brainz_id: Option<String>,
    pub last_fm_url: Option<String>,
    pub small_image_url: Option<String>,
    pub medium_image_url: Option<String>,
    pub large_image_url: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ArtistInfo {
    #[serde(flatten)]
    pub info: ArtistInfoBase,
    #[serde(deserialize_with = "one_or_many")]
    pub similar_artist: Vec<Artist>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ArtistInfo2 {
    #[serde(flatten)]
    pub info: ArtistInfoBase,
    #[serde(deserialize_with = "one_or_many")]
    pub similar_artist: Vec<ArtistID3>,
}

// ---------------------------------------------------------------------------
// System
// ---------------------------------------------------------------------------

impl SubsonicClient {
    /// `ping` — checks connectivity and credentials; reports what the server
    /// says it is (the envelope's `type`/`serverVersion`).
    pub async fn ping(&self) -> Result<crate::http_client::ServerInfo> {
        let body = self.call::<Value>("ping", &[]).await?;
        Ok(crate::http_client::server_info(&body))
    }

    // -----------------------------------------------------------------------
    // Browsing
    // -----------------------------------------------------------------------

    /// `getIndexes` — artists organized by file structure.
    pub async fn get_indexes(
        &self,
        music_folder_id: Option<&str>,
        if_modified_since: Option<i64>,
    ) -> Result<Indexes> {
        let params = query(&[
            ("musicFolderId", music_folder_id.map(str::to_string)),
            ("ifModifiedSince", if_modified_since.map(|v| v.to_string())),
        ]);
        self.get_key("getIndexes", &params, "indexes").await
    }

    /// `getPlaylists` — the playlists the user may play. Never filter by
    /// `username`: Navidrome ignores it (ARC-44/P-4).
    pub async fn get_playlists(&self) -> Result<Vec<PlaylistID3>> {
        let lists: Playlists = self
            .get_key_opt("getPlaylists", &[], "playlists")
            .await?
            .unwrap_or_default();
        Ok(lists.playlist)
    }

    /// `getPlaylist` — the playlist plus its ordered `entry[]`. Duplicates
    /// and positions are preserved; full Child metadata feeds the page.
    pub async fn get_playlist(&self, id: &str) -> Result<PlaylistWithSongs> {
        let params = query(&[("id", Some(id.to_string()))]);
        self.get_key("getPlaylist", &params, "playlist").await
    }

    /// `createPlaylist` — posts a new server playlist with the given songs in
    /// order. The OpenSubsonic response may omit the playlist object; callers
    /// refresh the local list afterwards.
    pub async fn create_playlist(&self, name: &str, song_ids: &[String]) -> Result<()> {
        if song_ids.is_empty() {
            anyhow::bail!("a playlist needs at least one song");
        }
        let mut params: Vec<(&str, String)> = vec![("name", name.to_string())];
        push_all(&mut params, "songId", song_ids);
        self.call_ok("createPlaylist", &params).await
    }

    /// `deletePlaylist` — remove a whole server playlist.
    pub async fn delete_playlist(&self, id: &str) -> Result<()> {
        let params = query(&[("id", Some(id.to_string()))]);
        self.call_ok("deletePlaylist", &params).await
    }

    /// `updatePlaylist` — append songs to an existing server playlist.
    /// OpenSubsonic/Subsonic use repeated `songIdToAdd` parameters.
    pub async fn update_playlist_add(&self, id: &str, song_ids: &[String]) -> Result<()> {
        if song_ids.is_empty() {
            return Ok(());
        }
        let mut params: Vec<(&str, String)> = vec![("playlistId", id.to_string())];
        push_all(&mut params, "songIdToAdd", song_ids);
        self.call_ok("updatePlaylist", &params).await
    }

    /// `updatePlaylist` — remove entries from an existing server playlist.
    ///
    /// The Subsonic write parameter is the **index** of the entry, not its
    /// song id. Navidrome accepts `songIdToRemove` and returns `ok` but does
    /// nothing with it, so every caller must use the raw playlist positions.
    pub async fn update_playlist_remove_indexes(&self, id: &str, indexes: &[usize]) -> Result<()> {
        if indexes.is_empty() {
            return Ok(());
        }
        let mut params: Vec<(&str, String)> = vec![("playlistId", id.to_string())];
        push_all(&mut params, "songIndexToRemove", indexes);
        self.call_ok("updatePlaylist", &params).await
    }

    /// `getArtist` — artist details including albums.
    pub async fn get_artist(&self, id: &str) -> Result<ArtistWithAlbumsID3> {
        let params = query(&[("id", Some(id.to_string()))]);
        self.get_key("getArtist", &params, "artist").await
    }

    /// `getAlbum` — album details including songs.
    pub async fn get_album(&self, id: &str) -> Result<AlbumWithSongsID3> {
        let params = query(&[("id", Some(id.to_string()))]);
        self.get_key("getAlbum", &params, "album").await
    }

    /// `getArtistInfo` — biography, images and similar artists (last.fm).
    pub async fn get_artist_info(
        &self,
        id: &str,
        count: Option<u32>,
        include_not_present: Option<bool>,
    ) -> Result<ArtistInfo> {
        let params = query(&[
            ("id", Some(id.to_string())),
            ("count", count.map(|v| v.to_string())),
            (
                "includeNotPresent",
                include_not_present.map(|v| v.to_string()),
            ),
        ]);
        self.get_key("getArtistInfo", &params, "artistInfo").await
    }

    /// `getArtistInfo2` — like `getArtistInfo`, organized by ID3 tags.
    pub async fn get_artist_info2(
        &self,
        id: &str,
        count: Option<u32>,
        include_not_present: Option<bool>,
    ) -> Result<ArtistInfo2> {
        let params = query(&[
            ("id", Some(id.to_string())),
            ("count", count.map(|v| v.to_string())),
            (
                "includeNotPresent",
                include_not_present.map(|v| v.to_string()),
            ),
        ]);
        self.get_key("getArtistInfo2", &params, "artistInfo2").await
    }

    /// `getAlbumInfo2` — like `getAlbumInfo`, organized by ID3 tags.
    pub async fn get_album_info2(&self, id: &str) -> Result<AlbumInfo> {
        let params = query(&[("id", Some(id.to_string()))]);
        self.get_key("getAlbumInfo2", &params, "albumInfo").await
    }

    // -----------------------------------------------------------------------
    // Media retrieval (URL builders)
    // -----------------------------------------------------------------------

    /// `stream` with an optional bitrate cap and format for the playback
    /// quality setting. `0`/`None` asks for the original.
    pub fn stream_url_with_quality(
        &self,
        id: &str,
        max_bitrate: u32,
        format: Option<&str>,
    ) -> Result<reqwest::Url> {
        let mut params: Vec<(&str, String)> = vec![("id", id.to_string())];
        if max_bitrate > 0 {
            params.push(("maxBitRate", max_bitrate.to_string()));
        }
        if let Some(format) = format.filter(|format| !format.is_empty() && *format != "original") {
            params.push(("format", format.to_string()));
        }
        self.endpoint_url("stream", &params)
    }

    /// `scrobble` — report a play. `submission=false` is the now-playing
    /// notification; `true` is the completed play, optionally with its
    /// provider timestamp in milliseconds.
    pub async fn scrobble(&self, id: &str, submission: bool, time_ms: Option<i64>) -> Result<()> {
        let mut params: Vec<(&str, String)> = vec![
            ("id", id.to_string()),
            ("submission", submission.to_string()),
        ];
        if let Some(time) = time_ms {
            params.push(("time", time.to_string()));
        }
        self.call_ok("scrobble", &params).await
    }

    /// `getLyrics` — lyrics for a song (empty if not found).
    pub async fn get_lyrics(&self, artist: Option<&str>, title: Option<&str>) -> Result<Lyrics> {
        let params = query(&[
            ("artist", artist.map(str::to_string)),
            ("title", title.map(str::to_string)),
        ]);
        self.get_key("getLyrics", &params, "lyrics").await
    }

    /// `getLyricsBySongId` — OpenSubsonic `songLyrics` extension: per-song and
    /// optionally synced lyrics.
    pub async fn get_lyrics_by_song_id(&self, id: &str) -> Result<LyricsList> {
        let params = [("id", id.to_string())];
        self.get_key("getLyricsBySongId", &params, "lyricsList")
            .await
    }

    /// `getOpenSubsonicExtensions` — the extensions this server advertises, used
    /// to decide whether `getLyricsBySongId` / `apiKeyAuthentication` are
    /// available.
    pub async fn get_open_subsonic_extensions(&self) -> Result<Vec<OpenSubsonicExtension>> {
        self.get_key("getOpenSubsonicExtensions", &[], "openSubsonicExtensions")
            .await
    }

    /// `tokenInfo` — OpenSubsonic `apiKeyAuthentication` extension: the
    /// username the presented API key belongs to.
    pub async fn token_info(&self) -> Result<String> {
        let info: TokenInfo = self.get_key("tokenInfo", &[], "tokenInfo").await?;
        Ok(info.username)
    }

    // -----------------------------------------------------------------------
    // Media annotation
    // -----------------------------------------------------------------------

    /// `star` — stars songs, albums and/or artists.
    pub async fn star(&self, ids: &[&str], album_ids: &[&str], artist_ids: &[&str]) -> Result<()> {
        self.call_ok("star", &star_params(ids, album_ids, artist_ids))
            .await
    }

    /// `unstar` — removes stars from songs, albums and/or artists.
    pub async fn unstar(
        &self,
        ids: &[&str],
        album_ids: &[&str],
        artist_ids: &[&str],
    ) -> Result<()> {
        self.call_ok("unstar", &star_params(ids, album_ids, artist_ids))
            .await
    }

    /// `setRating` — sets a rating (1-5, or 0 to remove).
    pub async fn set_rating(&self, id: &str, rating: u8) -> Result<()> {
        let params = query(&[
            ("id", Some(id.to_string())),
            ("rating", Some(rating.to_string())),
        ]);
        self.call_ok("setRating", &params).await
    }
}

fn star_params<'a>(
    ids: &'a [&'a str],
    album_ids: &'a [&'a str],
    artist_ids: &'a [&'a str],
) -> Vec<(&'static str, String)> {
    let mut params: Vec<(&'static str, String)> = Vec::new();
    push_all(&mut params, "id", ids);
    push_all(&mut params, "albumId", album_ids);
    push_all(&mut params, "artistId", artist_ids);
    params
}
