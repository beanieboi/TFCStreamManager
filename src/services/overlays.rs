//! Overlay templates (ADR 0010). They all come from one folder, the overlay
//! folder; the app has none built in. The pacman package brings the club's as
//! files ([`PACKAGED_DIR`]). The folder is read on
//! every request, and [`OverlayLibrary::fingerprint`] lets open pages reload
//! when a file changes.
//!
//! `overlay.js` is not a template but the protocol between server and page;
//! it ships with the app, read from the source tree when that is there.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

const EXTENSION: &str = "html";

/// The club's templates, owned by the pacman package (packaging/PKGBUILD).
pub const PACKAGED_DIR: &str = "/usr/share/tfc-stream-manager/overlays";

/// Binds a template's `{{placeholders}}` to `/api/overlay` (ADR 0011).
const SCRIPT: &str = include_str!("../../assets/overlay.js");
const SCRIPT_FILE: &str = "overlay.js";

/// `linux/assets/` in the source tree, when the app runs from it, so the
/// script can be edited without a rebuild. Debug builds only: a release
/// build always serves the script it was built with, even when its source
/// tree is still around (e.g. after `makepkg` on the streaming computer).
fn source_dir() -> Option<PathBuf> {
    if !cfg!(debug_assertions) {
        return None;
    }
    let dir = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/assets"));
    dir.is_dir().then_some(dir)
}

/// The format a template is made for (`tfc:format`). It decides the format
/// of a Kickertool or Frei match while the template is on air.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemplateFormat {
    Sets,
    Race,
}

/// Who a template is made for (`tfc:players`): one player per side, or two.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemplatePlayers {
    Singles,
    Doubles,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
    /// File name without `.html`; the template is served at `/overlay/<id>`.
    pub id: String,
    /// `tfc:name`, or the id.
    pub name: String,
    /// `tfc:sources`; `None` fits every source.
    sources: Option<Vec<String>>,
    /// `tfc:format`; `None` leaves the format alone.
    pub format: Option<TemplateFormat>,
    /// `tfc:players`; `None` fits singles and doubles.
    pub players: Option<TemplatePlayers>,
    pub html: String,
}

impl Template {
    fn new(id: String, html: String) -> Self {
        let name = meta(&html, "tfc:name")
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| id.clone());
        let sources =
            meta(&html, "tfc:sources").map(|s| s.split_whitespace().map(str::to_owned).collect());
        let format = match meta(&html, "tfc:format").as_deref().map(str::trim) {
            Some("race") => Some(TemplateFormat::Race),
            Some("sets") => Some(TemplateFormat::Sets),
            _ => None,
        };
        let players = match meta(&html, "tfc:players").as_deref().map(str::trim) {
            Some("singles") => Some(TemplatePlayers::Singles),
            Some("doubles") => Some(TemplatePlayers::Doubles),
            _ => None,
        };
        Self {
            id,
            name,
            sources,
            format,
            players,
            html,
        }
    }

    /// Whether the server's `{{placeholder}}` appears in the template.
    pub fn uses(&self, placeholder: &str) -> bool {
        self.html.contains(&format!("{{{{{placeholder}}}}}"))
    }

    /// Whether the template fits a selection key: a source (`kickertool`),
    /// or a source with what the match on the table demands: its format
    /// (`mtfv:sets`) or its players (`kickertool:doubles`).
    pub fn fits(&self, key: &str) -> bool {
        let source = key.split_once(':').map_or(key, |(source, _)| source);
        let source_fits = self
            .sources
            .as_ref()
            .is_none_or(|sources| sources.iter().any(|s| s == source));
        // A race template never serves a set league, a singles template
        // never a doubles match, and a Frei Einzel or Doppel is played in
        // sets.
        let (format, players) = demands(key);
        source_fits
            && format.is_none_or(|f| self.format.is_none_or(|own| own == f))
            && players.is_none_or(|p| self.players.is_none_or(|own| own == p))
    }

    /// How many of the key's demands the template declares itself (rather
    /// than not contradicting them). The automatic choice prefers more.
    fn declares(&self, key: &str) -> usize {
        let (format, players) = demands(key);
        usize::from(format.is_some() && self.format == format)
            + usize::from(players.is_some() && self.players == players)
    }
}

