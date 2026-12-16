//! Freedesktop icon theme and custom icon pack resolver.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use iskele_core::IconResolver;

use crate::scanner::{KeyFile, dedup_paths, xdg_data_dirs, xdg_data_home};

/// Resolves icon names through Freedesktop icon themes.
///
/// Absolute icon paths are returned when the file exists. Otherwise the optional
/// `icon_pack` (a theme name, or an absolute theme directory) is searched before
/// `hicolor`. Theme directories are loaded from `~/.icons`, `$XDG_DATA_HOME/icons`,
/// and the `icons` subdirectory of each `$XDG_DATA_DIRS` entry. PNG, SVG, and XPM
/// files are considered, preferring the directory whose declared size is closest
/// to `preferred_size`.
#[derive(Debug, Clone)]
pub struct FreedesktopIconResolver {
    theme_bases: Vec<PathBuf>,
    loose_dirs: Vec<PathBuf>,
}

impl Default for FreedesktopIconResolver {
    fn default() -> Self {
        let theme_bases = default_theme_bases();
        let mut loose_dirs = theme_bases.clone();
        loose_dirs.push(PathBuf::from("/usr/local/share/pixmaps"));
        loose_dirs.push(PathBuf::from("/usr/share/pixmaps"));
        Self {
            theme_bases,
            loose_dirs: dedup_paths(loose_dirs),
        }
    }
}

impl FreedesktopIconResolver {
    /// Searches themes under `theme_bases` and unthemed files under `loose_dirs`.
    #[must_use]
    pub fn with_search_paths(theme_bases: Vec<PathBuf>, loose_dirs: Vec<PathBuf>) -> Self {
        Self {
            theme_bases,
            loose_dirs,
        }
    }

    fn resolve_named(
        &self,
        icon_name: &str,
        preferred_size: u32,
        icon_pack: Option<&str>,
    ) -> Option<PathBuf> {
        let mut visited = HashSet::new();
        if let Some(pack) = icon_pack.map(str::trim).filter(|pack| !pack.is_empty()) {
            let pack_path = Path::new(pack);
            if pack_path.is_absolute() && pack_path.is_dir() {
                if let Some(found) = lookup_theme_root(
                    pack_path,
                    icon_name,
                    preferred_size,
                    &self.theme_bases,
                    &mut visited,
                ) {
                    return Some(found);
                }
            } else if let Some(found) = lookup_named_theme(
                pack,
                icon_name,
                preferred_size,
                &self.theme_bases,
                &mut visited,
            ) {
                return Some(found);
            }
        }
        if let Some(found) = lookup_named_theme(
            "hicolor",
            icon_name,
            preferred_size,
            &self.theme_bases,
            &mut visited,
        ) {
            return Some(found);
        }
        self.loose_dirs
            .iter()
            .find_map(|dir| find_icon_file(dir, icon_name))
    }
}

impl IconResolver for FreedesktopIconResolver {
    fn resolve_icon(
        &self,
        icon_name: &str,
        preferred_size: u32,
        icon_pack: Option<&str>,
    ) -> Option<PathBuf> {
        if icon_name.is_empty() {
            return None;
        }
        let as_path = Path::new(icon_name);
        if as_path.is_absolute() {
            return as_path.is_file().then(|| as_path.to_path_buf());
        }
        self.resolve_named(icon_name, preferred_size, icon_pack)
    }
}

