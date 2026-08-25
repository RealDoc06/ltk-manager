//! Turning user settings into concrete builder inputs.
//!
//! Both of these are pure: settings plus a look at the game directory, in and a
//! resolved value out. They are the two decisions a CLI would need to make
//! identically to the GUI.

use crate::config::{Config, WadBlocklistEntry};
use std::path::Path;

const SCRIPTS_WAD: &str = "scripts.wad.client";
const TFT_WAD: &str = "map22.wad.client";

/// macOS-only WADs the client itself ships and reads at a platform-specific
/// layout the overlay builder's cross-WAD hash matching doesn't know about.
/// Windows-built skin mods can share a chunk hash with an asset in one of
/// these (a texture or shader two platforms happen to store under the same
/// path hash) and get cross-matched in, corrupting a Metal shader or the
/// bootstrap config and crashing the client at the loading screen. Blocking
/// them from patching entirely costs nothing: no mod content targets them.
const MACOS_PLATFORM_WADS: &[&str] = &[
    "bootstrap.macos.wad.client",
    "shadercache.metal.wad.client",
    "shaders.wad.client",
];

/// Resolve which locales mods' string overrides should be applied to.
///
/// With the "all locales" setting on, every installed locale is patched.
/// Otherwise only the locale the League client is configured to use — read
/// from `LeagueClientSettings.yaml`, falling back to the sole installed locale
/// and finally to `en_us` so string overrides still apply on unusual installs.
pub(crate) fn resolve_string_override_mode(
    config: &Config,
    game_dir: &Path,
) -> ltk_overlay::StringOverrideMode {
    if config.apply_string_overrides_to_all_locales {
        return ltk_overlay::StringOverrideMode::AllInstalled;
    }

    let locale = crate::utils::locale::detect_league_locale(game_dir).unwrap_or_else(|| {
        tracing::warn!("Falling back to 'en_us' for string overrides");
        "en_us".to_string()
    });
    ltk_overlay::StringOverrideMode::Locales(vec![locale])
}

/// Resolve the user's blocklist settings into a concrete, deduped list of WAD
/// filenames to hand to `ltk_overlay::OverlayBuilder::with_blocked_wads`.
///
/// - `Exact` entries are lowercased and passed through as-is.
/// - `Regex` entries are compiled case-insensitively and expanded against
///   `available_wads`; invalid patterns are logged and skipped so one bad entry
///   can't break the whole patch.
/// - `block_scripts_wad` and `!patch_tft` add their respective WADs.
///
/// `available_wads` should come from [`GameDir::wads`](crate::utils::game::GameDir::wads); pass an empty slice if
/// enumeration failed (regex entries then match nothing).
pub(crate) fn resolve_blocked_wads(config: &Config, available_wads: &[String]) -> Vec<String> {
    let mut blocked: Vec<String> = Vec::new();

    for entry in &config.wad_blocklist {
        match entry {
            WadBlocklistEntry::Exact { value } => {
                blocked.push(value.to_lowercase());
            }
            WadBlocklistEntry::Regex { value } => {
                match regex::Regex::new(&format!("(?i){}", value)) {
                    Ok(re) => {
                        for wad in available_wads {
                            if re.is_match(wad) {
                                blocked.push(wad.clone());
                            }
                        }
                    }
                    Err(e) => {
                        tracing::warn!("Invalid regex in wad_blocklist {:?}: {}", value, e);
                    }
                }
            }
        }
    }

    if config.block_scripts_wad {
        blocked.push(SCRIPTS_WAD.to_string());
    }
    if !config.patch_tft {
        blocked.push(TFT_WAD.to_string());
    }
    if cfg!(target_os = "macos") {
        blocked.extend(MACOS_PLATFORM_WADS.iter().map(|wad| wad.to_string()));
    }

    blocked.sort();
    blocked.dedup();
    blocked
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `resolve_blocked_wads` always adds `MACOS_PLATFORM_WADS` on a macOS
    /// compile; the exact-match tests below list every *other* entry they
    /// expect and run this over it, so they hold on both macOS and non-macOS
    /// CI instead of only the platform they happened to be written on.
    fn with_macos_wads(mut entries: Vec<String>) -> Vec<String> {
        if cfg!(target_os = "macos") {
            entries.extend(MACOS_PLATFORM_WADS.iter().map(|wad| wad.to_string()));
        }
        entries.sort();
        entries.dedup();
        entries
    }

    // Only meaningful on a macOS compile - `cfg!(target_os = "macos")` folds
    // to `false` everywhere else, so this asserts nothing there. Runs for
    // real on the macos-latest CI job.
    #[cfg(target_os = "macos")]
    #[test]
    fn resolve_blocked_wads_always_blocks_macos_platform_wads() {
        let result = resolve_blocked_wads(&Config::default(), &[]);
        for wad in MACOS_PLATFORM_WADS {
            assert!(result.contains(&wad.to_string()), "missing {wad}");
        }
    }

    #[test]
    fn resolve_blocked_wads_exact_lowercased_and_scripts_added_by_default() {
        let config = Config {
            wad_blocklist: vec![WadBlocklistEntry::Exact {
                value: "Aatrox.wad.client".to_string(),
            }],
            ..Config::default()
        };
        let result = resolve_blocked_wads(&config, &[]);
        assert!(result.contains(&"aatrox.wad.client".to_string()));
        assert!(result.contains(&"scripts.wad.client".to_string()));
        assert!(result.contains(&"map22.wad.client".to_string()));
    }

    #[test]
    fn resolve_blocked_wads_regex_expanded_against_available() {
        let config = Config {
            block_scripts_wad: false,
            patch_tft: true,
            wad_blocklist: vec![WadBlocklistEntry::Regex {
                value: r"^map\d+\.en_us\.wad\.client$".to_string(),
            }],
            ..Config::default()
        };
        let available = vec![
            "map11.en_us.wad.client".to_string(),
            "map12.wad.client".to_string(),
            "map22.en_us.wad.client".to_string(),
            "aatrox.wad.client".to_string(),
        ];
        let result = resolve_blocked_wads(&config, &available);
        assert_eq!(
            result,
            with_macos_wads(vec![
                "map11.en_us.wad.client".to_string(),
                "map22.en_us.wad.client".to_string(),
            ])
        );
    }

    #[test]
    fn resolve_blocked_wads_invalid_regex_skipped_and_others_kept() {
        let config = Config {
            block_scripts_wad: false,
            patch_tft: true,
            wad_blocklist: vec![
                WadBlocklistEntry::Regex {
                    value: "[bad(".to_string(),
                },
                WadBlocklistEntry::Exact {
                    value: "keeper.wad.client".to_string(),
                },
            ],
            ..Config::default()
        };
        let result = resolve_blocked_wads(&config, &[]);
        assert_eq!(result, with_macos_wads(vec!["keeper.wad.client".to_string()]));
    }

    #[test]
    fn resolve_blocked_wads_dedupes_overlapping_entries() {
        let config = Config {
            block_scripts_wad: true,
            patch_tft: true,
            wad_blocklist: vec![
                WadBlocklistEntry::Exact {
                    value: "Scripts.wad.client".to_string(),
                },
                WadBlocklistEntry::Regex {
                    value: "^scripts".to_string(),
                },
            ],
            ..Config::default()
        };
        let available = vec!["scripts.wad.client".to_string()];
        let result = resolve_blocked_wads(&config, &available);
        assert_eq!(result, with_macos_wads(vec!["scripts.wad.client".to_string()]));
    }
}