/// Clones share the folder, so choosing another one in the settings applies
/// to the server and the main window at once.
#[derive(Debug, Clone)]
pub struct OverlayLibrary {
    dir: Arc<RwLock<PathBuf>>,
    /// Where `overlay.js` is read from, if not the copy compiled in.
    script_dir: Option<PathBuf>,
}

impl OverlayLibrary {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir: Arc::new(RwLock::new(dir)),
            script_dir: source_dir(),
        }
    }

    pub fn dir(&self) -> PathBuf {
        self.dir.read().expect("overlay dir lock").clone()
    }

    pub fn set_dir(&self, dir: PathBuf) {
        *self.dir.write().expect("overlay dir lock") = dir;
    }

    /// The script the server adds to every overlay page.
    pub fn script(&self) -> Cow<'static, str> {
        self.script_dir
            .as_ref()
            .and_then(|dir| std::fs::read_to_string(dir.join(SCRIPT_FILE)).ok())
            .map_or(Cow::Borrowed(SCRIPT), Cow::Owned)
    }

    /// Changes when a template or the script is added, removed or edited.
    pub fn fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        let script = self.script_dir.as_ref().map(|d| d.join(SCRIPT_FILE));
        let mut files: Vec<_> = std::fs::read_dir(self.dir())
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|e| e == EXTENSION))
            .chain(script)
            .filter_map(|path| {
                let meta = std::fs::metadata(&path).ok()?;
                Some((path, meta.modified().ok(), meta.len()))
            })
            .collect();
        files.sort();
        files.hash(&mut hasher);
        hasher.finish()
    }

    /// What the overlay pages are made of, as a hash of the templates and the
    /// script. The same after a restart, unless something changed.
    pub fn version(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(self.script().as_bytes());
        for (id, html) in self.read_files() {
            hasher.update(format!("\0{id}\0{html}"));
        }
        let hash = hasher.finalize();
        hash[..8].iter().map(|b| format!("{b:02x}")).collect()
    }

    /// The templates in the folder, by file name.
    pub fn templates(&self) -> Vec<Template> {
        self.read_files()
            .into_iter()
            .map(|(id, html)| Template::new(id, html))
            .collect()
    }

    pub fn get(&self, id: &str) -> Option<Template> {
        self.templates().into_iter().find(|t| t.id == id)
    }

    fn read_files(&self) -> BTreeMap<String, String> {
        let Ok(entries) = std::fs::read_dir(self.dir()) else {
            return BTreeMap::new();
        };
        entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|e| e == EXTENSION))
            .filter_map(|path| {
                let id = path.file_stem()?.to_str()?.to_owned();
                if id.starts_with('.') {
                    return None;
                }
                match std::fs::read_to_string(&path) {
                    Ok(html) => Some((id, html)),
                    Err(e) => {
                        tracing::warn!("Skipping overlay {}: {e}", path.display());
                        None
                    }
                }
            })
            .collect()
    }
}

/// What a selection key demands of a template: a format and/or players.
/// `manual:singles` and `manual:doubles` are played in sets.
fn demands(key: &str) -> (Option<TemplateFormat>, Option<TemplatePlayers>) {
    let Some((source, demand)) = key.split_once(':') else {
        return (None, None);
    };
    let frei_sets = (source == "manual").then_some(TemplateFormat::Sets);
    match demand {
        "race" => (Some(TemplateFormat::Race), None),
        "sets" => (Some(TemplateFormat::Sets), None),
        "singles" => (frei_sets, Some(TemplatePlayers::Singles)),
        "doubles" => (frei_sets, Some(TemplatePlayers::Doubles)),
        _ => (None, None),
    }
}

