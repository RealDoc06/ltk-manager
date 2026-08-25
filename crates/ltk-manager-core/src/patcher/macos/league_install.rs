//! Resolving a configured macOS League path to the game bundle and executable
//! the helper needs to target.
//!
//! Pure path logic (no `std::os::unix`), so unlike [`super::helper`] this
//! compiles and unit-tests on every platform. Ported from the layout this
//! fork already validated against real installs; kept narrowly scoped to
//! *resolving a path the user already configured* - auto-detection has no
//! equivalent here yet and is a separate piece of work (Windows' own
//! `auto_detect_league_path_inner` is a Riot Client registry read with no
//! macOS analogue to reuse).
//!
//! The nesting below is real, not a mistake: the outer `.app` the user picks
//! contains `Contents/LoL/Game/`, which itself contains a second `.app` (the
//! actual game process) at `<game_dir>/LeagueofLegends.app/Contents/MacOS/
//! LeagueofLegends` - matching the `Contents/LoL/Game` shape
//! `validate_league_path` already checks for elsewhere in this codebase.

use std::path::{Path, PathBuf};

const MAC_GAME_APP: &str = "LeagueofLegends.app";
const MAC_GAME_EXE: &str = "LeagueofLegends";

/// What [`resolve`] found for a configured macOS League path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacosLeagueInstall {
    /// The outer `.app` bundle the user pointed the manager at.
    pub install_root: PathBuf,
    /// The `Game/` directory inside `Contents/LoL/`, matching the Windows
    /// installs' `Game/` layout.
    pub game_dir: PathBuf,
    /// The nested `.app` bundle that is the actual game process.
    pub game_bundle: PathBuf,
    /// Full path to the executable inside `game_bundle`.
    pub game_executable: PathBuf,
}

fn canonical_or_original(path: PathBuf) -> PathBuf {
    std::fs::canonicalize(&path).unwrap_or(path)
}

/// Resolve `configured_path` (accepts the outer bundle, its `Contents/LoL`,
/// its `Game` directory, the nested game bundle, or the executable itself -
/// whatever the user picked or a file dialog returned) to the game bundle and
/// executable. `None` if nothing matching the expected layout is found there.
pub fn resolve(configured_path: &Path) -> Option<MacosLeagueInstall> {
    let search_start = if configured_path.is_file() {
        configured_path.parent()?
    } else {
        configured_path
    };

    let mut game_candidates = vec![
        search_start.to_path_buf(),
        search_start.join("Game"),
        search_start.join("Contents").join("LoL").join("Game"),
    ];
    game_candidates.extend(
        search_start
            .ancestors()
            .take(8)
            .filter(|path| path.file_name().and_then(|name| name.to_str()) == Some("Game"))
            .map(Path::to_path_buf),
    );
    game_candidates.extend(
        search_start
            .ancestors()
            .take(10)
            .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("app"))
            .map(|bundle| bundle.join("Contents").join("LoL").join("Game")),
    );

    for game_dir in game_candidates {
        let game_bundle = game_dir.join(MAC_GAME_APP);
        let game_executable = game_bundle
            .join("Contents")
            .join("MacOS")
            .join(MAC_GAME_EXE);
        if !game_executable.is_file() {
            continue;
        }

        let lol_root = game_dir.parent()?.to_path_buf();
        let install_root = outer_bundle(&lol_root).unwrap_or_else(|| lol_root.clone());
        return Some(MacosLeagueInstall {
            install_root: canonical_or_original(install_root),
            game_dir: canonical_or_original(game_dir),
            game_bundle: canonical_or_original(game_bundle),
            game_executable: canonical_or_original(game_executable),
        });
    }

    None
}

/// From `Contents/LoL`, climb to the outer `.app` bundle - or `None` if
/// `lol_root` doesn't actually sit inside one, so callers fall back to
/// `lol_root` itself.
fn outer_bundle(lol_root: &Path) -> Option<PathBuf> {
    if lol_root.file_name().and_then(|name| name.to_str()) != Some("LoL") {
        return None;
    }
    let contents = lol_root.parent()?;
    if contents.file_name().and_then(|name| name.to_str()) != Some("Contents") {
        return None;
    }
    let bundle = contents.parent()?;
    bundle
        .extension()
        .and_then(|ext| ext.to_str())
        .filter(|ext| ext.eq_ignore_ascii_case("app"))?;
    Some(bundle.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_macos_install(root: &Path) -> PathBuf {
        let bundle = root.join("League of Legends.app");
        let game = bundle.join("Contents").join("LoL").join("Game");
        let executable = game
            .join(MAC_GAME_APP)
            .join("Contents")
            .join("MacOS")
            .join(MAC_GAME_EXE);
        std::fs::create_dir_all(executable.parent().unwrap()).unwrap();
        std::fs::write(executable, b"fixture").unwrap();
        bundle
    }

    #[test]
    fn resolves_bundle_lol_root_game_dir_and_nested_selection() {
        let temp = tempfile::tempdir().unwrap();
        let bundle = create_macos_install(temp.path());
        let lol_root = bundle.join("Contents").join("LoL");
        let game = lol_root.join("Game");
        let nested_bundle = game.join(MAC_GAME_APP);
        let executable = nested_bundle
            .join("Contents")
            .join("MacOS")
            .join(MAC_GAME_EXE);
        let canonical_bundle = std::fs::canonicalize(&bundle).unwrap();
        let canonical_game = std::fs::canonicalize(&game).unwrap();
        let canonical_nested_bundle = std::fs::canonicalize(&nested_bundle).unwrap();
        let canonical_executable = std::fs::canonicalize(&executable).unwrap();

        for input in [&bundle, &lol_root, &game, &nested_bundle, &executable] {
            let install = resolve(input).unwrap();
            assert_eq!(install.install_root, canonical_bundle);
            assert_eq!(install.game_dir, canonical_game);
            assert_eq!(install.game_bundle, canonical_nested_bundle);
            assert_eq!(install.game_executable, canonical_executable);
        }
    }

    #[test]
    fn rejects_incomplete_layouts() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(temp.path().join("Game")).unwrap();
        assert!(resolve(temp.path()).is_none());
    }
}
