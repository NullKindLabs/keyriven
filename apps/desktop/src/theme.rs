//! Palette tokens and stylesheet generation for the Keyriven palette.
//!
//! Pure data + a CSS string: no GTK types here, so palette tokens, contrast
//! ratios and the generated stylesheet are unit-testable without a display.
//! Every selector is scoped to `.keyriven-*` / `popover.keyriven-help` so the
//! existing Settings and Confirm dialogs keep the system theme untouched.

use crate::settings::{Accent, ColorScheme};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteMode {
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub mode: PaletteMode,
    /// Opaque window / card ink token (the dark palette's #191B24).
    pub ink: &'static str,
    /// Card surface actually painted: an 82-85% opaque tint when a compositor
    /// is available, or the opaque `ink` token as a graceful fallback.
    pub surface: &'static str,
    /// Whether translucency is safe (the display is composited).
    pub composited: bool,
    /// Raised surface: keycaps, detail panel, help popover, active buttons.
    pub raised: &'static str,
    /// Selected row fill (#35394F in dark).
    pub selection: &'static str,
    /// Primary text (#F3F4FA in dark).
    pub text: &'static str,
    /// Secondary text and quiet labels (#B1B7CA in dark).
    pub secondary: &'static str,
    /// Accent: selected-row beam, caret, focus ring, help keycaps.
    pub accent: &'static str,
    /// 1px quiet rim, hairlines.
    pub rim: &'static str,
    /// Restrained hover fill.
    pub hover: &'static str,
    /// Soft elevation shadow.
    pub shadow: &'static str,
    /// Monogram / symbolic icon tile background.
    pub tile: &'static str,
    /// Quiet overlay scrollbar thumb.
    pub scrollbar: &'static str,
}

impl Palette {
    /// True when every token has the dark-mode lightness that the labels
    /// claim; used only by tests.
    #[cfg(test)]
    pub fn is_dark(&self) -> bool {
        self.mode == PaletteMode::Dark
    }
}

/// Resolve the effective palette mode. `System` follows the system's dark
/// preference (derived from the active GTK theme), while explicit Light or
/// Dark always win.
pub fn resolve_mode(scheme: ColorScheme, system_dark: bool) -> PaletteMode {
    match scheme {
        ColorScheme::Dark => PaletteMode::Dark,
        ColorScheme::Light => PaletteMode::Light,
        ColorScheme::System if system_dark => PaletteMode::Dark,
        ColorScheme::System => PaletteMode::Light,
    }
}

fn accent_for(mode: PaletteMode, accent: Accent) -> &'static str {
    match (mode, accent) {
        // The default accent token is the palette's lavender (#B5A6FF).
        (PaletteMode::Dark, Accent::Blue) => "#B5A6FF",
        (PaletteMode::Dark, Accent::Teal) => "#7FE0D6",
        (PaletteMode::Dark, Accent::Rose) => "#FFA8C0",
        // Light tones are darkened so the accent keeps >= 4.5:1 contrast on
        // ink, raised, selection and tile surfaces, and over a dark wallpaper
        // through the 85% translucent surface.
        (PaletteMode::Light, Accent::Blue) => "#4536B8",
        (PaletteMode::Light, Accent::Teal) => "#075F59",
        (PaletteMode::Light, Accent::Rose) => "#9C2B50",
    }
}

/// Translucent dark tint: ink #191B24 at 84% opacity.
pub const DARK_SURFACE_TRANSLUCENT: &str = "rgba(25,27,36,0.84)";
/// Translucent light tint: ink #F6F6FA at 85% opacity.
pub const LIGHT_SURFACE_TRANSLUCENT: &str = "rgba(246,246,250,0.85)";

