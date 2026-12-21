use anyhow::{Context, Result};
use directories::{BaseDirs, ProjectDirs, UserDirs};
use keyring::Entry;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

use super::OverlayLibrary;
use super::backup::{self, Locations};
use crate::competition::{CompetitionKind, SlotKind, kinds_from_letters};

/// What a Frei match is: it decides fields, format and overlay template.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FreiKind {
    /// One player per side, sets entered by hand.
    Singles,
    /// Two players per side, sets entered by hand.
    #[default]
    Doubles,
    /// Two teams, a race to the configured target.
    Race,
}

impl FreiKind {
    /// The overlay selection key of a Frei match of this kind.
    pub fn overlay_key(self) -> &'static str {
        match self {
            FreiKind::Singles => "manual:singles",
            FreiKind::Doubles => "manual:doubles",
            FreiKind::Race => "manual:race",
        }
    }
}

const DEFAULT_PORT: u16 = 8080;
const DEFAULT_REFRESH_INTERVAL: u32 = 30;
const KEYRING_TARGET: &str = "default";
const KEYRING_SERVICE: &str = "TFCStreamManager";
const KEYRING_USERNAME: &str = "api_key";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default = "default_refresh_interval")]
    pub refresh_interval: u32,
    /// The overlay folder; `None` is [`SettingsService::default_overlay_dir`].
    #[serde(default)]
    pub overlay_dir: Option<PathBuf>,
    /// The backup folder; `None` is [`SettingsService::default_backup_dir`].
    #[serde(default)]
    pub backup_dir: Option<PathBuf>,
    #[serde(default)]
    pub competition: Option<CompetitionKind>,
    /// The kind of the last Frei match.
    #[serde(default)]
    pub frei_kind: FreiKind,
    /// The MTFV league last chosen (its id in the current season).
    #[serde(default)]
    pub mtfv_league: Option<u32>,
    /// Races go to this many goals; it does not change during a day.
    #[serde(default = "default_race_target")]
    pub race_target: u16,
    /// Goals per race segment (MTFV: 6, so 42 has 7 segments).
    #[serde(default = "default_race_segment")]
    pub race_segment: u16,
    /// The game of each segment of a Frei race, `D` or `E`; MTFV races
    /// take theirs from the league.
    #[serde(default = "default_race_games")]
    pub race_games: String,
    /// The table end ("A" or "B") the home team plays at: the tracker phone
    /// there counts home, the other one away.
    #[serde(default = "default_tracker_home_end")]
    pub tracker_home_end: String,
    /// The network (`192.168.4.0/24`) that may use `/api/actions`, besides
    /// this computer. Empty: no other.
    #[serde(default = "default_remote_network")]
    pub remote_network: String,
    /// The Kickertool table chosen on its own when a tournament is selected
    /// and has it: its number or name. Empty: none.
    #[serde(default)]
    pub default_table: String,
}

/// The club's management network.
fn default_remote_network() -> String {
    "192.168.4.0/24".to_owned()
}

fn default_tracker_home_end() -> String {
    "A".to_owned()
}

impl Settings {
    /// How many segments a race has: the target in segments, at least one.
    pub fn race_segments(&self) -> usize {
        if self.race_segment == 0 {
            1
        } else {
            usize::from(self.race_target.div_ceil(self.race_segment).max(1))
        }
    }

    /// One game per segment: the chosen ones, cut off or filled up with
    /// doubles when the number of segments differs.
    pub fn race_game_kinds(&self) -> Vec<SlotKind> {
        let mut kinds = kinds_from_letters(&self.race_games);
        kinds.resize(self.race_segments(), SlotKind::Doubles);
        kinds
    }
}

fn default_port() -> u16 {
    DEFAULT_PORT
}

const DEFAULT_RACE_TARGET: u16 = 42;
const DEFAULT_RACE_SEGMENT: u16 = 6;

fn default_race_target() -> u16 {
    DEFAULT_RACE_TARGET
}

/// The MTFV Landesliga: D1 D2 E1 D3 E2 D4 D5.
const DEFAULT_RACE_GAMES: &str = "DDEDEDD";

fn default_race_games() -> String {
    DEFAULT_RACE_GAMES.to_owned()
}

fn default_race_segment() -> u16 {
    DEFAULT_RACE_SEGMENT
}

fn default_refresh_interval() -> u32 {
    DEFAULT_REFRESH_INTERVAL
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            port: DEFAULT_PORT,
            refresh_interval: DEFAULT_REFRESH_INTERVAL,
            overlay_dir: None,
            backup_dir: None,
            competition: None,
            frei_kind: FreiKind::default(),
            mtfv_league: None,
            race_target: DEFAULT_RACE_TARGET,
            race_segment: DEFAULT_RACE_SEGMENT,
            race_games: default_race_games(),
            tracker_home_end: default_tracker_home_end(),
            remote_network: default_remote_network(),
            default_table: String::new(),
        }
    }
}

