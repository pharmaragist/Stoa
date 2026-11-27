use gpui::Pixels;
use gpui_component::SemanticThemeTokens;

const MIN_ICON_SIZE_SCALE: f32 = 0.75;
const MAX_ICON_SIZE_SCALE: f32 = 1.5;

/// Presentation-only list options supplied by the settings popup.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayOptions {
    show_icons: bool,
    show_thumbnails: bool,
    icon_size_scale: f32,
}

impl Default for DisplayOptions {
    fn default() -> Self {
        Self {
            show_icons: true,
            show_thumbnails: false,
            icon_size_scale: 1.0,
        }
    }
}

impl DisplayOptions {
    pub fn new(show_icons: bool, show_thumbnails: bool, icon_size_scale: f32) -> Self {
        Self {
            show_icons,
            show_thumbnails,
            icon_size_scale: icon_size_scale.clamp(MIN_ICON_SIZE_SCALE, MAX_ICON_SIZE_SCALE),
        }
    }

    pub fn show_icons(self) -> bool {
        self.show_icons
    }

    pub fn show_thumbnails(self) -> bool {
        self.show_thumbnails
    }

    pub fn icon_size(self, tokens: &SemanticThemeTokens) -> Pixels {
        tokens.typography.sm.size * self.icon_size_scale
    }

    pub fn row_height(self, tokens: &SemanticThemeTokens) -> Pixels {
        let scale = self.icon_size_scale.max(1.0);
        (tokens.typography.sm.line_height + tokens.spacing.xs) * scale
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_scale_is_clamped() {
        let options = DisplayOptions::new(true, false, 9.0);
        assert_eq!(options.icon_size_scale, MAX_ICON_SIZE_SCALE);
        let options = DisplayOptions::new(true, false, 0.1);
        assert_eq!(options.icon_size_scale, MIN_ICON_SIZE_SCALE);
    }
}
