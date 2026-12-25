//! Vault `.md` file naming, atomic writes, YAML frontmatter, and marker-delimited sections.

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Local};
use serde_yaml_ng::{Mapping, Value};

use crate::contracts::{AppError, AppResult, Meeting, MeetingKind};
use crate::storage::db::status_to_str;

const RAW_START: &str = "<!-- notetaker:raw:start -->";
const RAW_END: &str = "<!-- notetaker:raw:end -->";
const ENHANCED_START: &str = "<!-- notetaker:enhanced:start -->";
const ENHANCED_END: &str = "<!-- notetaker:enhanced:end -->";

const RAW_HEADING: &str = "## My Notes";
const ENHANCED_HEADING: &str = "## Enhanced Notes";

const ESCAPE_PREFIX: &str = "<!-- ";
const MARKER_SUFFIXES: [&str; 4] = [
    "notetaker:raw:start -->",
    "notetaker:raw:end -->",
    "notetaker:enhanced:start -->",
    "notetaker:enhanced:end -->",
];

const WINDOWS_RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

pub(crate) const MAX_FILE_STEM_BYTES: usize = 100;
/// Unsaved copies of one meeting's notes, before giving up.
const MAX_NOTES_COPIES: u32 = 50;

/// Parsed contents of a vault `.md` file, preserving unknown frontmatter keys and
/// any text placed outside the comment markers.
pub(crate) struct VaultDoc {
    pub frontmatter: Mapping,
    pub raw_notes: String,
    pub enhanced_notes: Option<String>,
    /// The file opened with a complete `---` block. When it did not, `frontmatter` is empty and
    /// the whole file was read as the body, so nothing was lost but nothing is known either.
    pub has_frontmatter: bool,
    body: BodyLayout,
}

enum BodyLayout {
    /// Both marker pairs were present; order is tracked so outside text stays put.
    Both {
        before: String,
        raw_first: bool,
        between: String,
        after: String,
    },
    /// Only raw markers were present.
    RawOnly { before: String, after: String },
    /// Only enhanced markers were present; raw markers had been removed.
    EnhancedOnly {
        /// Text before enhanced heading/marker (treated as raw notes).
        heading: String,
        after: String,
    },
    /// Neither marker pair was present; whole body was treated as raw notes.
    NoMarkers,
}

pub(crate) fn sanitize_filename_title(title: &str) -> String {
    let mut cleaned = String::with_capacity(title.len());
    let mut last_was_space = false;

    for ch in title.chars() {
        let forbidden =
            matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || ch.is_control();
        if forbidden {
            if !last_was_space && !cleaned.is_empty() {
                cleaned.push('-');
                last_was_space = false;
            }
        } else if ch.is_whitespace() {
            if !last_was_space && !cleaned.is_empty() {
                cleaned.push(' ');
                last_was_space = true;
            }
        } else {
            cleaned.push(ch);
            last_was_space = false;
        }
    }

    let trimmed = cleaned.trim_matches(|c: char| c.is_whitespace() || c == '.' || c == '-');
    let mut truncated = String::new();
    for ch in trimmed.chars() {
        if truncated.len() + ch.len_utf8() > MAX_FILE_STEM_BYTES {
            break;
        }
        truncated.push(ch);
    }
    let truncated = truncated
        .trim_end_matches(|c: char| c.is_whitespace() || c == '.' || c == '-')
        .to_string();

    if truncated.is_empty() {
        return "Meeting".to_string();
    }

    let upper = truncated.to_ascii_uppercase();
    let stem = upper.split('.').next().unwrap_or(&upper);
    if WINDOWS_RESERVED.contains(&stem) {
        format!("{truncated}_")
    } else {
        truncated
    }
}

