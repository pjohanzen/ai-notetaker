//! Redaction of home paths, account identity and host names for diagnostics.
//!
//! Diagnostics never expose a raw home directory, the account's name or the Mac's host name.
//! Paths go through [`redact_home_path`] using the variants from [`collect_home_variants`];
//! free-form text and audio-device names go through [`RedactionContext`] so every occurrence is
//! replaced with `~`, `<user>` or `<host>`.

use std::path::PathBuf;

/// Every spelling of the current user's home directory that diagnostics should redact,
/// longest first so a shorter prefix can never collide with a longer one.
pub fn collect_home_variants() -> Vec<String> {
    home_variants_for(std::env::var_os("HOME").as_deref())
}

/// As [`collect_home_variants`], from an explicit `HOME` value so tests can cover a trailing
/// slash and a symlink without changing the process environment.
pub fn home_variants_for(home: Option<&std::ffi::OsStr>) -> Vec<String> {
    let mut variants: Vec<String> = Vec::new();
    if let Some(home) = home.filter(|home| !home.is_empty()) {
        let raw = home.to_string_lossy().into_owned();
        push_home_variant(&mut variants, &raw);
        let trimmed = raw.trim_end_matches('/');
        push_home_variant(&mut variants, trimmed);
        if !trimmed.is_empty()
            && let Ok(canonical) = std::fs::canonicalize(trimmed)
            && let Some(canonical) = canonical.to_str()
        {
            push_home_variant(&mut variants, canonical);
            push_home_variant(&mut variants, canonical.trim_end_matches('/'));
        }
    }
    variants.sort_by(|left, right| right.len().cmp(&left.len()).then_with(|| left.cmp(right)));
    variants.dedup();
    variants
}

fn push_home_variant(variants: &mut Vec<String>, variant: &str) {
    let trimmed = variant.trim_end_matches('/');
    if !trimmed.is_empty() {
        variants.push(trimmed.to_owned());
    }
    if trimmed.is_empty() || !trimmed.starts_with('/') {
        return;
    }
    // macOS paths can be written through /private (for /tmp, /var and /etc, and for the
    // /private spelling of a home). Add the counterpart so either spelling redacts cleanly.
    if let Some(stripped) = trimmed.strip_prefix("/private/")
        && !stripped.is_empty()
    {
        variants.push(format!("/{stripped}"));
    } else if !trimmed.starts_with("/private/") {
        variants.push(format!("/private{trimmed}"));
    }
}

/// Replaces any occurrence of a home-directory prefix in `path` with `~`.
///
/// Matching stops at a path boundary, so a home of `/Users/alice` never rewrites the similar
/// sibling `/Users/alice2`. Variants may arrive in any order and with trailing slashes; they
/// are normalized and applied longest first.
pub fn redact_home_path(path: &str, home_variants: &[String]) -> String {
    if path.is_empty() {
        return String::new();
    }
    let mut result = path.to_owned();
    for variant in normalized_home_variants(home_variants) {
        result = replace_home_variant(&result, &variant);
    }
    result
}

/// Defensively removes the current user's home directory from any diagnostic text.
pub fn scrub_home_text(text: &str) -> String {
    redact_home_path(text, &collect_home_variants())
}

/// As [`scrub_home_text`], with home variants already collected by the caller.
pub fn scrub_home_text_with_variants(text: &str, home_variants: &[String]) -> String {
    redact_home_path(text, home_variants)
}

fn normalized_home_variants(home_variants: &[String]) -> Vec<String> {
    let mut variants: Vec<String> = Vec::new();
    for variant in home_variants {
        let base = variant.trim_end_matches('/');
        if base.is_empty() || base == "/" {
            continue;
        }
        push_candidate(&mut variants, base.to_owned());
        if base.starts_with('/') {
            if let Some(stripped) = base.strip_prefix("/private/") {
                push_candidate(&mut variants, format!("/{stripped}"));
            } else if !base.starts_with("/private/") {
                push_candidate(&mut variants, format!("/private{base}"));
            }
        }
        // A home path can also appear percent-encoded in a file URL or an error message.
        if let Some(encoded) = percent_encode(base, true) {
            push_candidate(&mut variants, encoded);
        }
        if let Some(encoded) = percent_encode(base, false) {
            push_candidate(&mut variants, encoded);
        }
    }
    variants.sort_by(|left, right| right.len().cmp(&left.len()).then_with(|| left.cmp(right)));
    variants.dedup();
    variants
}

fn push_candidate(variants: &mut Vec<String>, candidate: String) {
    if !variants.contains(&candidate) {
        variants.push(candidate);
    }
}

