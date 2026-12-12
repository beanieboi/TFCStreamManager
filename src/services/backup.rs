//! Backups of the streaming computer: one `.tar.gz` with the app's settings,
//! the match on the table, the match log, the overlay folder, OBS's scene
//! collections and profiles, and the local files OBS's sources use (logos,
//! videos).
//!
//! No secrets: the Kickertool API key stays in the keyring, OBS's stream key
//! (`service.json` of a profile) and its WebSocket password stay out.
//!
//! A restore is staged into the config folder and applied at the next start,
//! before anything reads the files, so the running app cannot overwrite it.

use anyhow::{Context, Result, bail};
use directories::BaseDirs;
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use super::Settings;
use super::overlays::PACKAGED_DIR;

const MAGIC: &str = "TFC StreamManager Backup 1";
const MANIFEST: &str = "MANIFEST.txt";
/// The app's files in the config folder; the match log is a folder of its own.
const CONFIG_FILES: [&str; 3] = ["settings.json", "translations.toml", "table_match.json"];
const MATCH_LOG: &str = "match_log";
/// OBS's app-wide settings (`user.ini` since OBS 31).
const OBS_FILES: [&str; 2] = ["global.ini", "user.ini"];
/// Holds the stream key.
const OBS_SECRET: &str = "service.json";
/// Larger files used by OBS sources are listed in the manifest, not copied.
const MAX_MEDIA_BYTES: u64 = 500 * 1024 * 1024;
/// A restore waiting for the next start, in the config folder.
const PENDING: &str = "restore-pending";

/// What a backup takes and where a restore puts it.
#[derive(Debug, Clone)]
pub struct Locations {
    pub config_dir: PathBuf,
    pub overlay_dir: PathBuf,
    /// OBS's config folder, if OBS has one on this computer.
    pub obs_dir: Option<PathBuf>,
    pub home: PathBuf,
}

/// The outcome of a backup.
#[derive(Debug)]
pub struct Report {
    pub path: PathBuf,
    pub files: usize,
    pub obs: bool,
    /// Files not in the backup, with why.
    pub skipped: Vec<String>,
}

impl Report {
    /// For the settings dialog.
    pub fn summary(&self) -> String {
        let mut text = format!(
            "{} Dateien in {}",
            self.files,
            self.path.file_name().unwrap_or_default().to_string_lossy()
        );
        if !self.obs {
            text.push_str("\nOBS nicht gefunden: nur die Einstellungen der App.");
        }
        if !self.skipped.is_empty() {
            text.push_str(&format!("\nNicht gesichert: {}", self.skipped.join(", ")));
        }
        text
    }
}

/// OBS's config folder: the native one, else the Flatpak's.
pub fn find_obs_dir() -> Option<PathBuf> {
    let dirs = BaseDirs::new()?;
    [
        dirs.config_dir().join("obs-studio"),
        dirs.home_dir()
            .join(".var/app/com.obsproject.Studio/config/obs-studio"),
    ]
    .into_iter()
    .find(|dir| dir.join("basic").is_dir())
}

/// Where a restore puts OBS's files when OBS has no folder yet.
fn default_obs_dir(home: &Path) -> PathBuf {
    BaseDirs::new()
        .map(|d| d.config_dir().to_path_buf())
        .unwrap_or_else(|| home.join(".config"))
        .join("obs-studio")
}

/// Whether OBS runs: it writes its scene collection on exit and would undo
/// a restore of it.
pub fn obs_running() -> bool {
    let Ok(procs) = fs::read_dir("/proc") else {
        return false;
    };
    procs
        .flatten()
        .any(|p| fs::read_to_string(p.path().join("comm")).is_ok_and(|comm| comm.trim() == "obs"))
}