fn default_theme_bases() -> Vec<PathBuf> {
    let mut bases = Vec::new();
    if let Some(home) = dirs::home_dir() {
        bases.push(home.join(".icons"));
    }
    if let Some(data_home) = xdg_data_home() {
        bases.push(data_home.join("icons"));
    }
    for dir in xdg_data_dirs() {
        bases.push(dir.join("icons"));
    }
    bases.push(PathBuf::from("/usr/local/share/icons"));
    bases.push(PathBuf::from("/usr/share/icons"));
    dedup_paths(bases)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DirKind {
    Fixed,
    Threshold,
    Scalable,
}

struct DirRule {
    relative: String,
    size: u32,
    min_size: u32,
    max_size: u32,
    threshold: u32,
    kind: DirKind,
}

struct ThemeInfo {
    inherits: Vec<String>,
    rules: Vec<DirRule>,
}

struct Candidate {
    distance: u32,
    kind_rank: u8,
    nominal_size: u32,
    path: PathBuf,
}

fn lookup_named_theme(
    name: &str,
    icon: &str,
    preferred: u32,
    bases: &[PathBuf],
    visited: &mut HashSet<String>,
) -> Option<PathBuf> {
    if !visited.insert(name.to_owned()) {
        return None;
    }
    let mut inherits = Vec::new();
    let mut best: Option<Candidate> = None;
    for base in bases {
        let root = base.join(name);
        if !root.is_dir() {
            continue;
        }
        let info = load_theme(&root);
        if inherits.is_empty() {
            inherits.clone_from(&info.inherits);
        }
        if let Some(candidate) = best_candidate(&root, &info.rules, icon, preferred) {
            if best
                .as_ref()
                .is_none_or(|current| is_better(&candidate, current))
            {
                best = Some(candidate);
            }
        }
    }
    if let Some(best) = best {
        return Some(best.path);
    }
    for parent in inherits {
        if let Some(path) = lookup_named_theme(&parent, icon, preferred, bases, visited) {
            return Some(path);
        }
    }
    None
}

fn lookup_theme_root(
    root: &Path,
    icon: &str,
    preferred: u32,
    bases: &[PathBuf],
    visited: &mut HashSet<String>,
) -> Option<PathBuf> {
    let info = load_theme(root);
    if let Some(candidate) = best_candidate(root, &info.rules, icon, preferred) {
        return Some(candidate.path);
    }
    for parent in info.inherits {
        if let Some(path) = lookup_named_theme(&parent, icon, preferred, bases, visited) {
            return Some(path);
        }
    }
    None
}

fn load_theme(root: &Path) -> ThemeInfo {
    let index = root.join("index.theme");
    if let Ok(text) = fs::read_to_string(&index) {
        return parse_index(&text);
    }
    ThemeInfo {
        inherits: Vec::new(),
        rules: discover_rules(root),
    }
}

fn parse_index(text: &str) -> ThemeInfo {
    let file = KeyFile::parse(text);
    let inherits = file
        .get("Icon Theme", "Inherits")
        .map(split_list)
        .unwrap_or_default();
    let directories = file
        .get("Icon Theme", "Directories")
        .map(split_list)
        .unwrap_or_default();
    let mut rules = Vec::new();
    for dir in directories {
        let Some(entries) = file.group_entries(&dir) else {
            continue;
        };
        let Some(size) = entry(entries, "Size").and_then(|value| value.parse().ok()) else {
            continue;
        };
        if size == 0 {
            continue;
        }
        let kind = match entry(entries, "Type").unwrap_or("Threshold") {
            value if value.eq_ignore_ascii_case("Fixed") => DirKind::Fixed,
            value if value.eq_ignore_ascii_case("Scalable") => DirKind::Scalable,
            _ => DirKind::Threshold,
        };
        let min_size = entry(entries, "MinSize")
            .and_then(|value| value.parse().ok())
            .unwrap_or(size);
        let max_size = entry(entries, "MaxSize")
            .and_then(|value| value.parse().ok())
            .unwrap_or(size);
        let threshold = entry(entries, "Threshold")
            .and_then(|value| value.parse().ok())
            .unwrap_or(2);
        rules.push(DirRule {
            relative: dir,
            size,
            min_size,
            max_size,
            threshold,
            kind,
        });
    }
    ThemeInfo { inherits, rules }
}

fn entry<'a>(entries: &'a [(String, String)], key: &str) -> Option<&'a str> {
    entries
        .iter()
        .find(|(entry_key, _)| entry_key == key)
        .map(|(_, value)| value.as_str())
}

fn split_list(value: &str) -> Vec<String> {
    value
        .split([',', ';'])
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn discover_rules(root: &Path) -> Vec<DirRule> {
    let mut rules = Vec::new();
    let Ok(entries) = fs::read_dir(root) else {
        return rules;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if let Some(size) = parse_nxn(&name) {
            rules.push(fixed_rule(name.as_ref(), size));
            push_context_dirs(&path, &name, size, &mut rules);
        } else if name.eq_ignore_ascii_case("scalable") {
            rules.push(scalable_rule(name.as_ref()));
            push_context_dirs(&path, &name, 128, &mut rules);
        }
    }
    rules
}

fn push_context_dirs(dir: &Path, name: &str, size: u32, rules: &mut Vec<DirRule>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry.path().is_dir() {
            continue;
        }
        let child = entry.file_name();
        let relative = format!("{name}/{}", child.to_string_lossy());
        if name.eq_ignore_ascii_case("scalable") {
            rules.push(scalable_rule(&relative));
        } else {
            rules.push(fixed_rule(&relative, size));
        }
    }
}