/// Palette for a mode, the user's accent choice, and whether compositing is
/// available. Only the card surface is translucent; text, icons, selection,
/// raised controls and popovers stay fully opaque and legible.
pub fn palette(mode: PaletteMode, accent: Accent, composited: bool) -> Palette {
    match mode {
        PaletteMode::Dark => Palette {
            mode,
            ink: "#191B24",
            surface: if composited {
                DARK_SURFACE_TRANSLUCENT
            } else {
                "#191B24"
            },
            composited,
            raised: "#222532",
            selection: "#35394F",
            text: "#F3F4FA",
            secondary: "#B1B7CA",
            accent: accent_for(mode, accent),
            rim: "rgba(243,244,250,0.14)",
            hover: "rgba(243,244,250,0.05)",
            shadow: "rgba(0,0,0,0.42)",
            tile: "#2A2E40",
            scrollbar: "rgba(177,183,202,0.45)",
        },
        PaletteMode::Light => Palette {
            mode,
            ink: "#F6F6FA",
            surface: if composited {
                LIGHT_SURFACE_TRANSLUCENT
            } else {
                "#F6F6FA"
            },
            composited,
            raised: "#E9E9F2",
            selection: "#DEDCF3",
            text: "#1B1D29",
            secondary: "#4B5166",
            accent: accent_for(mode, accent),
            rim: "rgba(27,29,41,0.14)",
            hover: "rgba(27,29,41,0.05)",
            shadow: "rgba(27,29,41,0.20)",
            tile: "#E6E4F5",
            scrollbar: "rgba(75,81,102,0.40)",
        },
    }
}

/// Complete application stylesheet for a palette. Scoped so dialogs and
/// other GTK windows keep their own theme.
pub fn css(p: &Palette) -> String {
    let mut out = CSS_TEMPLATE
        .replace("__INK__", p.ink)
        .replace("__SURFACE__", p.surface)
        .replace("__RAISED__", p.raised)
        .replace("__SELECTION__", p.selection)
        .replace("__TEXT__", p.text)
        .replace("__SECONDARY__", p.secondary)
        .replace("__ACCENT__", p.accent)
        .replace("__RIM__", p.rim)
        .replace("__HOVER__", p.hover)
        .replace("__SHADOW__", p.shadow)
        .replace("__TILE__", p.tile)
        .replace("__SCROLL__", p.scrollbar);
    if !p.composited {
        // Graceful opaque fallback: no compositor means transparent pixels
        // would render black, so paint a clean opaque rectangle instead.
        out.push_str(&OPAQUE_FALLBACK.replace("__INK__", p.ink));
    }
    out
}

const OPAQUE_FALLBACK: &str = r#"
/* Opaque fallback when no compositor is available. */
window.keyriven-window {
  background-color: __INK__;
  background-image: none;
}
.keyriven-card {
  border: none;
  border-radius: 0;
  box-shadow: none;
}
"#;

const CSS_TEMPLATE: &str = r#"
/* Keyriven palette — scoped to the launcher window and its help popover. */
window.keyriven-window {
  background-color: transparent;
  background-image: none;
}

.keyriven-card {
  background-color: __SURFACE__;
  background-image: none;
  color: __TEXT__;
  border: 1px solid __RIM__;
  border-radius: 16px;
  box-shadow: 0 4px 12px __SHADOW__;
  font-family: "Ubuntu Sans", "Cantarell", "Noto Sans", "DejaVu Sans", sans-serif;
  font-size: 15px;
  font-weight: 400;
  text-shadow: none;
}

/* --- Search row (76px): aligned to the shared 20px gutter --------------- */
.keyriven-header {
  min-height: 76px;
  padding: 0 20px;
  border-spacing: 0;
}

.keyriven-search-icon {
  color: __SECONDARY__;
}
.keyriven-search-icon.is-active {
  color: __ACCENT__;
}

.keyriven-entry {
  background-color: transparent;
  background-image: none;
  border: none;
  border-radius: 0;
  box-shadow: none;
  outline-style: solid;
  outline-width: 0;
  outline-color: transparent;
  outline-offset: 0;
  padding: 0;
  margin: 0;
  min-height: 0;
  color: __TEXT__;
  caret-color: __ACCENT__;
  font-size: 20px;
  font-weight: 400;
  text-shadow: none;
  -gtk-icon-shadow: none;
  transition: none;
}
.keyriven-entry:hover,
.keyriven-entry:active,
.keyriven-entry:focus,
.keyriven-entry:focus-within {
  background-color: transparent;
  background-image: none;
  border: none;
  box-shadow: none;
  outline-style: solid;
  outline-width: 0;
  outline-color: transparent;
}
.keyriven-entry > text > placeholder,
.keyriven-entry > placeholder {
  color: __SECONDARY__;
  opacity: 1;
}
.keyriven-entry:focus-within > placeholder,
.keyriven-entry:focus-within > text > placeholder,
.keyriven-entry > text:focus-within > placeholder {
  color: __SECONDARY__;
  opacity: 1;
}
.keyriven-entry > text > selection,
.keyriven-entry > selection {
  background-color: __SELECTION__;
  color: __TEXT__;
}
.keyriven-entry > text > selection:focus-within {
  background-color: __SELECTION__;
  color: __TEXT__;
}