/// Writes a backup into `dest`. `label` goes into the file name.
pub fn create(loc: &Locations, dest: &Path, label: &str) -> Result<Report> {
    let mut skipped = Vec::new();
    let entries = collect(loc, &mut skipped);
    fs::create_dir_all(dest).with_context(|| format!("{} not created", dest.display()))?;
    let stamp = chrono::Local::now();
    let name = format!(
        "TFC-Backup-{}{label}.tar.gz",
        stamp.format("%Y-%m-%d-%H%M%S")
    );
    let path = dest.join(&name);
    let part = dest.join(format!("{name}.part"));

    let manifest = manifest(loc, entries.len(), &skipped, &stamp);
    let result = write_archive(&part, &entries, &manifest);
    if let Err(e) = result {
        let _ = fs::remove_file(&part);
        return Err(e);
    }
    fs::rename(&part, &path)?;
    tracing::info!(
        "Backup written: {} ({} files)",
        path.display(),
        entries.len()
    );
    Ok(Report {
        path,
        files: entries.len(),
        obs: loc.obs_dir.is_some(),
        skipped,
    })
}

/// Not the package's folder: pacman installs it, and a restore could not
/// write there.
fn backs_up_overlays(dir: &Path) -> bool {
    !dir.starts_with(PACKAGED_DIR)
}

/// Archive name → file on disk.
fn collect(loc: &Locations, skipped: &mut Vec<String>) -> BTreeMap<String, PathBuf> {
    let mut entries = BTreeMap::new();
    for name in CONFIG_FILES {
        let path = loc.config_dir.join(name);
        if path.is_file() {
            entries.insert(format!("tfc/{name}"), path);
        }
    }
    for (rel, path) in walk(&loc.config_dir.join(MATCH_LOG)) {
        entries.insert(format!("tfc/{MATCH_LOG}/{rel}"), path);
    }
    if backs_up_overlays(&loc.overlay_dir) {
        for (rel, path) in walk(&loc.overlay_dir) {
            entries.insert(format!("overlays/{rel}"), path);
        }
    }
    if let Some(obs) = &loc.obs_dir {
        collect_obs(obs, &mut entries, skipped);
    }
    entries
}

fn collect_obs(obs: &Path, entries: &mut BTreeMap<String, PathBuf>, skipped: &mut Vec<String>) {
    for name in OBS_FILES {
        let path = obs.join(name);
        if path.is_file() {
            entries.insert(format!("obs/{name}"), path);
        }
    }
    let mut media = Vec::new();
    for (rel, path) in walk(&obs.join("basic/scenes")) {
        // Only the collections: OBS keeps `.bak` copies next to them.
        if rel.contains('/') || !rel.ends_with(".json") {
            continue;
        }
        match fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        {
            Some(json) => local_files(&json, &mut media),
            None => skipped.push(format!("{rel} (unlesbar)")),
        }
        entries.insert(format!("obs/basic/scenes/{rel}"), path);
    }
    for (rel, path) in walk(&obs.join("basic/profiles")) {
        if rel.ends_with(&format!("/{OBS_SECRET}")) || rel.ends_with(".bak") {
            continue;
        }
        entries.insert(format!("obs/basic/profiles/{rel}"), path);
    }
    media.sort();
    media.dedup();
    for path in media {
        let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        if size > MAX_MEDIA_BYTES {
            skipped.push(format!("{} ({} MB)", path.display(), size / 1024 / 1024));
            continue;
        }
        if let Some(name) = media_name(&path) {
            entries.insert(name, path);
        }
    }
}

/// Files an OBS source uses: every string in the collection that is the
/// absolute path of a file (images, media, slideshows, local browser pages).
fn local_files(json: &serde_json::Value, found: &mut Vec<PathBuf>) {
    match json {
        serde_json::Value::String(s) if s.starts_with('/') => {
            let path = PathBuf::from(s);
            if path.is_file() {
                found.push(path);
            }
        }
        serde_json::Value::Array(items) => items.iter().for_each(|v| local_files(v, found)),
        serde_json::Value::Object(map) => map.values().for_each(|v| local_files(v, found)),
        _ => {}
    }
}

