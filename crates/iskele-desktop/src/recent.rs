//! `recently-used.xbel` parser for Jump List recent files.

use std::fs;
use std::path::{Path, PathBuf};

use iskele_core::{DesktopApp, RecentFile};
use quick_xml::events::Event;
use quick_xml::reader::Reader;

use crate::matcher::{exec_basename, exec_has_basename};

/// Recent files from `path`, newest first, truncated to `limit`.
///
/// A missing or unreadable XBEL file yields an empty list. HTTP(S) bookmarks are skipped.
pub fn recent_files(path: &Path, limit: usize) -> Vec<RecentFile> {
    if limit == 0 {
        return Vec::new();
    }
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut files: Vec<RecentFile> = parse_xbel(&text)
        .into_iter()
        .filter(|bookmark| is_file_bookmark(&bookmark.href))
        .map(bookmark_to_recent)
        .collect();
    files.sort_by(|left, right| {
        right
            .modified_epoch
            .cmp(&left.modified_epoch)
            .then_with(|| left.uri.cmp(&right.uri))
    });
    files.truncate(limit);
    files
}

/// Recent files from `path` that belong to `app`, newest first, truncated to `limit`.
///
/// A missing or unreadable XBEL file yields an empty list. Bookmarks are kept when an
/// application `name` matches the desktop id, application name, or `StartupWMClass`, or
/// when the recorded `exec` launches the same binary as the desktop entry.
pub(crate) fn recent_files_for_app(path: &Path, app: &DesktopApp, limit: usize) -> Vec<RecentFile> {
    if limit == 0 {
        return Vec::new();
    }
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut files: Vec<RecentFile> = parse_xbel(&text)
        .into_iter()
        .filter(|bookmark| bookmark_matches(app, bookmark))
        .map(bookmark_to_recent)
        .collect();
    files.sort_by(|left, right| {
        right
            .modified_epoch
            .cmp(&left.modified_epoch)
            .then_with(|| left.uri.cmp(&right.uri))
    });
    files.truncate(limit);
    files
}

struct Bookmark {
    href: String,
    modified: Option<String>,
    mime: String,
    apps: Vec<BookmarkApp>,
}

struct BookmarkApp {
    name: String,
    exec: String,
    timestamp: Option<i64>,
}

