use super::tokens::hex;
use super::*;

fn expected(value: &str) -> String {
    value.to_ascii_lowercase()
}

#[test]
fn bundled_light_tokens_use_matugen_roles() {
    let light = TokenSet::light();
    assert_eq!(light.colors.primary.to_hex(), expected(hex::LIGHT_PRIMARY));
    assert_eq!(
        light.colors.on_primary.to_hex(),
        expected(hex::LIGHT_ON_PRIMARY)
    );
    assert_eq!(
        light.colors.primary_container.to_hex(),
        expected(hex::LIGHT_PRIMARY_CONTAINER)
    );
    assert_eq!(
        light.colors.on_primary_container.to_hex(),
        expected(hex::LIGHT_ON_PRIMARY_CONTAINER)
    );
    assert_eq!(
        light.colors.surface_container_highest.to_hex(),
        expected(hex::LIGHT_SURFACE_CONTAINER_HIGHEST)
    );
    assert_eq!(light.colors.hover.to_hex(), expected(hex::LIGHT_HOVER));
    assert_eq!(
        light.colors.on_hover.to_hex(),
        expected(hex::LIGHT_ON_HOVER)
    );
}

#[test]
fn bundled_dark_tokens_use_matugen_roles() {
    let dark = TokenSet::dark();
    assert_eq!(dark.colors.primary.to_hex(), expected(hex::DARK_PRIMARY));
    assert_eq!(
        dark.colors.on_primary.to_hex(),
        expected(hex::DARK_ON_PRIMARY)
    );
    assert_eq!(
        dark.colors.primary_container.to_hex(),
        expected(hex::DARK_PRIMARY_CONTAINER)
    );
    assert_eq!(
        dark.colors.surface_container_highest.to_hex(),
        expected(hex::DARK_SURFACE_CONTAINER_HIGHEST)
    );
    assert_eq!(dark.colors.hover.to_hex(), expected(hex::DARK_HOVER));
    assert_eq!(dark.colors.on_hover.to_hex(), expected(hex::LIGHT_HOVER));
    assert_ne!(dark.colors.surface, TokenSet::light().colors.surface);
}

#[test]
fn color_roles_use_exact_luciole_names() {
    let value = toml::Value::try_from(ColorRoles::light()).unwrap();
    let mut names: Vec<&str> = value
        .as_table()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    names.sort_unstable();
    let mut expected_names = vec![
        "primary",
        "on_primary",
        "primary_container",
        "on_primary_container",
        "secondary",
        "on_secondary",
        "secondary_container",
        "on_secondary_container",
        "tertiary",
        "on_tertiary",
        "tertiary_container",
        "on_tertiary_container",
        "error",
        "on_error",
        "error_container",
        "on_error_container",
        "surface",
        "surface_dim",
        "surface_bright",
        "surface_tint",
        "surface_variant",
        "background",
        "on_background",
        "on_surface",
        "on_surface_variant",
        "surface_container_lowest",
        "surface_container_low",
        "surface_container",
        "surface_container_high",
        "surface_container_highest",
        "outline",
        "outline_variant",
        "inverse_surface",
        "inverse_on_surface",
        "inverse_primary",
        "primary_fixed",
        "primary_fixed_dim",
        "on_primary_fixed",
        "on_primary_fixed_variant",
        "secondary_fixed",
        "secondary_fixed_dim",
        "on_secondary_fixed",
        "on_secondary_fixed_variant",
        "tertiary_fixed",
        "tertiary_fixed_dim",
        "on_tertiary_fixed",
        "on_tertiary_fixed_variant",
        "shadow",
        "scrim",
        "hover",
        "on_hover",
    ];
    expected_names.sort_unstable();
    assert_eq!(names, expected_names);
    assert_eq!(ColorRoles::role_names().len(), expected_names.len());
}