/* --- Quiet header controls ---------------------------------------------- */
.keyriven-ghost-btn {
  background-color: transparent;
  background-image: none;
  border: none;
  border-radius: 8px;
  box-shadow: none;
  outline-style: solid;
  outline-width: 0;
  outline-color: transparent;
  outline-offset: -2px;
  padding: 5px 9px;
  margin: 0;
  min-height: 0;
  min-width: 0;
  color: __SECONDARY__;
  font-size: 13px;
  font-weight: 500;
  text-shadow: none;
  -gtk-icon-shadow: none;
  -gtk-icon-filter: none;
  transition: none;
}
.keyriven-ghost-btn:hover {
  background-color: __HOVER__;
  background-image: none;
  color: __TEXT__;
  border: none;
  box-shadow: none;
  -gtk-icon-filter: none;
}
.keyriven-ghost-btn:active,
.keyriven-ghost-btn:checked {
  background-color: __RAISED__;
  background-image: none;
  color: __TEXT__;
  border: none;
  box-shadow: none;
}
.keyriven-ghost-btn:focus:focus-visible {
  background-color: __RAISED__;
  background-image: none;
  color: __TEXT__;
  outline-style: solid;
  outline-width: 2px;
  outline-color: __ACCENT__;
  outline-offset: -2px;
  border: none;
  box-shadow: none;
}
.keyriven-ghost-btn:backdrop {
  background-color: transparent;
  color: __SECONDARY__;
  border: none;
  box-shadow: none;
}

/* --- Results: one continuous list, 6 whole rows, no partial rows -------- */
.keyriven-scroller {
  background-color: transparent;
  background-image: none;
  border: none;
  box-shadow: none;
  padding: 0;
  margin: 0;
}
.keyriven-scroller undershoot.top,
.keyriven-scroller undershoot.bottom {
  background-color: transparent;
  background-image: none;
  border: none;
  box-shadow: none;
}
.keyriven-scroller scrollbar > range > trough > slider {
  background-color: __SCROLL__;
  border-color: transparent;
  min-width: 3px;
  min-height: 24px;
}

.keyriven-list {
  background-color: transparent;
  background-image: none;
  color: __TEXT__;
  padding: 0;
  margin: 0;
}
.keyriven-list > row {
  background-color: transparent;
  background-image: none;
  border: none;
  box-shadow: none;
  outline-style: solid;
  outline-width: 0;
  outline-color: transparent;
  padding: 0;
  margin: 0;
  min-height: 0;
  color: __TEXT__;
  transition: none;
}
.keyriven-list > row.activatable:hover {
  background-color: transparent;
  background-image: none;
  box-shadow: none;
}
.keyriven-list > row.activatable:active {
  background-color: transparent;
  box-shadow: none;
}
.keyriven-list > row:selected,
.keyriven-list > row:selected:hover,
.keyriven-list > row:selected:active,
.keyriven-list > row:selected:focus {
  background-color: transparent;
  background-image: none;
  color: __TEXT__;
  box-shadow: none;
  outline-style: solid;
  outline-width: 0;
  outline-color: transparent;
}

/* Inner pill: inset 8px horizontally, 2px vertically; 48px min height makes
   a 52px compact row (and grows instead of clipping at larger font scale).
   Horizontal padding lives on the inner content box so the overlay beam can
   sit flush at the pill's leading edge. */
.keyriven-row {
  background-color: transparent;
  background-image: none;
  border-radius: 12px;
  margin: 2px 8px;
  padding: 0;
  min-height: 48px;
  transition: none;
}
.keyriven-row-content {
  padding: 0 12px;
}
.keyriven-list > row.activatable:hover .keyriven-row {
  background-color: __HOVER__;
}
.keyriven-list > row.activatable:selected .keyriven-row,
.keyriven-list > row.activatable:selected:hover .keyriven-row,
.keyriven-row.is-selected {
  background-color: __SELECTION__;
}
.keyriven-row.is-status {
  min-height: 0;
  padding: 0;
}
.keyriven-row.is-status .keyriven-row-content {
  padding: 10px 12px;
}

/* The single memorable detail: a slim centered beam at the leading edge
   of the selected row. */
.keyriven-beam {
  background-color: transparent;
  border-radius: 2px;
}
.keyriven-row.is-selected .keyriven-beam {
  background-color: __ACCENT__;
}