fn parse_xbel(text: &str) -> Vec<Bookmark> {
    let mut reader = Reader::from_str(text);
    let mut bookmarks = Vec::new();
    let mut current: Option<Bookmark> = None;
    loop {
        match reader.read_event() {
            Ok(Event::Start(element)) => {
                on_tag(&element, false, &mut current, &mut bookmarks);
            }
            Ok(Event::Empty(element)) => {
                on_tag(&element, true, &mut current, &mut bookmarks);
            }
            Ok(Event::End(element)) => {
                if local_name(element.name().as_ref()) == "bookmark" {
                    if let Some(bookmark) = current.take() {
                        bookmarks.push(bookmark);
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    if let Some(bookmark) = current.take() {
        bookmarks.push(bookmark);
    }
    bookmarks
}

fn on_tag(
    element: &quick_xml::events::BytesStart<'_>,
    empty: bool,
    current: &mut Option<Bookmark>,
    bookmarks: &mut Vec<Bookmark>,
) {
    let name = local_name(element.name().as_ref());
    let attrs = owned_attrs(element);
    match name.as_str() {
        "bookmark" => {
            if let Some(previous) = current.take() {
                bookmarks.push(previous);
            }
            let href = attr(&attrs, "href").unwrap_or_default();
            let modified = attr(&attrs, "modified");
            let bookmark = Bookmark {
                href,
                modified,
                mime: String::new(),
                apps: Vec::new(),
            };
            if empty {
                if is_file_bookmark(&bookmark.href) {
                    bookmarks.push(bookmark);
                }
            } else {
                *current = Some(bookmark);
            }
        }
        "mime-type" => {
            if let Some(bookmark) = current.as_mut() {
                if let Some(mime) = attr(&attrs, "type") {
                    bookmark.mime = mime;
                }
            }
        }
        "application" => {
            if let Some(bookmark) = current.as_mut() {
                bookmark.apps.push(BookmarkApp {
                    name: attr(&attrs, "name").unwrap_or_default(),
                    exec: attr(&attrs, "exec").unwrap_or_default(),
                    timestamp: attr(&attrs, "timestamp").and_then(|value| value.parse().ok()),
                });
            }
        }
        _ => {}
    }
}

fn owned_attrs(element: &quick_xml::events::BytesStart<'_>) -> Vec<(String, String)> {
    let decoder = element.decoder();
    element
        .attributes()
        .filter_map(Result::ok)
        .filter_map(|attr| {
            let key = local_name(attr.key.as_ref());
            let value = attr.decode_and_unescape_value(decoder).ok()?.into_owned();
            Some((key, value))
        })
        .collect()
}

fn local_name(name: &[u8]) -> String {
    let local = name.rsplit(|byte| *byte == b':').next().unwrap_or(name);
    String::from_utf8_lossy(local).into_owned()
}

fn attr(attrs: &[(String, String)], key: &str) -> Option<String> {
    attrs
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.clone())
}

fn is_file_bookmark(href: &str) -> bool {
    href.starts_with("file:")
}

fn bookmark_matches(app: &DesktopApp, bookmark: &Bookmark) -> bool {
    if !is_file_bookmark(&bookmark.href) {
        return false;
    }
    bookmark
        .apps
        .iter()
        .any(|entry| references_app(app, &entry.name, &entry.exec))
}

fn references_app(app: &DesktopApp, name: &str, exec: &str) -> bool {
    if !name.is_empty() && name_matches(app, name) {
        return true;
    }
    if exec.is_empty() {
        return false;
    }
    exec_basename(&app.exec).is_some_and(|bin| exec_has_basename(exec, &bin))
}

fn name_matches(app: &DesktopApp, name: &str) -> bool {
    let stem = app
        .desktop_id
        .strip_suffix(".desktop")
        .unwrap_or(&app.desktop_id);
    let mut matched = app.name.eq_ignore_ascii_case(name)
        || app.desktop_id.eq_ignore_ascii_case(name)
        || stem.eq_ignore_ascii_case(name);
    if let Some(startup) = app.startup_wm_class.as_deref() {
        matched = matched || startup.eq_ignore_ascii_case(name);
    }
    if let Some(bin) = exec_basename(&app.exec) {
        matched = matched || bin.eq_ignore_ascii_case(name);
    }
    matched
}

fn bookmark_to_recent(bookmark: Bookmark) -> RecentFile {
    let path = file_uri_to_path(&bookmark.href).unwrap_or_else(|| PathBuf::from(&bookmark.href));
    let display_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| bookmark.href.clone());
    let modified_epoch = bookmark_epoch(bookmark.modified.as_deref(), &bookmark.apps);
    let app_names = bookmark
        .apps
        .iter()
        .map(|entry| entry.name.clone())
        .filter(|name| !name.is_empty())
        .collect();
    RecentFile {
        uri: bookmark.href,
        path,
        display_name,
        mime_type: bookmark.mime,
        modified_epoch,
        app_names,
    }
}

fn bookmark_epoch(modified: Option<&str>, apps: &[BookmarkApp]) -> i64 {
    if let Some(epoch) = modified.and_then(parse_epoch) {
        return epoch;
    }
    apps.iter()
        .filter_map(|entry| entry.timestamp)
        .max()
        .unwrap_or(0)
}

fn parse_epoch(value: &str) -> Option<i64> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    if let Ok(parsed) = chrono::DateTime::parse_from_rfc3339(value) {
        return Some(parsed.timestamp());
    }
    if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S%.f") {
        return Some(naive.and_utc().timestamp());
    }
    chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S")
        .ok()
        .map(|naive| naive.and_utc().timestamp())
}

fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file:")?;
    let path = if let Some(after) = rest.strip_prefix("//") {
        if let Some(stripped) = after.strip_prefix("localhost") {
            stripped
        } else if after.starts_with('/') {
            after
        } else {
            after.find('/').map_or(after, |index| &after[index..])
        }
    } else {
        rest
    };
    let decoded = percent_decode(path);
    if decoded.is_empty() {
        None
    } else {
        Some(PathBuf::from(decoded))
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let Some(decoded) = hex_byte(bytes[index + 1], bytes[index + 2]) {
                out.push(decoded);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_byte(hi: u8, lo: u8) -> Option<u8> {
    Some((hex_val(hi)? << 4) | hex_val(lo)?)
}

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::*;

    fn firefox() -> DesktopApp {
        DesktopApp {
            desktop_id: "firefox.desktop".to_owned(),
            name: "Firefox".to_owned(),
            generic_name: None,
            comment: None,
            exec: "firefox %u".to_owned(),
            icon: None,
            startup_wm_class: Some("Firefox".to_owned()),
            categories: Vec::new(),
            actions: Vec::new(),
            terminal: false,
            no_display: false,
            path: PathBuf::from("firefox.desktop"),
        }
    }

    const XBEL: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<xbel version="1.0"
      xmlns:bookmark="http://www.freedesktop.org/standards/desktop-bookmarks"
      xmlns:mime="http://www.freedesktop.org/standards/shared-mime-info">
  <bookmark href="file:///tmp/My%20Notes.txt" added="2024-01-01T00:00:00Z" modified="2024-06-01T12:00:00Z">
    <info>
      <metadata owner="http://freedesktop.org">
        <mime:mime-type type="text/plain"/>
        <bookmark:applications>
          <bookmark:application name="Firefox" exec="&apos;firefox %u&apos;" count="2" timestamp="1717243200"/>
        </bookmark:applications>
      </metadata>
    </info>
  </bookmark>
  <bookmark href="file:///tmp/older.txt" modified="2024-01-01T00:00:00Z">
    <info>
      <metadata>
        <mime:mime-type type="text/plain"/>
        <bookmark:application name="firefox.desktop" exec="firefox %u"/>
      </metadata>
    </info>
  </bookmark>
  <bookmark href="file://localhost/tmp/evince.pdf" modified="2024-07-01T00:00:00Z">
    <info>
      <metadata>
        <mime:mime-type type="application/pdf"/>
        <bookmark:application name="org.gnome.Evince" exec="evince %u"/>
      </metadata>
    </info>
  </bookmark>
  <bookmark href="https://example.com" modified="2024-08-01T00:00:00Z">
    <info>
      <metadata>
        <bookmark:application name="Firefox" exec="firefox %u"/>
      </metadata>
    </info>
  </bookmark>
  <bookmark href="file:///tmp/from-stamp.txt">
    <info>
      <metadata>
        <bookmark:application name="firefox" exec="firefox" timestamp="1700000000"/>
      </metadata>
    </info>
  </bookmark>
</xbel>
"#;

    #[test]
    fn filters_sorts_and_decodes_recent_files() {
        let root = tempfile::tempdir().expect("tempdir");
        let path = root.path().join("recently-used.xbel");
        fs::write(&path, XBEL).expect("xbel");
        let files = recent_files_for_app(&path, &firefox(), 10);
        assert_eq!(files.len(), 3);
        assert_eq!(files[0].display_name, "My Notes.txt");
        assert_eq!(files[0].path, PathBuf::from("/tmp/My Notes.txt"));
        assert_eq!(files[0].mime_type, "text/plain");
        assert_eq!(
            files[0].modified_epoch,
            chrono::DateTime::parse_from_rfc3339("2024-06-01T12:00:00Z")
                .expect("time")
                .timestamp()
        );
        assert_eq!(files[0].app_names, vec!["Firefox".to_owned()]);
        assert_eq!(files[1].display_name, "older.txt");
        assert_eq!(files[2].display_name, "from-stamp.txt");
        assert_eq!(files[2].modified_epoch, 1_700_000_000);

        let limited = recent_files_for_app(&path, &firefox(), 1);
        assert_eq!(limited.len(), 1);
        assert_eq!(limited[0].display_name, "My Notes.txt");
        assert_eq!(recent_files_for_app(&path, &firefox(), 0).len(), 0);

        let all = recent_files(&path, 10);
        assert_eq!(all.len(), 4);
        assert_eq!(all[0].display_name, "evince.pdf");
        assert!(all.iter().all(|file| file.uri.starts_with("file:")));
    }

    #[test]
    fn missing_file_is_empty() {
        let files = recent_files_for_app(
            Path::new("/tmp/iskele-missing-recently-used.xbel"),
            &firefox(),
            5,
        );
        assert_eq!(files.len(), 0);
    }
}
