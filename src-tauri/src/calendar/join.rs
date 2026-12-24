//! Finds the address that joins a call. Owned by `spaces-join-calendar`.
//!
//! The address comes from an invitation anyone can send, so it is never trusted: HTTPS only, a
//! fixed list of hosts and paths, and it is opened only when the user asks. It often holds a
//! passcode, so it is never logged and never part of an error.

use objc2::rc::autoreleasepool;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSString, NSURL};
use reqwest::Url;

use crate::contracts::{AppError, AppResult, JoinService};

/// An invitation can be a whole web page. This much of each field is read.
const MAX_TEXT_BYTES: usize = 64 * 1024;
/// And this many addresses in all of them are checked.
const MAX_CANDIDATES: usize = 50;
const MAX_URL_BYTES: usize = 8 * 1024;
/// `&`, up to this many characters and `;` can be an HTML entity.
const MAX_ENTITY_BYTES: usize = 10;

/// Outlook rewrites the links in a mail to a subdomain of one of these.
const SAFE_LINKS_DOMAINS: [&str; 6] = [
    "safelinks.protection.outlook.com",
    "safelinks.protection.outlook.us",
    "safelinks.protection.outlook.de",
    "safelinks.protection.outlook.cn",
    "safelinks.protection.office365.us",
    "safelinks.protection.partner.outlook.cn",
];

/// The first join address in the event's URL, then its location, then its notes.
pub(crate) fn find(
    url: Option<&str>,
    location: Option<&str>,
    notes: Option<&str>,
) -> Option<(JoinService, String)> {
    [url, location, notes]
        .into_iter()
        .flatten()
        .flat_map(candidates)
        .take(MAX_CANDIDATES)
        .find_map(|candidate| check(&candidate))
}

/// Opens a join address in the app or browser macOS uses for it. Checks it again first.
pub(crate) fn open(url: &str) -> AppResult<()> {
    open_with(url, open_in_workspace)
}

fn open_with(url: &str, opener: impl FnOnce(&str) -> bool) -> AppResult<()> {
    let (_, checked) = check(url).ok_or_else(|| {
        AppError::InvalidInput("That is not a meeting link this app opens.".into())
    })?;
    if opener(&checked) {
        Ok(())
    } else {
        Err(AppError::Storage(
            "macOS could not open the meeting link.".into(),
        ))
    }
}

fn open_in_workspace(url: &str) -> bool {
    // Called from a worker thread, which has no autorelease pool of its own.
    autoreleasepool(|_| {
        NSURL::URLWithString(&NSString::from_str(url))
            .is_some_and(|url| NSWorkspace::sharedWorkspace().openURL(&url))
    })
}

/// The `https://` addresses written in plain text or HTML, in order.
fn candidates(text: &str) -> Vec<String> {
    let text = unescape(&text[..text.floor_char_boundary(MAX_TEXT_BYTES)]);
    // Only ASCII changes case, so positions stay the same.
    let lower = text.to_ascii_lowercase();
    let mut found = Vec::new();
    let mut from = 0;
    while found.len() < MAX_CANDIDATES
        && let Some(at) = lower[from..].find("https://")
    {
        let start = from + at;
        let end = text[start..]
            .find(ends_a_link)
            .map_or(text.len(), |length| start + length);
        found.push(trim_trailing(&text[start..end]).to_owned());
        // What is inside an address, such as a redirect in its query, is not another one.
        from = end;
    }
    found
}

fn ends_a_link(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || matches!(
            c,
            '"' | '\'' | '<' | '>' | '`' | '\\' | '\u{200b}' | '\u{feff}' | '“' | '”' | '‘' | '’'
        )
}

/// Drops punctuation that belongs to the sentence around an address. A closing bracket stays when
/// the address opened it.
fn trim_trailing(mut link: &str) -> &str {
    loop {
        let Some(last) = link.chars().next_back() else {
            return link;
        };
        let count = |c| link.chars().filter(|&found| found == c).count();
        let drop = match last {
            '.' | ',' | ';' | ':' | '>' | '\'' | '"' | '!' | '?' => true,
            ')' => count(')') > count('('),
            ']' => count(']') > count('['),
            '}' => count('}') > count('{'),
            _ => false,
        };
        if !drop {
            return link;
        }
        link = &link[..link.len() - last.len_utf8()];
    }
}