/// The template for a selection key (see [`Template::fits`]): of those
/// fitting it, the first that declares the most of what the key demands
/// (templates are ordered by file name), else the first one.
pub fn select<'a>(templates: &'a [Template], key: Option<&str>) -> Option<&'a Template> {
    let Some(key) = key else {
        return templates.first();
    };
    let fitting = || templates.iter().filter(|t| t.fits(key));
    fitting()
        .map(|t| t.declares(key))
        .max()
        .and_then(|best| fitting().find(|t| t.declares(key) == best))
        .or_else(|| templates.first())
}

/// `content` of `<meta name="{name}">` in the head.
fn meta(html: &str, name: &str) -> Option<String> {
    let head = html.split("</head>").next().unwrap_or(html);
    let mut rest = head;
    while let Some(start) = rest.find("<meta") {
        let after = &rest[start + "<meta".len()..];
        let end = after.find('>')?;
        let tag = &after[..end];
        if attribute(tag, "name").as_deref() == Some(name) {
            return attribute(tag, "content");
        }
        rest = &after[end..];
    }
    None
}

fn attribute(tag: &str, attr: &str) -> Option<String> {
    let mut rest = tag;
    loop {
        let i = rest.find(attr)?;
        let starts_word = i == 0 || rest.as_bytes()[i - 1].is_ascii_whitespace();
        let after = &rest[i + attr.len()..];
        if starts_word && let Some(value) = after.trim_start().strip_prefix('=') {
            let value = value.trim_start();
            return match value.chars().next()? {
                quote @ ('"' | '\'') => {
                    let inner = &value[1..];
                    Some(inner[..inner.find(quote)?].to_owned())
                }
                _ => {
                    let end = value
                        .find(|c: char| c.is_ascii_whitespace() || c == '/')
                        .unwrap_or(value.len());
                    Some(value[..end].to_owned())
                }
            };
        }
        rest = after;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use std::path::Path;
    use std::sync::OnceLock;

    fn template(id: &str, head: &str) -> Template {
        Template::new(
            id.to_owned(),
            format!("<html><head>{head}</head><body></body></html>"),
        )
    }

    /// Two templates: one for Kickertool and Frei in sets, one for MTFV and
    /// Frei races.
    const FIXTURE: [(&str, &str); 2] = [
        (
            "player_overlay.html",
            r#"<html><head><meta name="tfc:name" content="Turnier Einzel">
<meta name="tfc:sources" content="kickertool manual">
<meta name="tfc:format" content="sets"></head>
<body><div>{{teamA}} {{scoreA}}</div></body></html>"#,
        ),
        (
            "mtfv_race_42.html",
            r#"<html><head><meta name="tfc:name" content="MTFV Race 42">
<meta name="tfc:sources" content="mtfv manual">
<meta name="tfc:format" content="race"></head>
<body><div>{{teamA}} {{segmentNumber}}</div></body></html>"#,
        ),
    ];

    /// The fixture templates, read only: tests that only read share one
    /// folder, named after its content, so a changed fixture never meets
    /// the files of an older one. Tests that change files use
    /// [`library_in`] with a [`TempDir`].
    pub(crate) fn test_library() -> OverlayLibrary {
        static DIR: OnceLock<PathBuf> = OnceLock::new();
        let dir = DIR.get_or_init(|| {
            use std::hash::{DefaultHasher, Hash, Hasher};
            let mut hasher = DefaultHasher::new();
            FIXTURE.hash(&mut hasher);
            let dir = std::env::temp_dir()
                .join(format!("tfc-test-overlay-fixture-{:016x}", hasher.finish()));
            std::fs::create_dir_all(&dir).unwrap();
            write_fixture(&dir);
            dir
        });
        OverlayLibrary::new(dir.clone())
    }

    /// The fixture templates in `dir`.
    fn library_in(dir: &TempDir) -> OverlayLibrary {
        write_fixture(dir);
        OverlayLibrary::new(dir.path_buf())
    }

    /// Each file written whole and renamed into place, so a test reading the
    /// shared folder never sees half a file.
    fn write_fixture(dir: &Path) {
        for (name, html) in FIXTURE {
            let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
            std::fs::write(&tmp, html).unwrap();
            std::fs::rename(tmp, dir.join(name)).unwrap();
        }
    }

    #[test]
    fn meta_tags_in_any_form() {
        let t = template(
            "a",
            r#"<meta charset="utf-8"><meta content='Team' name="tfc:name" /><meta name=tfc:sources content="mtfv manual">"#,
        );
        assert_eq!(t.name, "Team");
        assert!(t.fits("mtfv"));
        assert!(t.fits("manual"));
        assert!(!t.fits("kickertool"));
    }

    #[test]
    fn without_meta_tags_named_by_id_and_fits_all() {
        let t = template("my_overlay", "");
        assert_eq!(t.name, "my_overlay");
        assert!(t.fits("kickertool"));
        assert_eq!(t.format, None);
    }

    #[test]
    fn placeholders_are_matched_whole() {
        let t = Template::new("a".into(), "{{teamAPlayer}} {{scoreA}}".into());
        assert!(t.uses("teamAPlayer"));
        assert!(t.uses("scoreA"));
        assert!(!t.uses("teamA"));
        assert!(!t.uses("score"));
    }

    #[test]
    fn meta_outside_head_is_ignored() {
        let t = Template::new(
            "a".into(),
            r#"<head></head><body><meta name="tfc:name" content="X"></body>"#.into(),
        );
        assert_eq!(t.name, "a");
    }

    #[test]
    fn clones_share_the_folder() {
        let dir = TempDir::new("overlays");
        let library = library_in(&dir);
        let other = TempDir::new("other");
        let clone = library.clone();
        clone.set_dir(other.path_buf());
        assert!(library.templates().is_empty());
    }

    #[test]
    fn nothing_is_built_in() {
        let dir = TempDir::new("empty");
        let library = OverlayLibrary::new(dir.path_buf());
        assert!(library.templates().is_empty());
        assert!(library.get("player_overlay").is_none());
    }

    #[test]
    fn templates_declare_sources_and_formats() {
        let library = test_library();
        let templates = library.templates();
        let pick = |source| select(&templates, Some(source)).unwrap();
        assert_eq!(pick("kickertool").id, "player_overlay");
        assert_eq!(pick("mtfv").id, "mtfv_race_42");
        let format = |id| library.get(id).unwrap().format;
        assert_eq!(format("player_overlay"), Some(TemplateFormat::Sets));
        assert_eq!(format("mtfv_race_42"), Some(TemplateFormat::Race));
    }

    #[test]
    fn edits_are_read_on_every_call() {
        let dir = TempDir::new("edits");
        let library = library_in(&dir);
        std::fs::write(
            library.dir().join("player_overlay.html"),
            "<head></head>edited",
        )
        .unwrap();
        assert!(
            library
                .get("player_overlay")
                .unwrap()
                .html
                .ends_with("edited")
        );
        std::fs::write(library.dir().join("zeta.html"), "<head></head>").unwrap();
        assert!(library.get("zeta").is_some());
        std::fs::write(library.dir().join(".hidden.html"), "").unwrap();
        std::fs::write(library.dir().join("notes.txt"), "").unwrap();
        assert_eq!(library.templates().len(), 3);
    }

    #[test]
    fn fingerprint_follows_file_changes() {
        let tmp = TempDir::new("fingerprint");
        let library = OverlayLibrary {
            script_dir: None,
            ..OverlayLibrary::new(tmp.path_buf())
        };
        let dir = library.dir();
        let empty = library.fingerprint();
        std::fs::write(dir.join("a.html"), "<head></head>1").unwrap();
        let one = library.fingerprint();
        assert_ne!(empty, one);
        assert_eq!(one, library.fingerprint(), "stable without changes");
        std::fs::write(dir.join("a.html"), "<head></head>longer").unwrap();
        assert_ne!(one, library.fingerprint(), "an edit changes it");
        std::fs::write(dir.join("notes.txt"), "x").unwrap();
        let before = library.fingerprint();
        std::fs::write(dir.join("notes.txt"), "xy").unwrap();
        assert_eq!(before, library.fingerprint(), "other files do not count");
    }

    #[test]
    fn script_from_the_source_tree_or_compiled_in() {
        let dir = TempDir::new("script");
        std::fs::write(dir.join("overlay.js"), "// edited").unwrap();
        let from_source = OverlayLibrary {
            script_dir: Some(dir.path_buf()),
            ..OverlayLibrary::new(PathBuf::from("/nonexistent"))
        };
        assert_eq!(from_source.script(), "// edited");
        let compiled = OverlayLibrary {
            script_dir: None,
            ..OverlayLibrary::new(PathBuf::from("/nonexistent"))
        };
        assert_eq!(compiled.script(), SCRIPT);
    }

    #[test]
    fn mtfv_templates_are_picked_by_format() {
        let templates = [
            template(
                "race",
                r#"<meta name="tfc:sources" content="mtfv"><meta name="tfc:format" content="race">"#,
            ),
            template(
                "sets",
                r#"<meta name="tfc:sources" content="mtfv"><meta name="tfc:format" content="sets">"#,
            ),
        ];
        assert_eq!(select(&templates, Some("mtfv:race")).unwrap().id, "race");
        assert_eq!(select(&templates, Some("mtfv:sets")).unwrap().id, "sets");
        assert!(
            template("any", "").fits("mtfv:sets"),
            "no tfc:format fits all"
        );
    }

    #[test]
    fn kickertool_templates_are_picked_by_players() {
        let templates = [
            template(
                "einzel",
                r#"<meta name="tfc:sources" content="kickertool"><meta name="tfc:players" content="singles">"#,
            ),
            template(
                "doppel",
                r#"<meta name="tfc:sources" content="kickertool"><meta name="tfc:players" content="doubles">"#,
            ),
            template("race", r#"<meta name="tfc:format" content="race">"#),
        ];
        let pick = |key| select(&templates, Some(key)).unwrap().id.clone();
        assert_eq!(pick("kickertool:singles"), "einzel");
        assert_eq!(pick("kickertool:doubles"), "doppel");
        assert!(
            !templates[0].fits("kickertool:doubles"),
            "singles never for doubles"
        );
        assert!(
            templates[2].fits("kickertool:doubles"),
            "no tfc:players fits both"
        );
    }

    #[test]
    fn frei_kinds_pick_their_templates() {
        let templates = [
            template(
                "a_race",
                r#"<meta name="tfc:sources" content="mtfv manual"><meta name="tfc:format" content="race">"#,
            ),
            template(
                "einzel",
                r#"<meta name="tfc:sources" content="kickertool manual"><meta name="tfc:format" content="sets"><meta name="tfc:players" content="singles">"#,
            ),
            template(
                "doppel",
                r#"<meta name="tfc:sources" content="kickertool manual"><meta name="tfc:format" content="sets"><meta name="tfc:players" content="doubles">"#,
            ),
            template("plain", ""),
        ];
        let pick = |key| select(&templates, Some(key)).unwrap().id.clone();
        assert_eq!(
            pick("manual:singles"),
            "einzel",
            "not the race template that sorts first"
        );
        assert_eq!(pick("manual:doubles"), "doppel");
        assert_eq!(pick("manual:race"), "a_race");
        assert!(
            !templates[0].fits("manual:doubles"),
            "a Frei Doppel is sets"
        );
        assert!(
            templates[3].fits("manual:doubles"),
            "a plain template fits all"
        );
    }

    #[test]
    fn selection_falls_back_to_the_first() {
        let templates = [
            template("a", r#"<meta name="tfc:sources" content="manual">"#),
            template("b", r#"<meta name="tfc:sources" content="kickertool">"#),
        ];
        assert_eq!(select(&templates, Some("kickertool")).unwrap().id, "b");
        assert_eq!(select(&templates, Some("other")).unwrap().id, "a");
        assert_eq!(select(&templates, None).unwrap().id, "a");
        assert!(select(&[], Some("kickertool")).is_none());
    }
}