pub struct SettingsService {
    config_dir: PathBuf,
    settings_path: PathBuf,
    /// The folder the operator works in: overlays and backups.
    user_dir: PathBuf,
    overlays: OverlayLibrary,
}

/// Where the overlays were before they moved to the user folder.
const OLD_OVERLAY_DIR: &str = "overlays";
const USER_DIR: &str = "TFC StreamManager";
const OVERLAY_DIR: &str = "Overlays";
const BACKUP_DIR: &str = "Backups";

impl SettingsService {
    fn keyring_entry(&self) -> Result<Entry> {
        Entry::new_with_target(KEYRING_TARGET, KEYRING_SERVICE, KEYRING_USERNAME)
            .context("Failed to create Secret Service entry")
    }

    pub fn new() -> Result<Self> {
        let project_dirs = ProjectDirs::from("com", "benfritsch", "TFCStreamManager")
            .context("Failed to determine config directory")?;

        let config_dir = project_dirs.config_dir().to_path_buf();
        fs::create_dir_all(&config_dir)?;

        let settings_path = config_dir.join("settings.json");
        // Documents, not a hidden folder: overlays are edited by hand and
        // backups are copied off the computer.
        let user_dir = UserDirs::new()
            .map(|u| u.document_dir().unwrap_or(u.home_dir()).join(USER_DIR))
            .unwrap_or_else(|| config_dir.clone());

        Ok(Self {
            overlays: OverlayLibrary::new(user_dir.join(OVERLAY_DIR)),
            config_dir,
            settings_path,
            user_dir,
        })
    }

    pub fn load(&self) -> Settings {
        if self.settings_path.exists() {
            match fs::read_to_string(&self.settings_path) {
                Ok(content) => match serde_json::from_str(&content) {
                    Ok(settings) => return settings,
                    Err(e) => {
                        tracing::warn!("Failed to parse settings: {}", e);
                    }
                },
                Err(e) => {
                    tracing::warn!("Failed to read settings file: {}", e);
                }
            }
        }
        Settings::default()
    }

    pub fn save(&self, settings: &Settings) -> Result<()> {
        let content = serde_json::to_string_pretty(settings)?;
        fs::write(&self.settings_path, content)?;
        Ok(())
    }

    /// Load API key from system keyring
    pub fn load_api_key(&self) -> Option<String> {
        if let Ok(entry) = self.keyring_entry()
            && let Ok(password) = entry.get_password()
        {
            return Some(password);
        }

        None
    }

    /// Save API key to system keyring
    pub fn save_api_key(&self, api_key: &str) -> Result<()> {
        if api_key.is_empty() {
            return self.delete_api_key();
        }

        let entry = self.keyring_entry()?;
        entry
            .set_password(api_key)
            .map_err(|e| anyhow::anyhow!("Failed to save API key to keyring: {}", e))
    }

    pub fn delete_api_key(&self) -> Result<()> {
        if let Ok(entry) = self.keyring_entry() {
            let _ = entry.delete_credential();
        }

        Ok(())
    }

    /// Optional overrides for the bundled overlay names.
    pub fn translations_path(&self) -> PathBuf {
        self.config_dir.join("translations.toml")
    }

    /// Where the match on the table and its event log are persisted.
    pub fn table_match_path(&self) -> PathBuf {
        self.config_dir.join("table_match.json")
    }

    /// The match log for cutting the recording (`matches-<date>.jsonl`).
    pub fn match_log_dir(&self) -> PathBuf {
        self.config_dir.join("match_log")
    }

    /// The overlay templates (ADR 0010). One library, shared by every
    /// caller, so [`Self::use_overlay_dir`] applies everywhere at once.
    pub fn overlays(&self) -> OverlayLibrary {
        self.overlays.clone()
    }

    /// The overlay folder the settings name, or the default one.
    pub fn overlay_dir(&self, settings: &Settings) -> PathBuf {
        settings
            .overlay_dir
            .clone()
            .unwrap_or_else(|| self.default_overlay_dir())
    }

    /// `Overlays/` in the user folder (`~/Dokumente/TFC StreamManager`).
    pub fn default_overlay_dir(&self) -> PathBuf {
        self.user_dir.join(OVERLAY_DIR)
    }

    /// Where backups are written and the restore dialog starts: the folder
    /// the settings name, or the default one.
    pub fn backup_dir(&self, settings: &Settings) -> PathBuf {
        settings
            .backup_dir
            .clone()
            .unwrap_or_else(|| self.default_backup_dir())
    }