/// Generates a unique `YYYY-MM-DD HHmm Title.md` path in `vault_dir` using local time,
/// atomically reserving the file with `create_new` so an existing file is never overwritten.
pub(crate) fn create_meeting_file(
    vault_dir: &Path,
    created_at_local: DateTime<Local>,
    meeting: &Meeting,
) -> AppResult<PathBuf> {
    let prefix = created_at_local.format("%Y-%m-%d %H%M").to_string();
    let safe_title = sanitize_filename_title(&meeting.title);
    let base = format!("{prefix} {safe_title}");

    let mut doc = VaultDoc {
        frontmatter: Mapping::new(),
        raw_notes: String::new(),
        enhanced_notes: None,
        has_frontmatter: true,
        body: BodyLayout::NoMarkers,
    };
    doc.sync_metadata(meeting);
    let content = doc.render()?;

    let mut attempt: u32 = 1;
    loop {
        let filename = if attempt == 1 {
            format!("{base}.md")
        } else {
            format!("{base} {attempt}.md")
        };
        let path = vault_dir.join(filename);
        // Before the file exists, so the watcher never mistakes it for another app's.
        crate::watcher::note_self_write(&path, content.as_bytes());
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                if let Err(err) = file
                    .write_all(content.as_bytes())
                    .and_then(|()| file.sync_all())
                {
                    let _ = fs::remove_file(&path);
                    return Err(AppError::Storage(format!(
                        "Could not write meeting file {}: {err}",
                        path.display()
                    )));
                }
                return Ok(path);
            }
            Err(err) if err.kind() == ErrorKind::AlreadyExists => {
                attempt = attempt.checked_add(1).ok_or_else(|| {
                    AppError::Storage(format!(
                        "Could not find a free filename for {base}.md in {}",
                        vault_dir.display()
                    ))
                })?;
            }
            Err(err) => {
                return Err(AppError::Storage(format!(
                    "Could not create meeting file {}: {err}",
                    path.display()
                )));
            }
        }
    }
}

pub(crate) fn read_doc(path: &Path) -> AppResult<VaultDoc> {
    let raw = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Err(AppError::NotFound(format!(
                "Meeting file is missing: {}",
                path.display()
            )));
        }
        Err(err) => {
            return Err(AppError::Storage(format!(
                "Could not read meeting file {}: {err}",
                path.display()
            )));
        }
    };
    parse_doc(&raw, path)
}

/// Updates only the known frontmatter keys, leaving the body byte-for-byte intact.
/// Keeps the file's own title: one that differs from the row was edited in another app, and the
/// watcher takes it in. Only `rename_in_file` changes it.
pub(crate) fn sync_frontmatter_file(path: &Path, meeting: &Meeting) -> AppResult<()> {
    edit_frontmatter(path, |frontmatter| {
        apply_metadata_keeping_title(frontmatter, meeting)
    })
}

/// As `sync_frontmatter_file`, and writes the row's title: the user renamed the meeting here.
pub(crate) fn rename_in_file(path: &Path, meeting: &Meeting) -> AppResult<()> {
    edit_frontmatter(path, |frontmatter| apply_metadata(frontmatter, meeting))
}

/// Records who took part: `attendees` as a list, `speakers` as label to name. A key is
/// removed when it has nothing to say.
pub(crate) fn sync_people_file(
    path: &Path,
    speakers: &[(String, String)],
    attendees: &[String],
) -> AppResult<()> {
    edit_frontmatter(path, |frontmatter| {
        let mut named = Mapping::new();
        for (label, name) in speakers {
            set_key(&mut named, label, Value::String(name.clone()));
        }
        let invited = attendees.iter().cloned().map(Value::String).collect();
        for (key, value, empty) in [
            ("attendees", Value::Sequence(invited), attendees.is_empty()),
            ("speakers", Value::Mapping(named), speakers.is_empty()),
        ] {
            if empty {
                frontmatter.shift_remove(Value::String(key.into()));
            } else {
                set_key(frontmatter, key, value);
            }
        }
    })
}

/// Not recorded as our own write. The body goes back as it was read, which may hold an outside
/// edit the index does not have yet, so the watcher has to compare the file with the index. When
/// only metadata changed it finds nothing to report.
fn edit_frontmatter(path: &Path, edit: impl FnOnce(&mut Mapping)) -> AppResult<()> {
    let raw = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Err(AppError::NotFound(format!(
                "Meeting file is missing: {}",
                path.display()
            )));
        }
        Err(err) => {
            return Err(AppError::Storage(format!(
                "Could not read meeting file {}: {err}",
                path.display()
            )));
        }
    };
    let normalized = raw.replace("\r\n", "\n");
    let (mut frontmatter, body_part, _) = split_frontmatter(&normalized, path)?;
    edit(&mut frontmatter);
    let rendered = format!("{}{}", render_frontmatter(&frontmatter)?, body_part);
    write_atomic(path, rendered.as_bytes(), false)
}