fn fixed_rule(relative: &str, size: u32) -> DirRule {
    DirRule {
        relative: relative.to_owned(),
        size,
        min_size: size,
        max_size: size,
        threshold: 0,
        kind: DirKind::Fixed,
    }
}

fn scalable_rule(relative: &str) -> DirRule {
    DirRule {
        relative: relative.to_owned(),
        size: 128,
        min_size: 1,
        max_size: 512,
        threshold: 0,
        kind: DirKind::Scalable,
    }
}

fn parse_nxn(name: &str) -> Option<u32> {
    let (width, height) = name.split_once('x')?;
    let width: u32 = width.parse().ok()?;
    let height_digits: String = height.chars().take_while(char::is_ascii_digit).collect();
    let height: u32 = height_digits.parse().ok()?;
    (width == height && width > 0).then_some(width)
}

fn best_candidate(root: &Path, rules: &[DirRule], icon: &str, preferred: u32) -> Option<Candidate> {
    let mut best: Option<Candidate> = None;
    for rule in rules {
        let Some(path) = find_icon_file(&root.join(&rule.relative), icon) else {
            continue;
        };
        let candidate = Candidate {
            distance: size_distance(rule, preferred),
            kind_rank: kind_rank(rule.kind),
            nominal_size: rule.size,
            path,
        };
        if best
            .as_ref()
            .is_none_or(|current| is_better(&candidate, current))
        {
            best = Some(candidate);
        }
    }
    if best.is_some() || !rules.is_empty() {
        return best;
    }
    find_icon_file(root, icon).map(|path| Candidate {
        distance: u32::MAX / 4,
        kind_rank: u8::MAX,
        nominal_size: 0,
        path,
    })
}

fn size_distance(rule: &DirRule, preferred: u32) -> u32 {
    match rule.kind {
        DirKind::Fixed => rule.size.abs_diff(preferred),
        DirKind::Scalable => {
            if preferred < rule.min_size {
                rule.min_size.saturating_sub(preferred)
            } else {
                preferred.saturating_sub(rule.max_size)
            }
        }
        DirKind::Threshold => rule.size.abs_diff(preferred).saturating_sub(rule.threshold),
    }
}

fn kind_rank(kind: DirKind) -> u8 {
    match kind {
        DirKind::Fixed => 0,
        DirKind::Threshold => 1,
        DirKind::Scalable => 2,
    }
}

fn is_better(candidate: &Candidate, current: &Candidate) -> bool {
    (
        candidate.distance,
        candidate.kind_rank,
        std::cmp::Reverse(candidate.nominal_size),
    ) < (
        current.distance,
        current.kind_rank,
        std::cmp::Reverse(current.nominal_size),
    )
}

