//! Semantic styles shared by the terminal views.

use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::border;
use ratatui::widgets::Block;

pub(crate) const ASCII_BORDER: border::Set<'static> = border::Set {
    top_left: "+",
    top_right: "+",
    bottom_left: "+",
    bottom_right: "+",
    vertical_left: "|",
    vertical_right: "|",
    horizontal_top: "-",
    horizontal_bottom: "-",
};

#[derive(Clone, Copy)]
pub(crate) enum Theme {
    TrueColor,
    Ansi256,
    Ansi16,
    Monochrome,
}

impl Theme {
    pub(crate) fn detect() -> Self {
        let term = std::env::var("TERM").unwrap_or_default();
        let color_term = std::env::var("COLORTERM").unwrap_or_default();
        if std::env::var_os("NO_COLOR").is_some() || term == "dumb" {
            Self::Monochrome
        } else if matches!(color_term.as_str(), "truecolor" | "24bit") {
            Self::TrueColor
        } else if term.contains("256color") {
            Self::Ansi256
        } else {
            Self::Ansi16
        }
    }

    pub(crate) fn canvas(self) -> Style {
        match self {
            Self::TrueColor => Style::default()
                .fg(Color::Rgb(230, 237, 243))
                .bg(Color::Rgb(16, 20, 24)),
            Self::Ansi256 => Style::default()
                .fg(Color::Indexed(255))
                .bg(Color::Indexed(233)),
            // Use the terminal's default foreground and background as a pair.
            Self::Ansi16 | Self::Monochrome => Style::default(),
        }
    }

    pub(crate) fn panel(self) -> Block<'static> {
        let block = Block::bordered()
            .style(self.surface())
            .border_style(self.status(Color::Rgb(57, 67, 76), 238))
            .title_style(self.accent());
        if matches!(self, Self::Monochrome) {
            block.border_set(ASCII_BORDER)
        } else {
            block
        }
    }

    fn surface(self) -> Style {
        match self {
            Self::TrueColor => Style::default().bg(Color::Rgb(23, 29, 35)),
            Self::Ansi256 => Style::default().bg(Color::Indexed(234)),
            Self::Ansi16 | Self::Monochrome => Style::default(),
        }
    }

    pub(crate) fn muted(self) -> Style {
        self.status(Color::Rgb(160, 171, 181), 249)
    }

    pub(crate) fn inactive(self) -> Style {
        self.status(Color::Rgb(137, 147, 156), 246)
    }

    pub(crate) fn accent(self) -> Style {
        let style = match self {
            Self::TrueColor => Style::default().fg(Color::Rgb(103, 213, 232)),
            Self::Ansi256 => Style::default().fg(Color::Indexed(80)),
            Self::Ansi16 | Self::Monochrome => Style::default(),
        };
        style.add_modifier(Modifier::BOLD)
    }

    pub(crate) fn chart(self) -> Style {
        match self {
            Self::TrueColor => Style::default().fg(Color::Rgb(67, 158, 174)),
            Self::Ansi256 => Style::default().fg(Color::Indexed(73)),
            Self::Ansi16 | Self::Monochrome => Style::default(),
        }
    }

    /// The unfilled part of a share bar.
    pub(crate) fn track(self) -> Style {
        self.status(Color::Rgb(41, 52, 60), 237)
    }

    pub(crate) fn selected(self) -> Style {
        match self {
            Self::TrueColor => self.accent().bg(Color::Rgb(41, 52, 60)),
            Self::Ansi256 => self.accent().bg(Color::Indexed(237)),
            Self::Ansi16 | Self::Monochrome => self.accent().add_modifier(Modifier::REVERSED),
        }
    }

    pub(crate) fn success(self) -> Style {
        self.status(Color::Rgb(126, 214, 160), 114)
    }

    pub(crate) fn warning(self) -> Style {
        self.status(Color::Rgb(229, 184, 92), 179)
    }

    pub(crate) fn error(self) -> Style {
        self.status(Color::Rgb(242, 139, 130), 210)
    }

    fn status(self, rgb: Color, ansi: u8) -> Style {
        match self {
            Self::TrueColor => Style::default().fg(rgb),
            Self::Ansi256 => Style::default().fg(Color::Indexed(ansi)),
            Self::Ansi16 | Self::Monochrome => Style::default(),
        }
    }
}