#[test]
fn spacing_tokens_use_the_m3_grid() {
    let spacing = TokenSet::light().spacing;
    assert_eq!(spacing.none, Rem(0.));
    assert_eq!(spacing.xxs, Rem(0.125));
    assert_eq!(spacing.xs, Rem(0.25));
    assert_eq!(spacing.sm, Rem(0.5));
    assert_eq!(spacing.md, Rem(0.75));
    assert_eq!(spacing.lg, Rem(1.));
    assert_eq!(spacing.xl, Rem(1.5));
    assert_eq!(spacing.xxl, Rem(2.));
    assert_eq!(TokenSet::dark().spacing, spacing);
}

#[test]
fn shape_tokens_use_soft_hairline_radii() {
    let shape = TokenSet::light().shape;
    assert_eq!(shape.hairline, Rem(0.0625));
    assert_eq!(shape.extra_small, Rem(0.25));
    assert_eq!(shape.small, Rem(0.5));
    assert_eq!(shape.medium, Rem(0.75));
    assert_eq!(shape.large, Rem(1.));
    assert_eq!(shape.extra_large, Rem(1.75));
    assert_eq!(TokenSet::dark().shape, shape);
}

#[test]
fn view_metrics_are_derived_from_tokens() {
    let light = TokenSet::light();
    let metrics = light.metrics();
    assert_eq!(
        metrics.row_height,
        Rem(light.typography.body_medium.line_height.0 + light.spacing.sm.0)
    );
    assert_eq!(metrics.cell_padding_x, light.spacing.sm);
    assert_eq!(metrics.cell_padding_y, light.spacing.xs);
    assert_eq!(metrics.column_gap, light.spacing.xs);
    assert_eq!(metrics.border_width, light.shape.hairline);
    assert_eq!(metrics.panel_padding, light.spacing.lg);
    assert_eq!(metrics.icon_size, light.typography.body_large.line_height);
    assert_eq!(TokenSet::dark().metrics(), metrics);
}

#[test]
fn light_overrides_parse_from_toml() {
    let input = format!(
        "[light.colors]\nprimary = \"{}\"\non_primary = \"{}\"\n",
        hex::OVERRIDE_PRIMARY,
        hex::OVERRIDE_ON_PRIMARY
    );
    let sets = parse_token_overrides(&input).unwrap();
    assert_eq!(
        sets.light.colors.primary.to_hex(),
        expected(hex::OVERRIDE_PRIMARY)
    );
    assert_eq!(
        sets.light.colors.on_primary.to_hex(),
        expected(hex::OVERRIDE_ON_PRIMARY)
    );
    assert_eq!(
        sets.light.colors.secondary,
        TokenSet::light().colors.secondary
    );
    assert_eq!(sets.dark, TokenSet::dark());
}

#[test]
fn dark_overrides_parse_from_toml() {
    let input = format!("[dark.colors]\nsurface = \"{}\"\n", hex::OVERRIDE_SURFACE);
    let sets = parse_token_overrides(&input).unwrap();
    assert_eq!(
        sets.dark.colors.surface.to_hex(),
        expected(hex::OVERRIDE_SURFACE)
    );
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
fn spacing_overrides_merge_without_dropping_siblings() {
    let sets =
        parse_token_overrides("[light.spacing]\nxs = 0.5\n\n[dark.spacing]\nxl = 2.0\n").unwrap();
    assert_eq!(sets.light.spacing.xs, Rem(0.5));
    assert_eq!(sets.light.spacing.sm, Rem(0.5));
    assert_eq!(sets.dark.spacing.xl, Rem(2.));
    assert_eq!(sets.dark.spacing.xxl, Rem(2.));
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
    let input = format!("[light.colors]\nnot_a_role = \"{}\"\n", hex::BLACK);
    assert!(parse_token_overrides(&input).is_err());
}

#[test]
fn invalid_color_is_rejected() {
    let result = parse_token_overrides("[dark.colors]\nprimary = \"not-a-color\"\n");
    assert!(result.is_err());
}

#[test]
fn unknown_mode_is_rejected() {
    let input = format!("[system.colors]\nprimary = \"{}\"\n", hex::BLACK);
    assert!(parse_token_overrides(&input).is_err());
}

#[test]
fn mode_override_parses_from_token_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tokens.toml");
    std::fs::write(
        &path,
        format!(
            "mode = \"dark\"\n[dark.colors]\nsurface = \"{}\"\n",
            hex::OVERRIDE_SURFACE
        ),
    )
    .unwrap();
    let (sets, mode) = parse_token_file(&path).unwrap();
    assert_eq!(mode, Some(ThemeMode::Dark));
    assert_eq!(
        sets.dark.colors.surface.to_hex(),
        expected(hex::OVERRIDE_SURFACE)
    );
}