/// Writes `text` to a new file beside a meeting's file and returns its name. Never replaces a file.
/// It holds no meeting id, so the watcher leaves it alone, whatever the user does with it.
pub(crate) fn write_notes_copy(meeting_file: &Path, text: &str) -> AppResult<String> {
    let folder = meeting_file
        .parent()
        .ok_or_else(|| AppError::Storage("The meeting's file has no folder.".into()))?;
    let stem = meeting_file
        .file_stem()
        .map_or("Meeting".into(), |stem| stem.to_string_lossy());

    for attempt in 1..=MAX_NOTES_COPIES {
        let name = if attempt == 1 {
            format!("{stem} (unsaved notes).md")
        } else {
            format!("{stem} (unsaved notes {attempt}).md")
        };
        let path = folder.join(&name);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                if let Err(err) = file
                    .write_all(text.as_bytes())
                    .and_then(|()| file.sync_all())
                {
                    let _ = fs::remove_file(&path);
                    return Err(AppError::Storage(format!("Could not write {name}: {err}")));
                }
                return Ok(name);
            }
            Err(err) if err.kind() == ErrorKind::AlreadyExists => {}
            Err(err) => {
                return Err(AppError::Storage(format!("Could not write {name}: {err}")));
            }
        }
    }
    Err(AppError::Storage(format!(
        "There are already {MAX_NOTES_COPIES} copies of these notes."
    )))
}

/// Writes a document whose notes the caller also puts in the index, so the watcher can skip it,
/// unless the file holds a title the row does not have yet.
pub(crate) fn write_doc(path: &Path, doc: &VaultDoc, meeting: &Meeting) -> AppResult<()> {
    let rendered = doc.render()?;
    let indexed = file_title(&doc.frontmatter).is_none_or(|title| title == meeting.title);
    write_atomic(path, rendered.as_bytes(), indexed)
}

/// `ours`: everything in `bytes` is, or is about to be, in the index. The watcher then skips it.
fn write_atomic(path: &Path, bytes: &[u8], ours: bool) -> AppResult<()> {
    let parent = path.parent().ok_or_else(|| {
        AppError::Storage(format!(
            "Meeting file has no parent folder: {}",
            path.display()
        ))
    })?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("meeting.md");

    let tmp_name = format!(".{file_name}.{}.tmp", uuid::Uuid::new_v4());
    let tmp_path = parent.join(tmp_name);

    let write_res = (|| -> std::io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(AppError::Storage(format!(
            "Could not write temporary file for {}: {err}",
            path.display()
        )));
    }

    // Before the rename makes it visible, so the watcher never mistakes it for another app's.
    if ours {
        crate::watcher::note_self_write(path, bytes);
    }
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(AppError::Storage(format!(
            "Could not replace meeting file {}: {err}",
            path.display()
        )));
    }

    Ok(())
}

impl VaultDoc {
    /// Both raw-note markers were found. Every file this app writes has them, so a file without
    /// them was rewritten by something else and its sections cannot be trusted.
    pub(crate) fn has_raw_markers(&self) -> bool {
        matches!(
            self.body,
            BodyLayout::Both { .. } | BodyLayout::RawOnly { .. }
        )
    }

    /// Both enhanced-note markers were found.
    pub(crate) fn has_enhanced_markers(&self) -> bool {
        matches!(
            self.body,
            BodyLayout::Both { .. } | BodyLayout::EnhancedOnly { .. }
        )
    }

    /// A text value from the frontmatter, such as `id` or `title`.
    pub(crate) fn frontmatter_str(&self, key: &str) -> Option<&str> {
        self.frontmatter
            .get(Value::String(key.to_owned()))
            .and_then(Value::as_str)
    }

    pub(crate) fn sync_metadata(&mut self, meeting: &Meeting) {
        apply_metadata_keeping_title(&mut self.frontmatter, meeting);
    }

    pub(crate) fn set_raw_notes(&mut self, raw_notes: &str) {
        self.raw_notes = raw_notes.to_string();
    }

    pub(crate) fn set_enhanced_notes(&mut self, enhanced_notes: &str) {
        self.enhanced_notes = Some(enhanced_notes.to_string());
    }

