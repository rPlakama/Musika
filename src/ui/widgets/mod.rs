//! Shared UI primitives used by more than one surface.

pub mod cover_image;
pub mod empty_space;
pub mod marquee;
pub mod media;
pub mod retained_icon;
pub mod retained_text;

pub(crate) use empty_space::empty_space_ellipsis;