/// `media/` and the absolute path, e.g. `media/home/tfc/Bilder/logo.png`.
fn media_name(path: &Path) -> Option<String> {
    let rel = path.strip_prefix("/").ok()?;
    safe_rel(rel).then(|| format!("media/{}", slashed(rel)))
}

/// Files below `dir`, recursively, as (path relative to it with `/`, path).
/// Follows symlinks; skips `.git`.
fn walk(dir: &Path) -> Vec<(String, PathBuf)> {
    fn go(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_name() == ".git" {
                continue;
            }
            match fs::metadata(&path) {
                Ok(m) if m.is_dir() => go(root, &path, out),
                Ok(m) if m.is_file() => {
                    if let Ok(rel) = path.strip_prefix(root) {
                        out.push((slashed(rel), path.clone()));
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    go(dir, dir, &mut out);
    out
}

fn slashed(rel: &Path) -> String {
    rel.components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// Only plain names: no `..`, no root, no prefix.
fn safe_rel(rel: &Path) -> bool {
    rel.components().all(|c| matches!(c, Component::Normal(_)))
}

fn manifest(
    loc: &Locations,
    files: usize,
    skipped: &[String],
    stamp: &chrono::DateTime<chrono::Local>,
) -> String {
    let mut text = format!(
        "{MAGIC}\nversion={}\ncreated={}\nhome={}\noverlays={}\nobs={}\nfiles={files}\n\n",
        env!("CARGO_PKG_VERSION"),
        stamp.format("%Y-%m-%d %H:%M:%S"),
        loc.home.display(),
        loc.overlay_dir.display(),
        loc.obs_dir
            .as_ref()
            .map(|d| d.display().to_string())
            .unwrap_or_default(),
    );
    text.push_str(
        "tfc/       settings, the match on the table, the match log\n\
         overlays/  the overlay folder\n\
         obs/       OBS: scene collections and profiles, without the stream key\n\
         media/     files OBS sources use, by their absolute path\n",
    );
    for s in skipped {
        text.push_str(&format!("skipped: {s}\n"));
    }
    text
}

fn write_archive(path: &Path, entries: &BTreeMap<String, PathBuf>, manifest: &str) -> Result<()> {
    let file = File::create(path).with_context(|| format!("{} not created", path.display()))?;
    let mut tar = tar::Builder::new(GzEncoder::new(file, Compression::default()));
    let mut header = tar::Header::new_gnu();
    header.set_size(manifest.len() as u64);
    header.set_mode(0o644);
    header.set_mtime(chrono::Utc::now().timestamp().max(0) as u64);
    header.set_cksum();
    tar.append_data(&mut header, MANIFEST, manifest.as_bytes())?;
    for (name, source) in entries {
        tar.append_path_with_name(source, name)
            .with_context(|| format!("{} not read", source.display()))?;
    }
    tar.into_inner()?.finish()?.flush()?;
    Ok(())
}

/// The manifest's `key=value` lines.
#[derive(Debug, Default)]
pub struct Manifest {
    pub created: String,
    pub home: PathBuf,
}

fn read_manifest(dir: &Path) -> Result<Manifest> {
    let text = fs::read_to_string(dir.join(MANIFEST)).context("keine TFC-Sicherung")?;
    let mut lines = text.lines();
    if lines.next() != Some(MAGIC) {
        bail!("keine TFC-Sicherung (oder eine neuere Version)");
    }
    let mut manifest = Manifest::default();
    for line in lines.take_while(|l| !l.is_empty()) {
        match line.split_once('=') {
            Some(("created", v)) => manifest.created = v.to_owned(),
            Some(("home", v)) => manifest.home = PathBuf::from(v),
            _ => {}
        }
    }
    Ok(manifest)
}

/// Unpacks `archive` for the next start. Checks that it is a backup.
pub fn stage(archive: &Path, config_dir: &Path) -> Result<Manifest> {
    let tmp = config_dir.join(format!("{PENDING}.tmp"));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp)?;
    let result = unpack(archive, &tmp).and_then(|()| read_manifest(&tmp));
    match result {
        Ok(manifest) => {
            let pending = config_dir.join(PENDING);
            let _ = fs::remove_dir_all(&pending);
            fs::rename(&tmp, &pending)?;
            Ok(manifest)
        }
        Err(e) => {
            let _ = fs::remove_dir_all(&tmp);
            Err(e)
        }
    }
}

/// Only files and folders, only below `dest`.
fn unpack(archive: &Path, dest: &Path) -> Result<()> {
    let file = File::open(archive).with_context(|| format!("{} not opened", archive.display()))?;
    let mut tar = tar::Archive::new(GzDecoder::new(file));
    for entry in tar.entries().context("not a tar.gz")? {
        let mut entry = entry?;
        let kind = entry.header().entry_type();
        if !(kind.is_file() || kind.is_dir()) || !safe_rel(&entry.path()?) {
            bail!("unexpected entry {}", entry.path()?.display());
        }
        entry.unpack_in(dest)?;
    }
    Ok(())
}

pub fn has_pending(config_dir: &Path) -> bool {
    config_dir.join(PENDING).is_dir()
}

/// Applies a staged restore. Backs up what is there first, so a restore
/// can be undone. Returns what was done, for a dialog at startup.
pub fn apply_pending(
    current: &Locations,
    default_overlay_dir: &Path,
    backup_dir: &Path,
) -> Result<String> {
    let pending = current.config_dir.join(PENDING);
    let mut notes = Vec::new();
    match create(current, backup_dir, "-vor-Wiederherstellung") {
        Ok(report) => notes.push(format!(
            "Der vorherige Stand ist in {} gesichert.",
            report.path.display()
        )),
        Err(e) => {
            // Nothing is overwritten without that backup; the pending
            // restore stays for the next try.
            return Err(e.context("Stand vor der Wiederherstellung nicht gesichert"));
        }
    }
    let result = apply(&pending, current, default_overlay_dir, obs_running());
    let _ = fs::remove_dir_all(&pending);
    let mut done = result?;
    done.append(&mut notes);
    Ok(done.join("\n"))
}

fn apply(
    pending: &Path,
    current: &Locations,
    default_overlay_dir: &Path,
    obs_running: bool,
) -> Result<Vec<String>> {
    let manifest = read_manifest(pending)?;
    let remap = Remap::new(&manifest.home, &current.home);
    let mut notes = vec![format!(
        "Sicherung vom {} wiederhergestellt.",
        manifest.created
    )];

    // The app: these files are what the backup had, also when it had none.
    let tfc = pending.join("tfc");
    for name in CONFIG_FILES {
        let from = tfc.join(name);
        let to = current.config_dir.join(name);
        if from.is_file() {
            remap.copy(&from, &to)?;
        } else {
            let _ = fs::remove_file(&to);
        }
    }
    let log = tfc.join(MATCH_LOG);
    if log.is_dir() {
        copy_dir(&log, &current.config_dir.join(MATCH_LOG))?;
    }

    // Overlays go where the restored settings say.
    let overlays = pending.join("overlays");
    if overlays.is_dir() {
        let settings: Option<Settings> =
            fs::read_to_string(current.config_dir.join("settings.json"))
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok());
        let dir = settings
            .and_then(|s| s.overlay_dir)
            .unwrap_or_else(|| default_overlay_dir.to_path_buf());
        copy_dir(&overlays, &dir)?;
        notes.push(format!("Overlays: {}", dir.display()));
    }

    let obs = pending.join("obs");
    if obs.is_dir() {
        if obs_running {
            notes.push("OBS lief: OBS nicht wiederhergestellt.".to_owned());
        } else {
            let dir = current
                .obs_dir
                .clone()
                .unwrap_or_else(|| default_obs_dir(&current.home));
            for (rel, from) in walk(&obs) {
                remap.copy(&from, &dir.join(&rel))?;
            }
            let mut failed = Vec::new();
            for (rel, from) in walk(&pending.join("media")) {
                let to = remap.path(&Path::new("/").join(&rel));
                // Only into the home folder, whatever the archive says.
                if !to.starts_with(&current.home) {
                    failed.push(to.display().to_string());
                    continue;
                }
                if let Err(e) = copy_file(&from, &to) {
                    tracing::warn!("{} not restored: {e:#}", to.display());
                    failed.push(to.display().to_string());
                }
            }
            notes.push(format!(
                "OBS: {} (Streamschlüssel neu eintragen)",
                dir.display()
            ));
            if !failed.is_empty() {
                notes.push(format!("Nicht wiederhergestellt: {}", failed.join(", ")));
            }
        }
    }
    Ok(notes)
}

/// The home folder of the backup's computer → this one, in paths and in the
/// text of settings and OBS files, so a backup moves to another computer.
struct Remap {
    from: String,
    to: String,
}

impl Remap {
    fn new(from: &Path, to: &Path) -> Self {
        let (from, to) = (from.display().to_string(), to.display().to_string());
        Self { from, to }
    }

    fn active(&self) -> bool {
        !self.from.is_empty() && !self.to.is_empty() && self.from != self.to
    }

    fn path(&self, path: &Path) -> PathBuf {
        if self.active()
            && let Ok(rest) = path.strip_prefix(&self.from)
        {
            return Path::new(&self.to).join(rest);
        }
        path.to_path_buf()
    }

    /// Copies a file; JSON, INI and TOML files with the home folder replaced.
    fn copy(&self, from: &Path, to: &Path) -> Result<()> {
        let text_file = matches!(
            from.extension().and_then(|e| e.to_str()),
            Some("json" | "ini" | "toml")
        );
        if !(self.active() && text_file) {
            return copy_file(from, to);
        }
        let text = fs::read_to_string(from)?;
        let text = text.replace(&format!("{}/", self.from), &format!("{}/", self.to));
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(to, text).with_context(|| format!("{} not written", to.display()))
    }
}

fn copy_file(from: &Path, to: &Path) -> Result<()> {
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::copy(from, to).with_context(|| format!("{} not written", to.display()))?;
    Ok(())
}

/// Copies the files below `from` into `to`; files only in `to` stay.
pub fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to)?;
    for (rel, path) in walk(from) {
        copy_file(&path, &to.join(rel))?;
    }
    Ok(())
}

static RESTART: AtomicBool = AtomicBool::new(false);

/// Asks `main` to start the app again once it has quit.
pub fn request_restart() {
    RESTART.store(true, Ordering::SeqCst);
}

pub fn restart_requested() -> bool {
    RESTART.load(Ordering::SeqCst)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// A computer with the app, overlays, OBS and a logo below `home`.
    fn computer(root: &Path, home: &str) -> Locations {
        let home = root.join(home);
        let loc = Locations {
            config_dir: home.join(".config/TFCStreamManager"),
            overlay_dir: home.join("Dokumente/TFC StreamManager/Overlays"),
            obs_dir: Some(home.join(".config/obs-studio")),
            home,
        };
        fs::create_dir_all(&loc.config_dir).unwrap();
        loc
    }

    fn fill(loc: &Locations) {
        let logo = loc.home.join("Bilder/logo.png");
        write(&logo, "png");
        write(&loc.config_dir.join("settings.json"), r#"{"port": 9090}"#);
        write(&loc.config_dir.join("table_match.json"), "{}");
        write(
            &loc.config_dir.join("match_log/matches-2026-12-06.jsonl"),
            "{}\n",
        );
        write(&loc.overlay_dir.join("doppel.html"), "<html></html>");
        let obs = loc.obs_dir.as_ref().unwrap();
        write(&obs.join("user.ini"), "[Basic]\nProfile=Turnier\n");
        write(
            &obs.join("basic/scenes/Turnier.json"),
            &format!(
                r#"{{"sources": [{{"settings": {{"file": "{}", "url": "http://localhost:8080"}}}}]}}"#,
                logo.display()
            ),
        );
        write(&obs.join("basic/scenes/Turnier.json.bak"), "old");
        write(&obs.join("basic/profiles/Turnier/basic.ini"), "[Video]\n");
        write(&obs.join("basic/profiles/Turnier/service.json"), "secret");
    }

    fn names(archive: &Path) -> Vec<String> {
        let mut tar = tar::Archive::new(GzDecoder::new(File::open(archive).unwrap()));
        tar.entries()
            .unwrap()
            .map(|e| e.unwrap().path().unwrap().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn a_backup_has_the_app_overlays_obs_and_its_files() {
        let root = TempDir::new("backup");
        let loc = computer(&root, "home/tfc");
        fill(&loc);
        let report = create(&loc, &root.join("backups"), "").unwrap();
        let names = names(&report.path);
        let logo = format!("media{}", loc.home.join("Bilder/logo.png").display());
        for expected in [
            "MANIFEST.txt",
            "tfc/settings.json",
            "tfc/table_match.json",
            "tfc/match_log/matches-2026-12-06.jsonl",
            "overlays/doppel.html",
            "obs/user.ini",
            "obs/basic/scenes/Turnier.json",
            "obs/basic/profiles/Turnier/basic.ini",
            logo.as_str(),
        ] {
            assert!(
                names.iter().any(|n| n == expected),
                "{expected} in {names:?}"
            );
        }
        assert!(
            !names.iter().any(|n| n.ends_with("service.json")),
            "no stream key"
        );
        assert!(!names.iter().any(|n| n.ends_with(".bak")));
        assert_eq!(report.files + 1, names.len());
    }

    #[test]
    fn overlays_of_the_package_are_not_backed_up() {
        assert!(!backs_up_overlays(Path::new(PACKAGED_DIR)));
        assert!(backs_up_overlays(Path::new(
            "/home/tfc/Dokumente/TFC StreamManager/Overlays"
        )));
    }

    #[test]
    fn a_restore_moves_to_another_computer() {
        let root = TempDir::new("restore");
        let old = computer(&root, "home/old");
        fill(&old);
        let report = create(&old, &root.join("backups"), "").unwrap();

        let new = computer(&root, "home/new");
        write(&new.config_dir.join("table_match.json"), "stale");
        stage(&report.path, &new.config_dir).unwrap();
        assert!(has_pending(&new.config_dir));
        let notes = apply(&new.config_dir.join(PENDING), &new, &new.overlay_dir, false).unwrap();
        assert!(notes[0].starts_with("Sicherung vom"), "{notes:?}");

        assert_eq!(
            fs::read_to_string(new.config_dir.join("settings.json")).unwrap(),
            r#"{"port": 9090}"#
        );
        assert_eq!(
            fs::read_to_string(new.config_dir.join("table_match.json")).unwrap(),
            "{}"
        );
        assert!(new.overlay_dir.join("doppel.html").is_file());
        let obs = new.obs_dir.as_ref().unwrap();
        let scenes = fs::read_to_string(obs.join("basic/scenes/Turnier.json")).unwrap();
        let new_logo = new.home.join("Bilder/logo.png");
        assert!(scenes.contains(&new_logo.display().to_string()), "{scenes}");
        assert!(!scenes.contains("home/old"));
        assert_eq!(fs::read_to_string(new_logo).unwrap(), "png");
    }

    #[test]
    fn obs_is_left_alone_while_it_runs() {
        let root = TempDir::new("restore-obs");
        let loc = computer(&root, "home/tfc");
        fill(&loc);
        let report = create(&loc, &root.join("backups"), "").unwrap();
        let obs = loc.obs_dir.as_ref().unwrap();
        write(&obs.join("user.ini"), "changed");
        stage(&report.path, &loc.config_dir).unwrap();
        let notes = apply(&loc.config_dir.join(PENDING), &loc, &loc.overlay_dir, true).unwrap();
        assert!(notes.iter().any(|n| n.starts_with("OBS lief")));
        assert_eq!(fs::read_to_string(obs.join("user.ini")).unwrap(), "changed");
    }

    #[test]
    fn a_restore_needs_a_backup() {
        let root = TempDir::new("not-a-backup");
        let archive = root.join("other.tar.gz");
        let mut tar = tar::Builder::new(GzEncoder::new(
            File::create(&archive).unwrap(),
            Compression::default(),
        ));
        let mut header = tar::Header::new_gnu();
        header.set_size(2);
        header.set_cksum();
        tar.append_data(&mut header, "x.txt", &b"hi"[..]).unwrap();
        tar.into_inner().unwrap().finish().unwrap();
        let config = root.join("config");
        fs::create_dir_all(&config).unwrap();
        assert!(stage(&archive, &config).is_err());
        assert!(!has_pending(&config));
    }

    /// A backup with a valid manifest and `entry`, written as raw tar
    /// headers: the tar crate refuses to write such paths itself.
    fn archive_with(root: &Path, entry: tar::Header) -> PathBuf {
        let archive = root.join("evil.tar.gz");
        let mut tar = tar::Builder::new(GzEncoder::new(
            File::create(&archive).unwrap(),
            Compression::default(),
        ));
        let manifest = format!("{MAGIC}\ncreated=x\nhome=/h\n\n");
        let mut header = tar::Header::new_gnu();
        header.set_size(manifest.len() as u64);
        header.set_cksum();
        tar.append_data(&mut header, MANIFEST, manifest.as_bytes())
            .unwrap();
        tar.append(&entry, &b"evil"[..]).unwrap();
        tar.into_inner().unwrap().finish().unwrap();
        archive
    }

    fn header(path: &str, kind: tar::EntryType) -> tar::Header {
        let mut header = tar::Header::new_old();
        header.as_old_mut().name[..path.len()].copy_from_slice(path.as_bytes());
        header.set_entry_type(kind);
        header.set_mode(0o644);
        header.set_size(if kind.is_file() { 4 } else { 0 });
        header.set_cksum();
        header
    }

    #[test]
    fn a_restore_refuses_entries_outside_its_folder() {
        let mut symlink = header("link", tar::EntryType::Symlink);
        symlink.set_link_name("/etc").unwrap();
        symlink.set_cksum();
        let cases = [
            ("..", header("../evil", tar::EntryType::Regular)),
            ("absolute", header("/tmp/tfc-evil", tar::EntryType::Regular)),
            ("symlink", symlink),
        ];
        for (what, entry) in cases {
            let root = TempDir::new("evil-backup");
            let config = root.join("config");
            fs::create_dir_all(&config).unwrap();
            let archive = archive_with(&root, entry);
            assert!(stage(&archive, &config).is_err(), "{what}");
            assert!(!has_pending(&config), "{what}");
            assert!(!config.join("evil").exists(), "{what}");
            assert!(!config.join("restore-pending.tmp").exists(), "{what}");
        }
    }

    #[test]
    fn only_paths_inside_the_old_home_move() {
        let remap = Remap::new(Path::new("/Users/ben"), Path::new("/home/tfc"));
        let path = |p: &str| remap.path(Path::new(p));
        assert_eq!(
            path("/Users/ben/Videos/a.mp4"),
            Path::new("/home/tfc/Videos/a.mp4")
        );
        assert_eq!(
            path("/Users/benjamin/a.mp4"),
            Path::new("/Users/benjamin/a.mp4")
        );
        assert_eq!(
            path("/Volumes/Media/a.mp4"),
            Path::new("/Volumes/Media/a.mp4")
        );

        let root = TempDir::new("remap-text");
        let from = root.join("scenes.json");
        write(
            &from,
            r#"{"a": "/Users/ben/logo.png", "b": "/Users/benjamin/logo.png"}"#,
        );
        let to = root.join("out/scenes.json");
        remap.copy(&from, &to).unwrap();
        assert_eq!(
            fs::read_to_string(&to).unwrap(),
            r#"{"a": "/home/tfc/logo.png", "b": "/Users/benjamin/logo.png"}"#
        );
    }
}