    pub(crate) fn render(&self) -> AppResult<String> {
        let fm = render_frontmatter(&self.frontmatter)?;
        let raw_block = wrap_section(RAW_START, RAW_END, &self.raw_notes);
        let enhanced_block = self
            .enhanced_notes
            .as_deref()
            .map(|text| wrap_section(ENHANCED_START, ENHANCED_END, text));

        let body = match (&self.body, enhanced_block) {
            (
                BodyLayout::Both {
                    before,
                    raw_first,
                    between,
                    after,
                },
                Some(enh),
            ) => {
                if *raw_first {
                    format!("{before}{raw_block}{between}{enh}{after}")
                } else {
                    format!("{before}{enh}{between}{raw_block}{after}")
                }
            }
            (
                BodyLayout::Both {
                    before,
                    between,
                    after,
                    ..
                },
                None,
            ) => format!("{before}{raw_block}{between}{after}"),
            (BodyLayout::RawOnly { before, after }, None) => {
                format!("{before}{raw_block}{after}")
            }
            (BodyLayout::RawOnly { before, after }, Some(enh)) => {
                // Insert the new Enhanced section right after raw notes so any footer
                // text the user wrote in `after` stays at the end.
                if after.trim().is_empty() {
                    format!("{before}{raw_block}\n\n{ENHANCED_HEADING}\n\n{enh}\n")
                } else {
                    let trailing_sep = if after.starts_with('\n') { "" } else { "\n" };
                    format!(
                        "{before}{raw_block}\n\n{ENHANCED_HEADING}\n\n{enh}{trailing_sep}{after}"
                    )
                }
            }
            (BodyLayout::EnhancedOnly { heading, after }, Some(enh)) => {
                let sep = if heading.is_empty() { "\n\n" } else { "" };
                format!("\n{RAW_HEADING}\n\n{raw_block}\n\n{heading}{sep}{enh}{after}")
            }
            (BodyLayout::EnhancedOnly { after, .. }, None) => {
                format!("\n{RAW_HEADING}\n\n{raw_block}{after}")
            }
            (BodyLayout::NoMarkers, None) => format!("\n{RAW_HEADING}\n\n{raw_block}\n"),
            (BodyLayout::NoMarkers, Some(enh)) => {
                format!("\n{RAW_HEADING}\n\n{raw_block}\n\n{ENHANCED_HEADING}\n\n{enh}\n")
            }
        };

        Ok(format!("{fm}{body}"))
    }
}

/// The title written in the file, when it has one.
fn file_title(frontmatter: &Mapping) -> Option<&str> {
    frontmatter
        .get(Value::String("title".into()))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|title| !title.is_empty())
}

fn apply_metadata_keeping_title(frontmatter: &mut Mapping, meeting: &Meeting) {
    let title = file_title(frontmatter).map(str::to_owned);
    apply_metadata(frontmatter, meeting);
    if let Some(title) = title {
        set_key(frontmatter, "title", Value::String(title));
    }
}

fn apply_metadata(frontmatter: &mut Mapping, meeting: &Meeting) {
    set_key(frontmatter, "id", Value::String(meeting.id.clone()));
    set_key(frontmatter, "title", Value::String(meeting.title.clone()));
    set_key(
        frontmatter,
        "created_at",
        Value::String(meeting.created_at.clone()),
    );
    set_key(
        frontmatter,
        "duration_sec",
        Value::Number(serde_yaml_ng::Number::from(u64::from(meeting.duration_sec))),
    );
    match &meeting.audio_path {
        Some(path) => set_key(frontmatter, "audio_path", Value::String(path.clone())),
        None => {
            frontmatter.shift_remove(Value::String("audio_path".into()));
        }
    }
    match &meeting.audio_expires_at {
        Some(expires) => set_key(
            frontmatter,
            "audio_expires_at",
            Value::String(expires.clone()),
        ),
        None => {
            frontmatter.shift_remove(Value::String("audio_expires_at".into()));
        }
    }
    set_key(
        frontmatter,
        "status",
        Value::String(status_to_str(meeting.status).to_string()),
    );
    // Full meetings carry no `kind` key, keeping their files byte-for-byte compatible.
    if meeting.kind == MeetingKind::VoiceMemo {
        set_key(frontmatter, "kind", Value::String("voice_memo".into()));
    }
}

fn set_key(map: &mut Mapping, key: &str, value: Value) {
    map.insert(Value::String(key.to_string()), value);
}

fn render_frontmatter(frontmatter: &Mapping) -> AppResult<String> {
    let yaml = serde_yaml_ng::to_string(frontmatter)
        .map_err(|e| AppError::Storage(format!("Could not serialize frontmatter: {e}")))?;
    let yaml = yaml.strip_prefix("---\n").unwrap_or(&yaml);
    if yaml.ends_with('\n') {
        Ok(format!("---\n{yaml}---\n"))
    } else {
        Ok(format!("---\n{yaml}\n---\n"))
    }
}