fn find_icon_file(dir: &Path, name: &str) -> Option<PathBuf> {
    if !dir.is_dir() {
        return None;
    }
    let stem = strip_icon_ext(name);
    for ext in ["png", "svg", "xpm"] {
        let candidate = dir.join(format!("{stem}.{ext}"));
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    if stem != name {
        let exact = dir.join(name);
        if exact.is_file() {
            return Some(exact);
        }
    }
    None
}

fn strip_icon_ext(name: &str) -> &str {
    let bytes = name.as_bytes();
    for ext in [b".png".as_slice(), b".svg", b".xpm"] {
        if bytes.len() > ext.len() && bytes[bytes.len() - ext.len()..].eq_ignore_ascii_case(ext) {
            return &name[..name.len() - ext.len()];
        }
    }
    name
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use iskele_core::IconResolver;

    use super::*;

    fn touch(path: &Path, body: &[u8]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("mkdir");
        }
        fs::write(path, body).expect("write");
    }

    fn fixture() -> (tempfile::TempDir, FreedesktopIconResolver) {
        let root = tempfile::tempdir().expect("tempdir");
        let base = root.path().join("icons");
        let pixmaps = root.path().join("pixmaps");
        touch(
            &base.join("Mint-Y/index.theme"),
            b"\
[Icon Theme]
Name=Mint-Y
Inherits=hicolor
Directories=16x16/apps,48x48/apps

[16x16/apps]
Size=16
Type=Fixed
Context=Applications

[48x48/apps]
Size=48
Type=Fixed
Context=Applications
",
        );
        touch(&base.join("Mint-Y/16x16/apps/firefox.png"), b"16");
        touch(&base.join("Mint-Y/48x48/apps/firefox.png"), b"48");
        touch(&base.join("Mint-Y/48x48/apps/dual.png"), b"png");
        touch(&base.join("Mint-Y/48x48/apps/dual.svg"), b"svg");
        touch(
            &base.join("hicolor/index.theme"),
            b"\
[Icon Theme]
Name=Hicolor
Directories=48x48/apps,scalable/apps

[48x48/apps]
Size=48
Type=Fixed
Context=Applications

[scalable/apps]
Size=128
Type=Scalable
MinSize=1
MaxSize=256
Context=Applications
",
        );
        touch(&base.join("hicolor/48x48/apps/firefox.png"), b"hicolor");
        touch(&base.join("hicolor/48x48/apps/edit.png"), b"edit");
        touch(&base.join("hicolor/scalable/apps/text.svg"), b"<svg/>");
        touch(&pixmaps.join("legacy.xpm"), b"xpm");
        let resolver = FreedesktopIconResolver::with_search_paths(vec![base], vec![pixmaps]);
        (root, resolver)
    }

    #[test]
    fn absolute_path_and_missing_icon() {
        let (root, resolver) = fixture();
        let icon = root.path().join("custom.svg");
        touch(&icon, b"<svg/>");
        let icon_path = resolver
            .resolve_icon(icon.to_str().expect("utf8"), 48, None)
            .expect("absolute");
        assert_eq!(icon_path, icon);
        assert!(
            resolver
                .resolve_icon("/tmp/iskele-missing-icon.svg", 48, None)
                .is_none()
        );
        assert!(
            resolver
                .resolve_icon("does-not-exist", 48, Some("Mint-Y"))
                .is_none()
        );
    }

    #[test]
    fn icon_pack_picks_nearest_size_and_overrides_hicolor() {
        let (_root, resolver) = fixture();
        let large = resolver
            .resolve_icon("firefox", 48, Some("Mint-Y"))
            .expect("48");
        assert!(large.ends_with("Mint-Y/48x48/apps/firefox.png"));
        let small = resolver
            .resolve_icon("firefox", 16, Some("Mint-Y"))
            .expect("16");
        assert!(small.ends_with("Mint-Y/16x16/apps/firefox.png"));
        let midway = resolver
            .resolve_icon("firefox", 32, Some("Mint-Y"))
            .expect("32");
        assert!(midway.ends_with("Mint-Y/48x48/apps/firefox.png"));
        let fallback = resolver.resolve_icon("firefox", 48, None).expect("hicolor");
        assert!(fallback.ends_with("hicolor/48x48/apps/firefox.png"));
    }

    #[test]
    fn inherits_scalable_svg_png_preference_and_pixmaps() {
        let (_root, resolver) = fixture();
        let inherited = resolver
            .resolve_icon("edit", 48, Some("Mint-Y"))
            .expect("inherited");
        assert!(inherited.ends_with("hicolor/48x48/apps/edit.png"));
        let scalable = resolver
            .resolve_icon("text", 64, Some("hicolor"))
            .expect("svg");
        assert!(scalable.ends_with("hicolor/scalable/apps/text.svg"));
        let png = resolver
            .resolve_icon("dual", 48, Some("Mint-Y"))
            .expect("png");
        assert!(png.ends_with("dual.png"));
        let loose = resolver.resolve_icon("legacy", 48, None).expect("xpm");
        assert!(loose.ends_with("legacy.xpm"));
    }

    #[test]
    fn absolute_icon_pack_directory_is_a_theme_root() {
        let root = tempfile::tempdir().expect("tempdir");
        let theme = root.path().join("MyPack");
        touch(
            &theme.join("index.theme"),
            b"\
[Icon Theme]
Name=MyPack
Directories=48x48/apps

[48x48/apps]
Size=48
Type=Fixed
",
        );
        touch(&theme.join("48x48/apps/app.png"), b"app");
        let resolver = FreedesktopIconResolver::with_search_paths(Vec::new(), Vec::new());
        let icon_path = resolver
            .resolve_icon("app", 48, theme.to_str())
            .expect("pack");
        assert!(icon_path.ends_with("48x48/apps/app.png"));
    }
}