/// Percent-encodes everything except RFC 3986 unreserved bytes, keeping `/` when asked.
/// Returns `None` when the input needs no encoding.
fn percent_encode(input: &str, keep_slashes: bool) -> Option<String> {
    let mut encoded = String::with_capacity(input.len());
    let mut changed = false;
    for byte in input.bytes() {
        let unreserved = byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~');
        if unreserved || (keep_slashes && byte == b'/') {
            encoded.push(char::from(byte));
        } else {
            changed = true;
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    changed.then_some(encoded)
}

fn replace_home_variant(input: &str, variant: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(position) = find_ignore_ascii_case(rest, variant) {
        let end = position + variant.len();
        let boundary_ok = rest[end..]
            .chars()
            .next()
            .is_none_or(|next| !(next.is_alphanumeric() || matches!(next, '_' | '-' | '.')));
        output.push_str(&rest[..position]);
        if boundary_ok {
            output.push('~');
        } else {
            output.push_str(&rest[position..end]);
        }
        rest = &rest[end..];
    }
    output.push_str(rest);
    output
}

/// The current account's identifying strings that must never leave the Mac in diagnostics.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UserIdentity {
    pub host_name: Option<String>,
    pub short_name: Option<String>,
    pub full_name: Option<String>,
    pub first_name: Option<String>,
}

impl UserIdentity {
    /// Builds identity terms from raw parts, deriving the first name from the full name.
    pub fn from_parts(
        host_name: Option<&str>,
        short_name: Option<&str>,
        full_name: Option<&str>,
    ) -> Self {
        let clean = |value: Option<&str>| {
            value
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(ToOwned::to_owned)
        };
        let full = clean(full_name);
        let first = full
            .as_deref()
            .and_then(|name| name.split_whitespace().next())
            .map(ToOwned::to_owned);
        Self {
            host_name: clean(host_name),
            short_name: clean(short_name),
            full_name: full,
            first_name: first,
        }
    }

    /// Full name, first name and account short name, longest first.
    pub fn name_terms(&self) -> Vec<String> {
        collect_terms([
            self.full_name.as_deref(),
            self.first_name.as_deref(),
            self.short_name.as_deref(),
        ])
    }

    /// The host name as reported, without a `.local` suffix, and its first label.
    pub fn host_terms(&self) -> Vec<String> {
        let mut terms: Vec<String> = Vec::new();
        if let Some(host) = self
            .host_name
            .as_deref()
            .map(str::trim)
            .filter(|host| !host.is_empty())
        {
            terms.push(host.to_owned());
            if host.to_ascii_lowercase().ends_with(".local") {
                terms.push(host[..host.len() - ".local".len()].to_owned());
            }
            if let Some(first_label) = host.split('.').next().filter(|label| !label.is_empty()) {
                terms.push(first_label.to_owned());
            }
        }
        sort_terms(&mut terms);
        terms
    }

    /// Replaces account names with `<user>` and the host name with `<host>`.
    pub fn scrub_text(&self, text: &str) -> String {
        let names = replace_terms(text, &self.name_terms(), "<user>");
        replace_terms(&names, &self.host_terms(), "<host>")
    }
}

/// Replaces the account's full, first and short names in an audio-device name with `<user>`.
pub fn redact_device_name(name: &str, identity: &UserIdentity) -> String {
    identity.scrub_text(name)
}

/// Home and account redaction for one diagnostics snapshot.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RedactionContext {
    pub home_variants: Vec<String>,
    pub identity: UserIdentity,
}

impl RedactionContext {
    /// Collects the current user's home variants and identity from the system.
    pub fn collect() -> Self {
        Self {
            home_variants: collect_home_variants(),
            identity: collect_user_identity(),
        }
    }

    /// Redacts a path-like value: `$HOME` becomes `~`, and remaining account or host names
    /// become `<user>` / `<host>`.
    pub fn redact_path(&self, path: &str) -> String {
        let redacted = redact_home_path(path, &self.home_variants);
        self.identity.scrub_text(&redacted)
    }

    /// Redacts any diagnostic text: paths, account names and host names.
    pub fn scrub_text(&self, text: &str) -> String {
        let redacted = redact_home_path(text, &self.home_variants);
        self.identity.scrub_text(&redacted)
    }

    /// Device names carry the owner's name; replace it with `<user>`.
    pub fn redact_device_name(&self, name: &str) -> String {
        self.scrub_text(name)
    }
}

fn collect_terms<'a>(raw: impl IntoIterator<Item = Option<&'a str>>) -> Vec<String> {
    let mut terms: Vec<String> = raw
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|term| !term.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    sort_terms(&mut terms);
    terms
}

fn sort_terms(terms: &mut Vec<String>) {
    terms.sort_by(|left, right| right.len().cmp(&left.len()).then_with(|| left.cmp(right)));
    terms.dedup();
}

fn replace_terms(input: &str, terms: &[String], replacement: &str) -> String {
    let mut result = input.to_owned();
    for term in terms {
        result = replace_term(&result, term, replacement);
        if let Some(encoded) = percent_encode(term, true) {
            result = replace_term(&result, &encoded, replacement);
        }
        if let Some(encoded) = percent_encode(term, false) {
            result = replace_term(&result, &encoded, replacement);
        }
    }
    result
}

