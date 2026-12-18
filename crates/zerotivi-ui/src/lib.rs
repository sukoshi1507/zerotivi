// SPDX-License-Identifier: MIT
//! Software renderer of the ZeroTivi screens (320x170): a pixel canvas, Noto text, the building blocks of the
//! interface, the four languages and PNG screenshots.

// the drawing primitives take a position, a size and a style
#![allow(clippy::too_many_arguments)]

pub mod canvas;
pub mod demo;
pub mod font;
pub mod i18n;
pub mod screens;
pub mod screenshot;
pub mod style;
pub mod widgets;

pub use canvas::{Canvas, Rgb};
pub use font::Fonts;
pub use i18n::{Lang, Str};

pub const SCREEN_W: i32 = 320;
pub const SCREEN_H: i32 = 170;
