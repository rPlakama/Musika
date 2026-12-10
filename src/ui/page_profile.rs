//! One PageEntry scheme: kind differences are profile variables, not copies.

use crate::ui::state::{PageDescriptor, PageKind, Row, RowKind};

/// Shape knobs shared by every list row. A surface/model supplies the data;
/// flags decide which cells are materialized.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowFlags {
    pub show_cover: bool,
    pub show_subtitle: bool,
    pub show_length: bool,
    pub compact: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageSource {
    Album,
    ArtistAlbums,
    Playlist,
    Radio { seed_kind: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageAction {
    OpenAlbum,
    PlayAlbum,
    PlayPlaylist,
    PlayRadio,
    /// Queue an artist page's ordered/filtered song list from this row.
    PlayArtistSongs,
}

#[derive(Debug, Clone)]
pub struct PageProfile {
    pub kind: PageKind,
    pub source: PageSource,
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "only the GPUI unit tests exercise this helper")
    )]
    pub hero_cover: bool,
    pub collage: bool,
    pub notes: bool,
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "only the GPUI unit tests exercise this helper")
    )]
    pub rating: bool,
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "only the GPUI unit tests exercise this helper")
    )]
    pub favorite: bool,
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "only the GPUI unit tests exercise this helper")
    )]
    pub show_row_cover: bool,
    pub row_flags: RowFlags,
    pub empty_text: &'static str,
}

impl PageProfile {
    pub fn for_descriptor(descriptor: &PageDescriptor) -> Self {
        match descriptor.kind {
            PageKind::Album => Self {
                kind: PageKind::Album,
                source: PageSource::Album,
                hero_cover: true,
                collage: false,
                notes: true,
                rating: true,
                favorite: true,
                show_row_cover: false,
                row_flags: RowFlags {
                    show_cover: false,
                    show_subtitle: true,
                    show_length: true,
                    compact: true,
                },
                empty_text: "No tracks in this album",
            },
            PageKind::Artist => Self {
                kind: PageKind::Artist,
                source: PageSource::ArtistAlbums,
                hero_cover: true,
                collage: false,
                notes: true,
                rating: true,
                favorite: true,
                show_row_cover: true,
                row_flags: RowFlags {
                    show_cover: true,
                    show_subtitle: true,
                    show_length: true,
                    compact: true,
                },
                empty_text: "No albums by this artist",
            },
            PageKind::Playlist => Self {
                kind: PageKind::Playlist,
                source: PageSource::Playlist,
                hero_cover: false,
                collage: true,
                notes: false,
                rating: false,
                favorite: false,
                show_row_cover: true,
                row_flags: RowFlags {
                    show_cover: true,
                    show_subtitle: true,
                    show_length: true,
                    compact: true,
                },
                empty_text: "No tracks in this playlist",
            },
            PageKind::Radio => Self {
                kind: PageKind::Radio,
                source: PageSource::Radio {
                    seed_kind: descriptor
                        .radio_seed_kind
                        .clone()
                        .unwrap_or_else(|| "album".to_string()),
                },
                hero_cover: false,
                collage: true,
                notes: false,
                rating: false,
                favorite: false,
                show_row_cover: true,
                row_flags: RowFlags {
                    show_cover: true,
                    show_subtitle: true,
                    show_length: true,
                    compact: true,
                },
                empty_text: "No similar songs found",
            },
        }
    }

    pub fn row_action(&self, row: &Row) -> PageAction {
        match &self.source {
            PageSource::Album => PageAction::PlayAlbum,
            PageSource::ArtistAlbums => PageAction::OpenAlbum,
            PageSource::Playlist => PageAction::PlayPlaylist,
            PageSource::Radio { .. } => PageAction::PlayRadio,
        }
        .or_row(row, self.kind)
    }
}

impl PageAction {
    /// A page row overrides the page-level action by its own kind: an artist
    /// page lists albums (open the album) or songs (play the artist's list).
    fn or_row(self, row: &Row, kind: PageKind) -> PageAction {
        if kind != PageKind::Artist {
            return self;
        }
        match row.kind {
            RowKind::Album => PageAction::OpenAlbum,
            RowKind::Song => PageAction::PlayArtistSongs,
            RowKind::Artist | RowKind::Playlist => self,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::state::PageDescriptor;

    fn row(kind: RowKind) -> Row {
        Row {
            item: crate::model::ItemMeta {
                id: "r".into(),
                title: String::new(),
                cover_url: String::new(),
                cover_remote: String::new(),
                album_id: "a".into(),
            },
            track: String::new(),
            disc_number: None,
            kind,
            subtitle: String::new(),
            meta: String::new(),
            song_id: "s".into(),
            starred: false,
            rating: 0,
        }
    }

    #[test]
    fn profile_matrix() {
        let album = PageProfile::for_descriptor(&PageDescriptor::new(PageKind::Album, "a"));
        assert!(album.hero_cover && album.notes && album.rating && !album.show_row_cover);
        assert!(!album.row_flags.show_cover && album.row_flags.compact);
        let artist = PageProfile::for_descriptor(&PageDescriptor::new(PageKind::Artist, "ar"));
        assert!(artist.hero_cover && artist.notes && artist.show_row_cover);
        let playlist = PageProfile::for_descriptor(&PageDescriptor::new(PageKind::Playlist, "p"));
        assert!(playlist.collage && playlist.show_row_cover && !playlist.notes);
        let radio = PageProfile::for_descriptor(&PageDescriptor::radio("album", "s"));
        assert!(radio.collage && radio.show_row_cover && !radio.favorite);
    }

    #[test]
    fn rows_resolve_actions() {
        let artist = PageProfile::for_descriptor(&PageDescriptor::new(PageKind::Artist, "ar"));
        assert_eq!(
            artist.row_action(&row(RowKind::Album)),
            PageAction::OpenAlbum,
            "an artist page album row opens the album"
        );
        assert_eq!(
            artist.row_action(&row(RowKind::Song)),
            PageAction::PlayArtistSongs,
            "an artist page song row plays the artist's ordered list"
        );
        let album = PageProfile::for_descriptor(&PageDescriptor::new(PageKind::Album, "a"));
        assert_eq!(album.row_action(&row(RowKind::Song)), PageAction::PlayAlbum);
        let playlist = PageProfile::for_descriptor(&PageDescriptor::new(PageKind::Playlist, "p"));
        assert_eq!(
            playlist.row_action(&row(RowKind::Song)),
            PageAction::PlayPlaylist
        );
        let radio = PageProfile::for_descriptor(&PageDescriptor::radio("album", "s"));
        assert_eq!(radio.row_action(&row(RowKind::Song)), PageAction::PlayRadio);
        // Non-artist pages keep their page-level action for album rows too.
        assert_eq!(
            album.row_action(&row(RowKind::Album)),
            PageAction::PlayAlbum
        );
    }
}