fn parse_doc(raw: &str, path: &Path) -> AppResult<VaultDoc> {
    let normalized = raw.replace("\r\n", "\n");
    let (frontmatter, body, has_frontmatter) = split_frontmatter(&normalized, path)?;

    let raw_span = find_section(body, RAW_START, RAW_END);
    let enh_span = find_section(body, ENHANCED_START, ENHANCED_END);

    match (raw_span, enh_span) {
        (Some((rs, re, r_inner)), Some((es, ee, e_inner))) => {
            if re <= es {
                Ok(VaultDoc {
                    frontmatter,
                    has_frontmatter,
                    raw_notes: unescape_markers(r_inner),
                    enhanced_notes: Some(unescape_markers(e_inner)),
                    body: BodyLayout::Both {
                        before: body[..rs].to_string(),
                        raw_first: true,
                        between: body[re..es].to_string(),
                        after: body[ee..].to_string(),
                    },
                })
            } else if ee <= rs {
                Ok(VaultDoc {
                    frontmatter,
                    has_frontmatter,
                    raw_notes: unescape_markers(r_inner),
                    enhanced_notes: Some(unescape_markers(e_inner)),
                    body: BodyLayout::Both {
                        before: body[..es].to_string(),
                        raw_first: false,
                        between: body[ee..rs].to_string(),
                        after: body[re..].to_string(),
                    },
                })
            } else {
                // Overlapping markers are treated as markerless so no text is dropped.
                Ok(VaultDoc {
                    frontmatter,
                    has_frontmatter,
                    raw_notes: strip_single_body_framing(body),
                    enhanced_notes: None,
                    body: BodyLayout::NoMarkers,
                })
            }
        }
        (Some((rs, re, r_inner)), None) => Ok(VaultDoc {
            frontmatter,
            has_frontmatter,
            raw_notes: unescape_markers(r_inner),
            enhanced_notes: None,
            body: BodyLayout::RawOnly {
                before: body[..rs].to_string(),
                after: body[re..].to_string(),
            },
        }),
        (None, Some((es, ee, e_inner))) => {
            let before = &body[..es];
            let (raw_part, heading) = split_trailing_enhanced_heading(before);
            Ok(VaultDoc {
                frontmatter,
                has_frontmatter,
                raw_notes: strip_single_body_framing(raw_part),
                enhanced_notes: Some(unescape_markers(e_inner)),
                body: BodyLayout::EnhancedOnly {
                    heading: heading.to_string(),
                    after: body[ee..].to_string(),
                },
            })
        }
        (None, None) => Ok(VaultDoc {
            frontmatter,
            has_frontmatter,
            raw_notes: strip_single_body_framing(body),
            enhanced_notes: None,
            body: BodyLayout::NoMarkers,
        }),
    }
}

/// Splits a YAML frontmatter block (`---\n...\n---\n`) from the Markdown body. The flag says
/// whether a complete block was there.
fn split_frontmatter<'a>(text: &'a str, path: &Path) -> AppResult<(Mapping, &'a str, bool)> {
    let Some(after_open) = text.strip_prefix("---\n") else {
        return Ok((Mapping::new(), text, false));
    };

    // Handle an empty frontmatter block: "---\n---\n..."
    if let Some(rest) = after_open.strip_prefix("---\n") {
        return Ok((Mapping::new(), rest, true));
    }
    if after_open == "---" {
        return Ok((Mapping::new(), "", true));
    }

    let mut offset = 0usize;
    for line in after_open.split_inclusive('\n') {
        let stripped = line.strip_suffix('\n').unwrap_or(line);
        if stripped == "---" {
            let yaml_slice = &after_open[..offset];
            let body_slice = &after_open[offset + line.len()..];
            let mapping: Mapping = serde_yaml_ng::from_str(yaml_slice).map_err(|e| {
                AppError::Storage(format!(
                    "Could not parse frontmatter in {}: {e}",
                    path.display()
                ))
            })?;
            return Ok((mapping, body_slice, true));
        }
        offset += line.len();
    }

    // No closing `---` found; treat whole document as body so nothing is lost.
    Ok((Mapping::new(), text, false))
}