fn replace_term(input: &str, term: &str, replacement: &str) -> String {
    if term.is_empty() {
        return input.to_owned();
    }
    let mut output = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(position) = find_ignore_ascii_case(rest, term) {
        let end = position + term.len();
        let before_ok = rest[..position]
            .chars()
            .next_back()
            .is_none_or(|ch| !is_word_char(ch));
        let after_ok = rest[end..]
            .chars()
            .next()
            .is_none_or(|ch| !is_word_char(ch));
        output.push_str(&rest[..position]);
        if before_ok && after_ok {
            output.push_str(replacement);
        } else {
            output.push_str(&rest[position..end]);
        }
        rest = &rest[end..];
    }
    output.push_str(rest);
    output
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

fn find_ignore_ascii_case(haystack: &str, needle: &str) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    let mut start = 0;
    while start + needle.len() <= haystack.len() {
        if haystack.is_char_boundary(start)
            && haystack.is_char_boundary(start + needle.len())
            && haystack[start..start + needle.len()].eq_ignore_ascii_case(needle)
        {
            return Some(start);
        }
        let ch = haystack[start..].chars().next()?;
        start += ch.len_utf8();
    }
    None
}

/// The current account's host name, short name and full name, read without prompting.
#[cfg(target_os = "macos")]
pub fn collect_user_identity() -> UserIdentity {
    use objc2::rc::autoreleasepool;
    use objc2_foundation::{NSFullUserName, NSUserName};

    let (system_short, system_full) =
        autoreleasepool(|_| (NSUserName().to_string(), NSFullUserName().to_string()));
    let short_name = non_empty(system_short)
        .or_else(|| env_non_empty("USER"))
        .or_else(|| env_non_empty("LOGNAME"))
        .or_else(home_last_component);
    let full_name = non_empty(system_full);
    let host_name = sysctl_string(c"kern.hostname")
        .or_else(|| env_non_empty("HOSTNAME"))
        .or_else(gethostname_string);

    UserIdentity::from_parts(
        host_name.as_deref(),
        short_name.as_deref(),
        full_name.as_deref(),
    )
}

/// The current account's host name, short name and full name, read without prompting.
#[cfg(not(target_os = "macos"))]
pub fn collect_user_identity() -> UserIdentity {
    let short_name = env_non_empty("USER")
        .or_else(|| env_non_empty("LOGNAME"))
        .or_else(home_last_component);
    let host_name = env_non_empty("HOSTNAME");
    UserIdentity::from_parts(host_name.as_deref(), short_name.as_deref(), None)
}

fn env_non_empty(name: &str) -> Option<String> {
    std::env::var_os(name).and_then(|value| non_empty(value.to_string_lossy().into_owned()))
}

fn home_last_component() -> Option<String> {
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .and_then(|home| {
            PathBuf::from(home)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .and_then(non_empty)
}

fn non_empty(value: String) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

#[cfg(target_os = "macos")]
fn gethostname_string() -> Option<String> {
    use std::ffi::{c_char, c_int};

    unsafe extern "C" {
        fn gethostname(name: *mut c_char, len: usize) -> c_int;
    }

    let mut buffer = [0u8; 256];
    // SAFETY: `buffer` is a writable buffer of 256 bytes and the call writes at most that many.
    let status = unsafe { gethostname(buffer.as_mut_ptr().cast::<c_char>(), buffer.len()) };
    if status != 0 {
        return None;
    }
    let end = buffer
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(buffer.len());
    non_empty(String::from_utf8_lossy(&buffer[..end]).into_owned())
}

/// Reads a string sysctl by name without spawning a process.
#[cfg(target_os = "macos")]
pub(crate) fn sysctl_string(name: &std::ffi::CStr) -> Option<String> {
    use std::ffi::{c_char, c_int, c_void};

    unsafe extern "C" {
        fn sysctlbyname(
            name: *const c_char,
            oldp: *mut c_void,
            oldlenp: *mut usize,
            newp: *const c_void,
            newlen: usize,
        ) -> c_int;
    }

    // SAFETY: `name` is a valid NUL-terminated C string. A null `oldp` with size 0 asks sysctl
    // for the required buffer length; the second call writes into a buffer of that size.
    let mut size: usize = 0;
    let probed = unsafe {
        sysctlbyname(
            name.as_ptr(),
            std::ptr::null_mut(),
            &mut size,
            std::ptr::null(),
            0,
        )
    };
    if probed != 0 || size == 0 {
        return None;
    }
    let mut buffer = vec![0u8; size];
    let read = unsafe {
        sysctlbyname(
            name.as_ptr(),
            buffer.as_mut_ptr().cast::<c_void>(),
            &mut size,
            std::ptr::null(),
            0,
        )
    };
    if read != 0 {
        return None;
    }
    buffer.truncate(size);
    while buffer.last() == Some(&0) {
        buffer.pop();
    }
    non_empty(String::from_utf8_lossy(&buffer).into_owned())
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn sysctl_string(_name: &std::ffi::CStr) -> Option<String> {
    None
}