/// HTML entities, taken out once: `&amp;lt;` becomes `&lt;`.
fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let entity = rest[1..]
            .bytes()
            .take(MAX_ENTITY_BYTES)
            .position(|byte| byte == b';')
            .and_then(|end| Some((entity_char(&rest[1..=end])?, end + 2)));
        match entity {
            Some((c, length)) => {
                out.push(c);
                rest = &rest[length..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn entity_char(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some('\u{a0}'),
        _ => {
            let number = name.strip_prefix('#')?;
            let code = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => number.parse().ok()?,
            };
            char::from_u32(code)
        }
    }
}

/// The service and the address to open, if `link` may be opened. One level of Outlook Safe Links
/// is unwrapped, and the wrapper itself is never opened.
fn check(link: &str) -> Option<(JoinService, String)> {
    let inner = unwrap_safe_link(link);
    let (service, url) = check_direct(inner.as_deref().unwrap_or(link))?;
    Some((service, url.into()))
}

fn unwrap_safe_link(link: &str) -> Option<String> {
    let url = parse_https(link)?;
    let host = url.host_str()?;
    if !SAFE_LINKS_DOMAINS.iter().any(|domain| below(host, domain)) {
        return None;
    }
    // `query_pairs` percent-decodes once.
    url.query_pairs()
        .find(|(name, _)| name == "url")
        .map(|(_, value)| value.into_owned())
}

/// An `https` address with no user name, password or unusual port, written plainly enough that
/// every parser reads the same host from it.
fn parse_https(link: &str) -> Option<Url> {
    if link.len() > MAX_URL_BYTES || link.chars().any(ends_a_link_strictly) {
        return None;
    }
    let (scheme, rest) = link.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let authority = &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())];
    let host = authority.strip_suffix(":443").unwrap_or(authority);
    // No user name, escape, look-alike letter or trailing dot.
    let plain = !host.is_empty()
        && !host.starts_with('.')
        && !host.ends_with('.')
        && !host.contains("..")
        && host
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'-');
    if !plain {
        return None;
    }
    let url = Url::parse(link).ok()?;
    let as_written = url.host_str()?.eq_ignore_ascii_case(host);
    (url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && as_written)
        .then_some(url)
}

fn ends_a_link_strictly(c: char) -> bool {
    c.is_whitespace() || c.is_control() || c == '\\'
}

fn check_direct(link: &str) -> Option<(JoinService, Url)> {
    let mut url = parse_https(link)?;
    // An escaped dot or slash can mean one thing to us and another to the server.
    let written = &link[..link.find(['?', '#']).unwrap_or(link.len())].to_ascii_lowercase();
    if ["%2e", "%2f", "%5c"]
        .iter()
        .any(|escape| written.contains(escape))
    {
        return None;
    }
    let service = service(url.host_str()?, url.path())?;
    // The server never sees it, and it plays no part in the check.
    url.set_fragment(None);
    Some((service, url))
}

/// Whether `host` is a subdomain of `domain`.
fn below(host: &str, domain: &str) -> bool {
    host.strip_suffix(domain)
        .is_some_and(|label| label.len() > 1 && label.ends_with('.'))
}

/// Whether `path` starts with `prefix` and goes on to name something.
fn names(path: &str, prefix: &str) -> bool {
    path.strip_prefix(prefix)
        .is_some_and(|rest| !rest.trim_matches('/').is_empty())
}

/// `abc-defg-hij`, the code of a Google Meet room.
fn is_meet_code(path: &str) -> bool {
    let groups: Vec<&str> = path.split('-').collect();
    groups.len() == 3
        && groups.iter().zip([3, 4, 3]).all(|(group, length)| {
            group.len() == length && group.bytes().all(|byte| byte.is_ascii_alphabetic())
        })
}