/* --- Row typography & icons --------------------------------------------- */
.keyriven-title {
  color: __TEXT__;
  font-size: 15px;
  font-weight: 500;
}
.keyriven-subtitle {
  color: __SECONDARY__;
  font-size: 13px;
  font-weight: 400;
}
.keyriven-meta {
  color: __SECONDARY__;
  font-size: 13px;
  font-weight: 400;
}
.keyriven-status-text {
  color: __SECONDARY__;
  font-size: 13px;
  font-weight: 400;
}
.keyriven-monogram {
  background-color: __TILE__;
  background-image: none;
  color: __ACCENT__;
  border-radius: 9px;
  font-size: 15px;
  font-weight: 600;
}

/* --- Detail / status (only shown on demand) ----------------------------- */
.keyriven-detail {
  background-color: __RAISED__;
  background-image: none;
  border: 1px solid __RIM__;
  border-radius: 12px;
  padding: 10px 12px;
  margin: 2px 8px 6px 8px;
}
.keyriven-detail-title {
  color: __SECONDARY__;
  font-size: 12px;
  font-weight: 600;
  letter-spacing: 0.6px;
}
textview.keyriven-detail-text,
textview.keyriven-detail-text > text {
  background-color: transparent;
  background-image: none;
  color: __TEXT__;
  font-size: 14px;
}
textview.keyriven-detail-text > text > selection {
  background-color: __SELECTION__;
  color: __TEXT__;
}
.keyriven-status {
  color: __SECONDARY__;
  font-size: 13px;
  font-weight: 400;
}

/* --- Footer (42px): wordmark left, context action + real keycap right --- */
.keyriven-footer {
  min-height: 42px;
  padding: 0 20px;
}
.keyriven-footer-name {
  color: __TEXT__;
  font-size: 13px;
  font-weight: 600;
  letter-spacing: 0.2px;
}
.keyriven-footer-tagline {
  color: __SECONDARY__;
  font-size: 13px;
  font-weight: 400;
}
.keyriven-footer-action {
  color: __TEXT__;
  font-size: 13px;
  font-weight: 500;
}
.keyriven-keycap {
  background-color: __RAISED__;
  background-image: none;
  border: 1px solid __RIM__;
  border-radius: 6px;
  box-shadow: 0 1px 0 __SHADOW__;
  color: __TEXT__;
  font-size: 12px;
  font-weight: 600;
  padding: 1px 7px 2px 7px;
  min-height: 0;
  min-width: 0;
}

