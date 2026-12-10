#![allow(dead_code)]

use ratatui::style::Color;

pub const SURFACE_DIM: Color = Color::Rgb(30, 30, 46);
pub const SURFACE_BORDER: Color = Color::Rgb(69, 71, 90);

pub const PRIMARY: Color = Color::Rgb(137, 180, 250);
pub const PRIMARY_DIM: Color = Color::Rgb(88, 91, 112);
pub const SECONDARY: Color = Color::Rgb(180, 190, 254);

pub const SUCCESS: Color = Color::Rgb(166, 227, 161);
pub const SUCCESS_DIM: Color = Color::Rgb(116, 199, 136);
pub const INFO: Color = Color::Rgb(137, 220, 235);
pub const WARNING: Color = Color::Rgb(249, 226, 175);
pub const WARNING_BRIGHT: Color = Color::Rgb(250, 179, 135);
pub const MUTED: Color = Color::Rgb(147, 153, 178);
pub const MUTED_DIM: Color = Color::Rgb(108, 112, 134);

pub const TEXT: Color = Color::Rgb(205, 214, 244);
pub const TEXT_DIM: Color = Color::Rgb(166, 173, 200);
pub const TEXT_MUTED: Color = Color::Rgb(127, 132, 156);

pub const SELECTION_BG: Color = Color::Rgb(88, 91, 112);
pub const SELECTION_FG: Color = Color::Rgb(255, 255, 255);
pub const HIGHLIGHT: Color = Color::Rgb(249, 226, 175);
pub const HIGHLIGHT_FG: Color = Color::Rgb(30, 30, 46);

pub const MODAL_INFO: Color = Color::Rgb(137, 220, 235);
pub const MODAL_HELP: Color = Color::Rgb(203, 166, 247);
pub const MODAL_SETTINGS: Color = Color::Rgb(166, 227, 161);

pub const HEADER_BG: Color = Color::Rgb(49, 50, 68);
pub const HEADER_FG: Color = Color::Rgb(205, 214, 244);

/// A Label's colour in the terminal palette.
pub fn label_color(color: agent_history_lib::LabelColor) -> Color {
    use agent_history_lib::LabelColor;
    match color {
        LabelColor::Orange => Color::Rgb(250, 179, 135),
        LabelColor::Blue => Color::Rgb(137, 180, 250),
        LabelColor::Green => Color::Rgb(166, 227, 161),
        LabelColor::Purple => Color::Rgb(203, 166, 247),
        LabelColor::Teal => Color::Rgb(148, 226, 213),
        LabelColor::Pink => Color::Rgb(245, 194, 231),
        LabelColor::Gray => MUTED,
    }
}
