use super::*;

#[test]
fn bundled_light_tokens_use_matugen_roles() {
    let light = TokenSet::light();
    assert_eq!(light.colors.primary.to_hex(), "#6750a4");
    assert_eq!(light.colors.on_primary.to_hex(), "#ffffff");
    assert_eq!(light.colors.primary_container.to_hex(), "#eaddff");
    assert_eq!(light.colors.on_primary_container.to_hex(), "#21005d");
    assert_eq!(light.colors.surface_container_highest.to_hex(), "#e6e0e9");
    assert_eq!(light.colors.hover.to_hex(), "#e8def8");
    assert_eq!(light.colors.on_hover.to_hex(), "#1d192b");
}

#[test]
fn bundled_dark_tokens_use_matugen_roles() {
    let dark = TokenSet::dark();
    assert_eq!(dark.colors.primary.to_hex(), "#d0bcff");
    assert_eq!(dark.colors.on_primary.to_hex(), "#381e72");
    assert_eq!(dark.colors.primary_container.to_hex(), "#4f378b");
    assert_eq!(dark.colors.surface_container_highest.to_hex(), "#36343b");
    assert_eq!(dark.colors.hover.to_hex(), "#4a4458");
    assert_eq!(dark.colors.on_hover.to_hex(), "#e8def8");
    assert_ne!(dark.colors.surface, TokenSet::light().colors.surface);
}

#[test]
fn light_overrides_parse_from_toml() {
    let sets =
        parse_token_overrides("[light.colors]\nprimary = \"#123456\"\non_primary = \"#abcdef\"\n")
            .unwrap();
    assert_eq!(sets.light.colors.primary.to_hex(), "#123456");
    assert_eq!(sets.light.colors.on_primary.to_hex(), "#abcdef");
    assert_eq!(
        sets.light.colors.secondary,
        TokenSet::light().colors.secondary
    );
    assert_eq!(sets.dark, TokenSet::dark());
}

#[test]
fn dark_overrides_parse_from_toml() {
    let sets = parse_token_overrides("[dark.colors]\nsurface = \"#010203\"\n").unwrap();
    assert_eq!(sets.dark.colors.surface.to_hex(), "#010203");
    assert_eq!(
        sets.dark.colors.on_surface,
        TokenSet::dark().colors.on_surface
    );
    assert_eq!(sets.light, TokenSet::light());
}

#[test]
fn nested_overrides_merge_without_dropping_siblings() {
    let input = "[light.typography.body_medium]\nsize = 1.25\n\n[light.shape]\nmedium = 0.5\n";
    let sets = parse_token_overrides(input).unwrap();
    let defaults = TokenSet::light();
    assert_eq!(sets.light.typography.body_medium.size, Rem(1.25));
    assert_eq!(
        sets.light.typography.body_medium.line_height,
        defaults.typography.body_medium.line_height
    );
    assert_eq!(sets.light.shape.medium, Rem(0.5));
    assert_eq!(sets.light.shape.large, defaults.shape.large);
    assert_eq!(sets.light.colors, defaults.colors);
}

#[test]
fn motion_overrides_merge_into_both_modes() {
    let input = "[light.motion]\nduration_medium = 300\n\n[dark.motion]\nduration_long = 500\n";
    let sets = parse_token_overrides(input).unwrap();
    assert_eq!(sets.light.motion.duration_medium, 300);
    assert_eq!(
        sets.light.motion.duration_long,
        TokenSet::light().motion.duration_long
    );
    assert_eq!(sets.dark.motion.duration_long, 500);
    assert_eq!(
        sets.dark.motion.duration_medium,
        TokenSet::dark().motion.duration_medium
    );
}

#[test]
fn elevation_overrides_merge() {
    let input = "[dark.elevation.level2]\nblur = 0.75\nopacity = 0.4\n";
    let sets = parse_token_overrides(input).unwrap();
    assert_eq!(sets.dark.elevation.level2.blur, Rem(0.75));
    assert_eq!(sets.dark.elevation.level2.opacity, 0.4);
    assert_eq!(
        sets.dark.elevation.level2.offset_y,
        TokenSet::dark().elevation.level2.offset_y
    );
}

#[test]
fn unknown_color_role_is_rejected() {
    let result = parse_token_overrides("[light.colors]\nnot_a_role = \"#000000\"\n");
    assert!(result.is_err());
}

#[test]
fn invalid_color_is_rejected() {
    let result = parse_token_overrides("[dark.colors]\nprimary = \"not-a-color\"\n");
    assert!(result.is_err());
}

#[test]
fn unknown_mode_is_rejected() {
    let result = parse_token_overrides("[system.colors]\nprimary = \"#000000\"\n");
    assert!(result.is_err());
}

#[test]
fn hex_colors_round_trip_with_alpha() {
    let color = Color::parse("#12345680").unwrap();
    assert_eq!(color.to_hex(), "#12345680");
    assert_eq!(Color::parse("#abc").unwrap().to_hex(), "#aabbcc");
}

#[test]
fn tokens_merge_keeps_unmentioned_token_sets() {
    let patch: toml::Value = toml::from_str("[dark.colors]\nscrim = \"#112233\"\n").unwrap();
    let merged = TokenSets::default().merge(&patch).unwrap();
    assert_eq!(merged.dark.colors.scrim.to_hex(), "#112233");
    assert_eq!(merged.light, TokenSet::light());
}

#[test]
fn stable_element_ids_are_repeatable() {
    assert_eq!(theme_element_id("row"), theme_element_id("row"));
    assert_ne!(theme_element_id("row"), theme_element_id("cell"));
}

#[test]
fn default_token_path_is_under_stoa_config() {
    let path = default_token_path();
    assert!(path.ends_with("stoa/tokens.toml"));
}