fn service(host: &str, path: &str) -> Option<JoinService> {
    let any = |prefixes: &[&str]| prefixes.iter().any(|prefix| names(path, prefix));
    if ["zoom.us", "zoomgov.com"]
        .iter()
        .any(|domain| host == *domain || below(host, domain))
    {
        return any(&["/j/", "/my/", "/s/", "/w/", "/wc/"]).then_some(JoinService::Zoom);
    }
    if below(host, "webex.com") {
        let segments: Vec<&str> = path.trim_start_matches('/').split('/').collect();
        let meeting_page = matches!(segments.as_slice(), [site, "j.php"] if !site.is_empty());
        return (meeting_page || any(&["/meet/", "/join/", "/wbxmjs/joinservice/", "/weblink/"]))
            .then_some(JoinService::Webex);
    }
    match host {
        "meet.google.com" => (any(&["/lookup/"])
            || path.strip_prefix('/').is_some_and(is_meet_code))
        .then_some(JoinService::GoogleMeet),
        "teams.microsoft.com" | "teams.microsoft.us" | "teams.cloud.microsoft" => {
            any(&["/l/meetup-join/", "/meet/"]).then_some(JoinService::Teams)
        }
        "teams.live.com" => any(&["/meet/"]).then_some(JoinService::Teams),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str) -> Option<(JoinService, String)> {
        find(None, None, Some(text))
    }

    #[test]
    fn every_service_is_recognised() {
        use JoinService::{GoogleMeet, Teams, Webex, Zoom};
        for (service, link) in [
            (Zoom, "https://zoom.us/j/1234567890?pwd=abc"),
            (Zoom, "https://acme.zoom.us/my/jo"),
            (Zoom, "https://us02web.zoom.us/s/123"),
            (Zoom, "https://zoom.us/w/123?tk=x"),
            (Zoom, "https://zoom.us/wc/join/123"),
            (Zoom, "https://acme.zoomgov.com/j/1"),
            (GoogleMeet, "https://meet.google.com/abc-defg-hij"),
            (
                GoogleMeet,
                "https://meet.google.com/abc-defg-hij?authuser=0",
            ),
            (GoogleMeet, "https://meet.google.com/lookup/abc123"),
            (
                Teams,
                "https://teams.microsoft.com/l/meetup-join/19%3ameeting_Zm9v%40thread.v2/0?context=%7b%22Tid%22%3a%22x%22%7d",
            ),
            (Teams, "https://teams.microsoft.com/meet/123?p=abc"),
            (Teams, "https://teams.live.com/meet/9876"),
            (Teams, "https://teams.microsoft.us/l/meetup-join/19%3ax/0"),
            (Teams, "https://teams.cloud.microsoft/meet/1"),
            (Webex, "https://acme.webex.com/meet/jo"),
            (Webex, "https://acme.webex.com/join/jo"),
            (Webex, "https://acme.webex.com/acme/j.php?MTID=m1"),
            (
                Webex,
                "https://acme.my.webex.com/wbxmjs/joinservice/sites/x",
            ),
            (Webex, "https://acme.webex.com/weblink/abc"),
        ] {
            assert_eq!(found(link), Some((service, link.to_owned())), "{link}");
        }
    }

    #[test]
    fn a_link_is_found_in_plain_text_and_in_html() {
        let zoom = "https://zoom.us/j/1?pwd=a&un=b";
        for text in [
            "Join: https://zoom.us/j/1?pwd=a&un=b",
            "Join (https://zoom.us/j/1?pwd=a&un=b).",
            "[call](https://zoom.us/j/1?pwd=a&un=b), then lunch",
            "Join Zoom Meeting<https://zoom.us/j/1?pwd=a&un=b>",
            "<a href=\"https://zoom.us/j/1?pwd=a&amp;un=b\">Join</a>",
            "<a href='https://zoom.us/j/1?pwd=a&#38;un=b'>Join</a>",
            "&lt;https://zoom.us/j/1?pwd=a&#x26;un=b&gt;",
            "href=&quot;https://zoom.us/j/1?pwd=a&amp;un=b&quot;",
            "https://zoom.us/j/1?pwd=a&un=b\\nMeeting ID: 1",
            "see https://zoom.us/j/1?pwd=a&un=b\u{a0}now",
            "HTTPS://zoom.us/j/1?pwd=a&un=b;",
        ] {
            assert_eq!(
                found(text),
                Some((JoinService::Zoom, zoom.into())),
                "{text}"
            );
        }
        // Brackets the address itself opened stay.
        assert_eq!(
            found("(https://zoom.us/my/a(b))").unwrap().1,
            "https://zoom.us/my/a(b)"
        );
    }

    #[test]
    fn the_url_comes_before_the_location_and_the_location_before_the_notes() {
        let url = "https://zoom.us/j/1";
        let location = "Room 4 / https://meet.google.com/abc-defg-hij";
        let notes = "https://teams.live.com/meet/2";
        let first = |u, l, n| find(u, l, n).map(|(service, _)| service);
        assert_eq!(
            first(Some(url), Some(location), Some(notes)),
            Some(JoinService::Zoom)
        );
        // A field without a good link is passed over.
        assert_eq!(
            first(
                Some("https://acme.example/agenda"),
                Some(location),
                Some(notes)
            ),
            Some(JoinService::GoogleMeet)
        );
        assert_eq!(
            first(None, Some("Room 4"), Some(notes)),
            Some(JoinService::Teams)
        );
        assert_eq!(first(None, None, None), None);
        // And a bad link does not hide a good one after it.
        assert_eq!(
            found("https://example.com/x then https://zoom.us/j/1")
                .unwrap()
                .1,
            url
        );
    }

    #[test]
    fn safe_links_are_unwrapped_once_and_the_inner_address_is_checked() {
        let wrap = |host: &str, inner: &str| {
            let mut url = Url::parse(&format!("https://{host}/")).unwrap();
            url.query_pairs_mut()
                .append_pair("url", inner)
                .append_pair("data", "05|x")
                .append_pair("reserved", "0");
            url.to_string()
        };
        let teams = "https://teams.microsoft.com/l/meetup-join/19%3ax%40thread.v2/0?context=%7b%7d";
        for domain in SAFE_LINKS_DOMAINS {
            let wrapped = wrap(&format!("nam02.{domain}"), teams);
            assert_eq!(
                found(&wrapped),
                Some((JoinService::Teams, teams.into())),
                "{domain}"
            );
            let html = format!("<a href=\"{}\">x</a>", wrapped.replace('&', "&amp;"));
            assert_eq!(found(&html).unwrap().1, teams, "{domain}");
        }
        let good = "nam02.safelinks.protection.outlook.com";
        for inner in [
            "https://evil.example/j/1",
            "http://zoom.us/j/1",
            "javascript:alert(1)",
            "https://user@zoom.us/j/1",
            "https://zoom.us/j/1 https://zoom.us/j/2",
            "",
        ] {
            assert_eq!(found(&wrap(good, inner)), None, "{inner}");
        }
        // Twice wrapped, a look-alike wrapper, and no subdomain.
        let once = wrap(good, "https://zoom.us/j/1");
        assert_eq!(found(&wrap(good, &once)), None);
        for host in [
            "safelinks.protection.outlook.com",
            "evilsafelinks.protection.outlook.com",
            "safelinks.protection.outlook.com.evil.example",
        ] {
            assert_eq!(found(&wrap(host, "https://zoom.us/j/1")), None, "{host}");
        }
    }

    #[test]
    fn anything_else_is_refused() {
        for bad in [
            "",
            "zoom.us/j/1",
            "http://zoom.us/j/1",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/html,hello",
            "zoommtg://zoom.us/join?confno=1",
            // Look-alike hosts.
            "https://evilzoom.us/j/1",
            "https://zoom.us.evil.com/j/1",
            "https://zoom.us-evil.com/j/1",
            "https://zооm.us/j/1",
            "https://xn--zm-fmcb.us/j/1",
            "https://ｚoom.us/j/1",
            "https://zoom.us./j/1",
            "https://.zoom.us/j/1",
            "https://webex.com/meet/jo",
            "https://evilwebex.com/meet/jo",
            "https://sub.meet.google.com/abc-defg-hij",
            "https://sub.teams.microsoft.com/meet/1",
            // User names and ports.
            "https://zoom.us@evil.com/j/1",
            "https://evil.com@zoom.us/j/1",
            "https://user:pass@zoom.us/j/1",
            "https://@zoom.us/j/1",
            "https://zoom.us:8443/j/1",
            "https://zoom.us:80/j/1",
            // Escapes and other tricks on the host and the path.
            "https://zoom%2eus/j/1",
            "https://zoom.us%2eevil.com/j/1",
            "https://zoom.us%2f@evil.com/j/1",
            "https://zoom.us/j/%2e%2e/evil",
            "https://zoom.us/j/%2E%2E%2Fevil",
            "https://zoom.us/j/..%2f..%2fredirect",
            "https://zoom.us/j/../evil",
            "https:///zoom.us/j/1",
            // The right host, another page.
            "https://zoom.us/",
            "https://zoom.us/j/",
            "https://zoom.us/signin",
            "https://zoom.us/J/1",
            "https://meet.google.com/",
            "https://meet.google.com/new",
            "https://meet.google.com/abc-defg-hij/evil",
            "https://teams.microsoft.com/l/message/1",
            "https://teams.live.com/l/meetup-join/1",
            "https://acme.webex.com/a/b/j.php",
            "https://acme.webex.com/j.php",
            // A fragment does not count as the path.
            "https://zoom.us/#/j/1",
            "https://zoom.us/signin#https://zoom.us/j/1",
            "https://evil.com/#https://zoom.us/j/1",
            "https://evil.com/?next=https://zoom.us/j/1",
        ] {
            assert_eq!(found(bad), None, "{bad:?}");
            assert_eq!(check(bad), None, "{bad:?}");
        }
        // Not from a candidate: what `open` could be handed.
        for bad in [" https://zoom.us/j/1", "https://zoom.us\\@evil.com/j/1"] {
            assert_eq!(check(bad), None, "{bad:?}");
        }
        // A fragment is left off what is opened, and the default port may be written.
        assert_eq!(
            found("https://zoom.us/j/1#success").unwrap().1,
            "https://zoom.us/j/1"
        );
        assert_eq!(
            found("https://ZOOM.us:443/j/1").unwrap().1,
            "https://zoom.us/j/1"
        );
    }

    #[test]
    fn empty_and_huge_input_is_bounded() {
        assert_eq!(find(Some(""), Some("   "), Some("\n")), None);
        assert_eq!(found("https://"), None);
        assert_eq!(found(&"&".repeat(200_000)), None);
        let link = "https://zoom.us/j/1";
        // Only the first 64 KiB are read, cut between characters.
        let far = format!("{}{link}", "é ".repeat(MAX_TEXT_BYTES));
        assert_eq!(found(&far), None);
        let split = format!("{}é{link}", "a".repeat(MAX_TEXT_BYTES - 1));
        assert_eq!(found(&split), None);
        // And only the first 50 addresses.
        let many = "https://a.example/ ".repeat(MAX_CANDIDATES);
        assert_eq!(found(&format!("{many}{link}")), None);
        let fewer = "https://a.example/ ".repeat(MAX_CANDIDATES - 1);
        assert!(found(&format!("{fewer}{link}")).is_some());
        let long = format!("{link}?x={}", "a".repeat(MAX_URL_BYTES));
        assert_eq!(found(&long), None);
    }

    #[test]
    fn opening_checks_again_and_never_names_the_link() {
        let secret = "https://zoom.us/j/1?pwd=s3cret";
        let mut opened = Vec::new();
        open_with(secret, |url| {
            opened.push(url.to_owned());
            true
        })
        .unwrap();
        assert_eq!(opened, [secret]);

        let refused = open_with(secret, |_| false).unwrap_err().to_string();
        assert!(
            !refused.contains("s3cret") && !refused.contains("zoom"),
            "{refused}"
        );
        for bad in [
            "http://zoom.us/j/1?pwd=s3cret",
            "file:///etc/passwd",
            "zoommtg://zoom.us/join?pwd=s3cret",
        ] {
            let error = open_with(bad, |_| panic!("opened {bad}")).unwrap_err();
            assert!(matches!(error, AppError::InvalidInput(_)));
            assert!(!error.to_string().contains("s3cret"));
        }
    }
}