fn find_section<'a>(
    body: &'a str,
    start_marker: &str,
    end_marker: &str,
) -> Option<(usize, usize, &'a str)> {
    let start = body.find(start_marker)?;
    let content_start = start + start_marker.len();
    let after_start = &body[content_start..];
    let after_start_lf = after_start.strip_prefix('\n').unwrap_or(after_start);
    let end_rel = after_start_lf.find(end_marker)?;
    let inner_raw = &after_start_lf[..end_rel];
    let inner = if end_rel == 0 {
        ""
    } else {
        inner_raw.strip_suffix('\n').unwrap_or(inner_raw)
    };
    let end_marker_start = content_start + (after_start.len() - after_start_lf.len()) + end_rel;
    let end = end_marker_start + end_marker.len();
    Some((start, end, inner))
}

fn split_trailing_enhanced_heading(before: &str) -> (&str, &str) {
    let marker = format!("{ENHANCED_HEADING}\n\n");
    if let Some(pos) = before.rfind(&marker)
        && pos + marker.len() == before.len()
    {
        return (&before[..pos], &before[pos..]);
    }
    let marker_single = format!("{ENHANCED_HEADING}\n");
    if let Some(pos) = before.rfind(&marker_single)
        && pos + marker_single.len() == before.len()
    {
        return (&before[..pos], &before[pos..]);
    }
    (before, "")
}

fn strip_single_body_framing(body: &str) -> String {
    let body = body.strip_prefix('\n').unwrap_or(body);
    let body = body.strip_suffix('\n').unwrap_or(body);
    body.to_string()
}

fn wrap_section(start_marker: &str, end_marker: &str, text: &str) -> String {
    let escaped = escape_markers(&text.replace("\r\n", "\n"));
    if escaped.is_empty() {
        format!("{start_marker}\n{end_marker}")
    } else {
        format!("{start_marker}\n{escaped}\n{end_marker}")
    }
}

/// Reversible escape so literal marker strings inside note text never terminate a section.
/// Inserts one `\` after `<!-- ` whenever zero or more backslashes precede a known marker.
fn escape_markers(text: &str) -> String {
    if !text.contains(ESCAPE_PREFIX) {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find(ESCAPE_PREFIX) {
        let prefix_end = pos + ESCAPE_PREFIX.len();
        out.push_str(&rest[..prefix_end]);
        let after = &rest[prefix_end..];
        let bs_count = after.bytes().take_while(|&b| b == b'\\').count();
        let tail = &after[bs_count..];
        if MARKER_SUFFIXES
            .iter()
            .any(|suffix| tail.starts_with(suffix))
        {
            out.push('\\');
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

/// Inverse of [`escape_markers`]: removes one `\` after `<!-- ` before a known marker.
fn unescape_markers(text: &str) -> String {
    if !text.contains(ESCAPE_PREFIX) {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find(ESCAPE_PREFIX) {
        let prefix_end = pos + ESCAPE_PREFIX.len();
        out.push_str(&rest[..prefix_end]);
        let after = &rest[prefix_end..];
        let bs_count = after.bytes().take_while(|&b| b == b'\\').count();
        if bs_count >= 1 {
            let tail = &after[bs_count..];
            if MARKER_SUFFIXES
                .iter()
                .any(|suffix| tail.starts_with(suffix))
            {
                rest = &after[1..];
                continue;
            }
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::{AudioLayout, MeetingStatus};

    fn meeting_with_kind(kind: MeetingKind) -> Meeting {
        Meeting {
            id: "memo-1".into(),
            title: "Voice Memo 2026-12-25 09:00".into(),
            created_at: "2026-12-25T09:00:00Z".into(),
            duration_sec: 0,
            audio_path: None,
            audio_expires_at: None,
            status: MeetingStatus::Recording,
            vault_path: String::new(),
            local_only: false,
            space: String::new(),
            audio_layout: AudioLayout::Mixed,
            kind,
        }
    }

    fn rendered_frontmatter(meeting: &Meeting) -> String {
        let mut doc = VaultDoc {
            frontmatter: Mapping::new(),
            raw_notes: String::new(),
            enhanced_notes: None,
            has_frontmatter: true,
            body: BodyLayout::NoMarkers,
        };
        doc.sync_metadata(meeting);
        doc.render().unwrap()
    }

    #[test]
    fn frontmatter_kind_marks_voice_memos_only() {
        let memo = rendered_frontmatter(&meeting_with_kind(MeetingKind::VoiceMemo));
        assert!(memo.contains("\nkind: voice_memo\n"), "{memo}");

        let meeting = rendered_frontmatter(&meeting_with_kind(MeetingKind::Meeting));
        assert!(
            !meeting.lines().any(|line| line.starts_with("kind:")),
            "{meeting}"
        );
    }
}
