//! The window's colours: OxiMux's dark and light palettes (Apache-2.0, see NOTICE), registered with
//! gpui-component as the "Plugin Dyno" themes, following the system's light or dark.

use gpui_kit::component::{Theme, ThemeRegistry};
use gpui_kit::{App, Window};

pub fn apply(cx: &mut App) {
    let registry = ThemeRegistry::global_mut(cx);
    registry
        .load_themes_from_str(include_str!("../themes/plugin-dyno.json"))
        .expect("the themes parse");
    let dark = registry.themes()["Plugin Dyno Dark"].clone();
    let light = registry.themes()["Plugin Dyno Light"].clone();

    let theme = Theme::global_mut(cx);
    theme.dark_theme = dark;
    theme.light_theme = light;
    Theme::sync_system_appearance(None, cx);
}

/// Follows the system when it switches between light and dark.
pub fn follow_system(window: &mut Window, cx: &mut App) {
    Theme::sync_system_appearance(Some(window), cx);
}