    /// `Backups/` in the user folder (`~/Dokumente/TFC StreamManager`).
    pub fn default_backup_dir(&self) -> PathBuf {
        self.user_dir.join(BACKUP_DIR)
    }

    pub fn config_dir(&self) -> &Path {
        &self.config_dir
    }

    /// What a backup takes, with the overlay folder of these settings.
    pub fn backup_locations(&self, settings: &Settings) -> Locations {
        Locations {
            config_dir: self.config_dir.clone(),
            overlay_dir: self.overlay_dir(settings),
            obs_dir: backup::find_obs_dir(),
            home: BaseDirs::new()
                .map(|d| d.home_dir().to_path_buf())
                .unwrap_or_default(),
        }
    }

    /// Moves the overlays from the config folder, where they used to be by
    /// default, to the user folder. Only for the default folder, and only
    /// once: a new folder that exists already is left alone.
    pub fn migrate_overlays(&self, settings: &Settings) {
        if settings.overlay_dir.is_some() {
            return;
        }
        let old = self.config_dir.join(OLD_OVERLAY_DIR);
        let new = self.default_overlay_dir();
        match move_dir(&old, &new) {
            Ok(true) => {
                tracing::info!("Overlays moved from {} to {}", old.display(), new.display())
            }
            Ok(false) => {}
            Err(e) => tracing::error!(
                "Overlays not moved from {} to {}: {e:#}",
                old.display(),
                new.display()
            ),
        }
    }

    /// Switches to the settings' overlay folder.
    pub fn use_overlay_dir(&self, settings: &Settings) {
        self.overlays.set_dir(self.overlay_dir(settings));
    }
}

/// Moves `old` to `new` when `old` has files and `new` does not exist yet;
/// a copy when they are on different file systems.
fn move_dir(old: &Path, new: &Path) -> Result<bool> {
    let has_files = fs::read_dir(old).is_ok_and(|mut entries| entries.next().is_some());
    if !has_files || new.exists() {
        return Ok(false);
    }
    if let Some(parent) = new.parent() {
        fs::create_dir_all(parent)?;
    }
    if fs::rename(old, new).is_err() {
        backup::copy_dir(old, new)?;
        fs::remove_dir_all(old)?;
    }
    Ok(true)
}

impl Default for SettingsService {
    fn default() -> Self {
        Self::new().expect("Failed to create settings service")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlays_move_once() {
        let root = crate::test_support::TempDir::new("move");
        let (old, new) = (root.join("old"), root.join("docs/TFC/Overlays"));
        assert!(!move_dir(&old, &new).unwrap(), "nothing to move");
        fs::create_dir_all(old.join("sub")).unwrap();
        fs::write(old.join("a.html"), "a").unwrap();
        fs::write(old.join("sub/b.css"), "b").unwrap();
        assert!(move_dir(&old, &new).unwrap());
        assert_eq!(fs::read_to_string(new.join("sub/b.css")).unwrap(), "b");
        assert!(!old.exists());

        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("c.html"), "c").unwrap();
        assert!(!move_dir(&old, &new).unwrap(), "the new folder exists");
        assert!(old.join("c.html").exists());
    }

    #[test]
    fn race_games_follow_the_segments() {
        let mut s = Settings::default();
        assert_eq!(s.race_segments(), 7);
        assert_eq!(s.race_game_kinds().len(), 7);
        s.race_segment = 5;
        let kinds = s.race_game_kinds();
        assert_eq!(kinds.len(), 9, "42 in fives");
        assert_eq!(kinds[7..], [SlotKind::Doubles, SlotKind::Doubles]);
        s.race_segment = 0;
        assert_eq!(
            s.race_game_kinds(),
            [SlotKind::Doubles],
            "no segments: one game"
        );
    }

    #[test]
    fn missing_fields_take_the_defaults_and_unknown_ones_are_ignored() {
        let s: Settings = serde_json::from_str(r#"{"port": 9090, "gone": true}"#).unwrap();
        assert_eq!(
            s,
            Settings {
                port: 9090,
                ..Settings::default()
            }
        );
    }

    #[test]
    fn serialize_roundtrip() {
        let s = Settings {
            port: 3000,
            refresh_interval: 5,
            overlay_dir: Some("/srv/overlays".into()),
            backup_dir: Some("/mnt/usb/backups".into()),
            competition: Some(CompetitionKind::Mtfv),
            frei_kind: FreiKind::Race,
            mtfv_league: Some(72),
            race_target: 30,
            race_segment: 5,
            race_games: "DE".into(),
            tracker_home_end: "B".into(),
            remote_network: "10.0.0.0/8".into(),
            default_table: "Tisch 1".into(),
        };
        let json = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<Settings>(&json).unwrap(), s);
    }
}