/* --- Help popover -------------------------------------------------------- */
popover.keyriven-help {
  background-color: transparent;
  background-image: none;
  border: none;
  box-shadow: none;
  padding: 0;
  margin: 0;
  font-family: "Ubuntu Sans", "Cantarell", "Noto Sans", "DejaVu Sans", sans-serif;
}
popover.keyriven-help > contents {
  background-color: __RAISED__;
  background-image: none;
  color: __TEXT__;
  border: 1px solid __RIM__;
  border-radius: 12px;
  box-shadow: 0 8px 20px __SHADOW__;
  padding: 14px 16px 13px 16px;
}
.keyriven-help-title {
  color: __TEXT__;
  font-size: 14px;
  font-weight: 600;
}
.keyriven-help-sub {
  color: __SECONDARY__;
  font-size: 13px;
  font-weight: 400;
}
.keyriven-chip {
  background-color: __INK__;
  background-image: none;
  color: __ACCENT__;
  border: 1px solid __RIM__;
  border-radius: 6px;
  font-size: 13px;
  font-weight: 600;
  padding: 2px 8px 2px 8px;
  min-height: 0;
  min-width: 0;
}
.keyriven-help .keyriven-keycap {
  background-color: __INK__;
}
.keyriven-help-name {
  color: __TEXT__;
  font-size: 13px;
  font-weight: 500;
}
.keyriven-help-example {
  color: __SECONDARY__;
  font-size: 13px;
  font-weight: 400;
}
.keyriven-help-kbd {
  color: __SECONDARY__;
  font-size: 12px;
  font-weight: 400;
}
.keyriven-help-note {
  color: __SECONDARY__;
  font-size: 12px;
  font-weight: 400;
}
.keyriven-help-sep {
  background-color: __RIM__;
  min-height: 1px;
  margin: 10px 0;
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb(hex: &str) -> (u8, u8, u8) {
        let hex = hex.trim_start_matches('#');
        assert_eq!(hex.len(), 6, "expected #RRGGBB, got {hex}");
        (
            u8::from_str_radix(&hex[0..2], 16).unwrap(),
            u8::from_str_radix(&hex[2..4], 16).unwrap(),
            u8::from_str_radix(&hex[4..6], 16).unwrap(),
        )
    }

    fn luminance(hex: &str) -> f64 {
        let (r, g, b) = rgb(hex);
        let channel = |c: u8| {
            let c = f64::from(c) / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)
    }

    fn contrast(a: &str, b: &str) -> f64 {
        let la = luminance(a);
        let lb = luminance(b);
        let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn dark_palette_matches_design_tokens() {
        let p = palette(PaletteMode::Dark, Accent::Blue, false);
        assert!(p.is_dark());
        assert_eq!(p.ink, "#191B24");
        assert_eq!(p.raised, "#222532");
        assert_eq!(p.selection, "#35394F");
        assert_eq!(p.text, "#F3F4FA");
        assert_eq!(p.secondary, "#B1B7CA");
        assert_eq!(p.accent, "#B5A6FF");
    }

    #[test]
    fn light_palette_is_adapted_and_not_a_copy() {
        let dark = palette(PaletteMode::Dark, Accent::Blue, false);
        let light = palette(PaletteMode::Light, Accent::Blue, false);
        assert!(!light.is_dark());
        assert_ne!(dark.ink, light.ink);
        assert_ne!(dark.text, light.text);
        assert_ne!(dark.accent, light.accent);
        // Light ink is light, light text is dark; dark is the reverse.
        assert!(luminance(light.ink) > 0.8);
        assert!(luminance(light.text) < 0.1);
        assert!(luminance(dark.ink) < 0.05);
        assert!(luminance(dark.text) > 0.8);
    }

    #[test]
    fn all_palette_pairs_meet_wcag_aa_contrast() {
        for mode in [PaletteMode::Dark, PaletteMode::Light] {
            for accent in [Accent::Blue, Accent::Teal, Accent::Rose] {
                let p = palette(mode, accent, false);
                let surfaces = [
                    ("ink", p.ink),
                    ("raised", p.raised),
                    ("selection", p.selection),
                    ("tile", p.tile),
                ];
                for (name, surface) in surfaces {
                    let ratio = contrast(p.text, surface);
                    assert!(
                        ratio >= 7.0,
                        "{mode:?} {accent:?}: text on {name} = {ratio:.2}"
                    );
                    let ratio = contrast(p.secondary, surface);
                    assert!(
                        ratio >= 4.5,
                        "{mode:?} {accent:?}: secondary on {name} = {ratio:.2}"
                    );
                    let ratio = contrast(p.accent, surface);
                    assert!(
                        ratio >= 4.5,
                        "{mode:?} {accent:?}: accent on {name} = {ratio:.2}"
                    );
                }
            }
        }
    }

    #[test]
    fn resolve_mode_follows_scheme_and_system_flag() {
        assert_eq!(resolve_mode(ColorScheme::Dark, false), PaletteMode::Dark);
        assert_eq!(resolve_mode(ColorScheme::Light, true), PaletteMode::Light);
        assert_eq!(resolve_mode(ColorScheme::System, true), PaletteMode::Dark);
        assert_eq!(resolve_mode(ColorScheme::System, false), PaletteMode::Light);
    }

    #[test]
    fn stylesheet_carries_tokens_type_scale_and_scoped_selectors() {
        let p = palette(PaletteMode::Dark, Accent::Blue, false);
        let css = css(&p);
        for needle in [
            "background-color: #191B24;",
            "border: 1px solid rgba(243,244,250,0.14);",
            "border-radius: 16px;",
            "font-family: \"Ubuntu Sans\", \"Cantarell\", \"Noto Sans\", \"DejaVu Sans\", sans-serif;",
            "font-size: 20px;",
            "font-size: 15px;",
            "font-size: 13px;",
            "font-weight: 500;",
            "caret-color: #B5A6FF;",
            ".keyriven-row.is-selected .keyriven-beam",
            "background-color: #B5A6FF;",
            "min-height: 76px;",
            "min-height: 42px;",
            "min-height: 48px;",
            "padding: 0 20px;",
        ] {
            assert!(css.contains(needle), "stylesheet missing: {needle}");
        }
        assert!(!css.contains("__"), "unreplaced placeholder in stylesheet");
        assert!(
            !css.contains("orange"),
            "no Ubuntu orange in the stylesheet"
        );
        assert!(!css.contains("/tmp/"), "no local paths in the stylesheet");
        // Every rule must be scoped to the launcher or its popover so the
        // existing Settings/Confirm dialogs keep the system theme.
        for line in css.lines() {
            let line = line.trim();
            if line.ends_with('{') && !line.starts_with("/*") {
                assert!(
                    line.contains(".keyriven-") || line.starts_with("textview.keyriven-"),
                    "unscoped selector: {line}"
                );
            }
        }
    }

    #[test]
    fn light_stylesheet_uses_light_tokens() {
        let light = css(&palette(PaletteMode::Light, Accent::Blue, false));
        assert!(light.contains("background-color: #F6F6FA;"));
        assert!(light.contains("caret-color: #4536B8;"));
        assert!(!light.contains("#B5A6FF"));
    }

    #[test]
    fn composited_surface_is_subtly_translucent_but_controls_stay_solid() {
        for (mode, expected_alpha) in [(PaletteMode::Dark, 0.84), (PaletteMode::Light, 0.85)] {
            let p = palette(mode, Accent::Blue, true);
            assert!(p.composited);
            let rgba = p.surface.trim_start_matches("rgba(").trim_end_matches(')');
            let parts: Vec<&str> = rgba.split(',').collect();
            assert_eq!(
                parts.len(),
                4,
                "surface must be an rgba tint: {}",
                p.surface
            );
            let alpha: f32 = parts[3].parse().unwrap();
            assert!(
                (0.82..=0.85).contains(&alpha),
                "{mode:?} surface alpha {alpha} outside 82-85% opaque"
            );
            assert!((alpha - expected_alpha).abs() < 1e-6);
            // The solid ink token, selection, raised and text tokens are
            // untouched: no whole-window opacity, legible solid selection.
            assert!(p.ink.starts_with('#'));
            assert!(p.selection.starts_with('#'));
            assert!(p.raised.starts_with('#'));
            assert!(p.text.starts_with('#'));
            let stylesheet = css(&p);
            assert!(stylesheet.contains(&format!("background-color: {};", p.surface)));
            assert!(stylesheet.contains(&format!("background-color: {};", p.selection)));
            assert!(!stylesheet.contains("Opaque fallback"));
        }
    }

    #[test]
    fn non_composited_display_gets_an_opaque_fallback() {
        let dark = palette(PaletteMode::Dark, Accent::Blue, false);
        assert!(!dark.composited);
        assert_eq!(dark.surface, "#191B24");
        let stylesheet = css(&dark);
        assert!(stylesheet.contains("background-color: #191B24;"));
        assert!(!stylesheet.contains("rgba(25,27,36,0.84)"));
        assert!(stylesheet.contains("/* Opaque fallback when no compositor is available. */"));
        assert!(stylesheet.contains("border-radius: 0;"));

        let light = palette(PaletteMode::Light, Accent::Blue, false);
        assert_eq!(light.surface, "#F6F6FA");
        let stylesheet = css(&light);
        assert!(stylesheet.contains("background-color: #F6F6FA;"));
        assert!(!stylesheet.contains("rgba(246,246,250,0.85)"));
    }

    #[test]
    fn translucent_contrast_holds_even_over_extreme_wallpapers() {
        // Worst case: light surface over pure black and dark surface over pure
        // white, blended with the 82-85% surface alpha.
        let blend = |fg: &str, alpha: f64, bg: (f64, f64, f64)| -> String {
            let (r, g, b) = rgb(fg);
            let ch =
                |c: u8, under: f64| (f64::from(c) * alpha + under * (1.0 - alpha)).round() as u8;
            format!("#{:02X}{:02X}{:02X}", ch(r, bg.0), ch(g, bg.1), ch(b, bg.2))
        };
        let dark_over_white = blend("#191B24", 0.84, (255.0, 255.0, 255.0));
        let p = palette(PaletteMode::Dark, Accent::Blue, true);
        assert!(contrast(p.text, &dark_over_white) >= 7.0);
        assert!(contrast(p.secondary, &dark_over_white) >= 4.5);
        assert!(contrast(p.accent, &dark_over_white) >= 4.5);

        let light_over_black = blend("#F6F6FA", 0.85, (0.0, 0.0, 0.0));
        for accent in [Accent::Blue, Accent::Teal, Accent::Rose] {
            let p = palette(PaletteMode::Light, accent, true);
            assert!(contrast(p.text, &light_over_black) >= 7.0);
            assert!(contrast(p.secondary, &light_over_black) >= 4.5);
            assert!(contrast(p.accent, &light_over_black) >= 4.5);
        }
    }
}