#[test]
fn invalid_mode_override_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tokens.toml");
    std::fs::write(&path, "mode = \"system\"\n").unwrap();
    assert!(parse_token_file(&path).is_err());
}

#[test]
fn missing_token_file_falls_back_to_bundled_without_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("missing-tokens.toml");
    let (loaded, mode, error) = load(&path);

    assert_eq!(loaded.sets, TokenSets::default());
    assert_eq!(loaded.source, TokenSource::Bundled);
    assert_eq!(mode, None);
    assert_eq!(error, None);
}

#[test]
fn malformed_token_file_falls_back_to_bundled_and_reports_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tokens.toml");
    std::fs::write(&path, "primary = \n").unwrap();
    let (loaded, mode, error) = load(&path);

    assert_eq!(loaded.sets, TokenSets::default());
    assert_eq!(loaded.source, TokenSource::Bundled);
    assert_eq!(mode, None);
    match error {
        Some(ThemeError::Load {
            path: error_path,
            message,
        }) => {
            assert_eq!(error_path, path);
            assert!(!message.is_empty());
        }
        other => panic!("expected a load error, got {other:?}"),
    }
}

#[test]
fn every_color_role_name_round_trips_through_toml() {
    let mut input = String::from("[light.colors]\n");
    for role in ColorRoles::role_names() {
        input.push_str(&format!("{role} = \"{}\"\n", hex::BLACK));
    }
    let sets = parse_token_overrides(&input).unwrap();
    let value = toml::Value::try_from(sets.light.colors).unwrap();
    let table = value.as_table().unwrap();

    assert_eq!(table.len(), ColorRoles::role_names().len());
    for role in ColorRoles::role_names() {
        assert_eq!(
            table.get(*role).and_then(toml::Value::as_str),
            Some(hex::BLACK)
        );
    }
}

#[test]
fn hex_colors_round_trip_with_alpha() {
    let color = Color::parse(hex::OVERRIDE_ALPHA).unwrap();
    assert_eq!(color.to_hex(), expected(hex::OVERRIDE_ALPHA));
    assert_eq!(
        Color::parse(hex::SHORT).unwrap().to_hex(),
        expected(hex::SHORT_EXPANDED)
    );
}

#[test]
fn tokens_merge_keeps_unmentioned_token_sets() {
    let input = format!("[dark.colors]\nscrim = \"{}\"\n", hex::OVERRIDE_SCRIM);
    let patch: toml::Value = toml::from_str(&input).unwrap();
    let merged = TokenSets::default().merge(&patch).unwrap();
    assert_eq!(
        merged.dark.colors.scrim.to_hex(),
        expected(hex::OVERRIDE_SCRIM)
    );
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

#[test]
fn load_generation_moves_forward_for_every_scheduled_load() {
    assert_ne!(begin_load(), begin_load());
}

#[test]
fn theme_errors_name_the_token_file() {
    let error = ThemeError::Load {
        path: std::path::PathBuf::from("tokens.toml"),
        message: "invalid".to_string(),
    };
    assert!(error.to_string().contains("tokens.toml"));
}
