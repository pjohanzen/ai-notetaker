//! QA-1 adversarial tests for Attack 5 (Copy: 5,000+ fuzzed Markdown-to-HTML inputs,
//! citation edge cases, and Copy Markdown fidelity).

use std::fs;

use tempfile::TempDir;

use crate::{
    contracts::{AppError, CopyFormat, MeetingStatus, NoteSource, Settings},
    storage::Store,
};

use super::{
    commands::{copy_payload, resolve_note},
    markdown::render_rich,
    pasteboard::PasteboardPayload,
};

const ALLOWED_BARE_TAGS: &[&str] = &[
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "p",
    "ul",
    "ol",
    "li",
    "blockquote",
    "pre",
    "code",
    "strong",
    "em",
    "del",
    "a",
    "hr",
    "br",
    "table",
    "thead",
    "tbody",
    "tr",
    "th",
    "td",
];

/// Verifies every HTML security and emitter invariant on `html`:
/// - Starts with `<meta charset="utf-8">`.
/// - No unescaped `<` outside the exact tags the emitter writes.
/// - No `<script`, `on…=`, `style=`, `class=`, or `id=` attributes on any tag.
/// - Every `href` attribute is strictly `http:`, `https:`, or `mailto:` with no attribute breakout.
fn assert_safe_html(input: &str, html: &str) {
    assert!(
        html.starts_with("<meta charset=\"utf-8\">"),
        "missing charset prefix for input {input:?}: {html:?}"
    );
    let lower = html.to_ascii_lowercase();
    assert!(
        !lower.contains("<script"),
        "raw <script found for input {input:?}: {html:?}"
    );

    let bytes = html.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            let Some(rel_end) = html[i + 1..].find('>') else {
                panic!("unescaped '<' without closing '>' for input {input:?}: {html:?}");
            };
            let tag = &html[i + 1..i + 1 + rel_end];
            assert!(
                !tag.contains('<'),
                "nested unescaped '<' inside tag <{tag}> for input {input:?}: {html:?}"
            );

            let tag_lower = tag.to_ascii_lowercase();
            assert!(
                !tag_lower.starts_with("script")
                    && !tag_lower.starts_with("iframe")
                    && !tag_lower.starts_with("svg")
                    && !tag_lower.starts_with("img"),
                "disallowed tag <{tag}> for input {input:?}"
            );

            let bare_name = tag.strip_prefix('/').unwrap_or(tag);
            if ALLOWED_BARE_TAGS.contains(&bare_name) || tag == "meta charset=\"utf-8\"" {
                // Valid bare tag or charset meta.
            } else if let Some(rest) = tag.strip_prefix("ol start=\"") {
                let Some(digits) = rest.strip_suffix('"') else {
                    panic!("malformed <ol start> tag <{tag}> for input {input:?}");
                };
                assert!(
                    digits.parse::<u64>().is_ok(),
                    "non-numeric <ol start> tag <{tag}> for input {input:?}"
                );
            } else if let Some(rest) = tag.strip_prefix("a href=\"") {
                let Some(href) = rest.strip_suffix('"') else {
                    panic!("malformed <a href> tag <{tag}> for input {input:?}");
                };
                assert!(
                    !href.contains('"') && !href.contains('\'') && !href.contains('<'),
                    "attribute breakout in <{tag}> for input {input:?}"
                );
                let scheme = href.split_once(':').map(|(s, _)| s.to_ascii_lowercase());
                assert!(
                    matches!(scheme.as_deref(), Some("http" | "https" | "mailto")),
                    "disallowed href scheme in <{tag}> for input {input:?}"
                );
            } else {
                panic!("unexpected tag or attribute <{tag}> for input {input:?}: {html:?}");
            }

            // Ensure none of the forbidden attributes appear outside the quoted href value.
            if !tag.starts_with("a href=\"") {
                assert!(
                    !tag_lower.contains("style=")
                        && !tag_lower.contains("class=")
                        && !tag_lower.contains("id=")
                        && !tag_lower.contains(" on"),
                    "forbidden attribute in <{tag}> for input {input:?}"
                );
            }

            i += 2 + rel_end;
        } else {
            i += 1;
        }
    }
}

/// Deterministic xorshift64* PRNG (no external crate).
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn gen_range(&mut self, upper: usize) -> usize {
        (self.next_u64() as usize) % upper
    }

    fn pick<'a>(&mut self, items: &'a [&'a str]) -> &'a str {
        items[self.gen_range(items.len())]
    }
}

const FUZZ_ATOMS: &[&str] = &[
    // Raw HTML & XSS vectors
    "<script>alert(1)</script>",
    "<SCRIPT SRC=https://evil.example/x.js></SCRIPT>",
    "<img src=x onerror=alert(1)>",
    "<svg onload=alert(1)>",
    "<iframe src=\"javascript:alert(1)\"></iframe>",
    "<div style=\"color:red\" class=\"x\" id=\"y\" onclick=\"z()\">hi</div>",
    "<a href=\"javascript:alert(1)\" onmouseover=x>click</a>",
    // Comments and CDATA
    "<!-- comment <script>alert(1)</script> -->",
    "<!-->",
    "<![CDATA[<script>alert(1)</script>]]>",
    "<![CDATA[text]]>",
    // Malicious link schemes: mixed case, entities, tabs, newlines, NULs
    "[js](javascript:alert(1))",
    "[js2](JaVaScRiPt:alert(1))",
    "[js3](&#106;avascript:alert(1))",
    "[js4](&#x6A;avascript:alert(1))",
    "[js5](java&#x09;script:alert(1))",
    "[js6](java&#x0a;script:alert(1))",
    "[js7](java&#x00;script:alert(1))",
    "[js8](<java\tscript:alert(1)>)",
    "[js9](<java\nscript:alert(1)>)",
    "[js10](<java\0script:alert(1)>)",
    "[js11](  \t\u{0001}javascript:alert(1))",
    "[data](data:text/html,<script>alert(1)</script>)",
    "[data2](DaTa:text/html;base64,PHNjcmlwdD4=)",
    "[vbs](vbscript:msgbox(1))",
    "[vbs2](VbScRiPt:msgbox(1))",
    "[file](file:///etc/passwd)",
    "[file2](FiLe:///etc/passwd)",
    // Safe links & tricky quotes in URLs and titles
    "[ok](https://example.com/a\"onclick=\"alert(1) \"title \\\"quote\\\"\")",
    "[ok2](http://example.com/a'onmouseover='x 'single')",
    "[mail](mailto:test@example.com?subject=a&b=c)",
    // Autolinks
    "<javascript:alert(1)>",
    "<data:text/html,hi>",
    "<vbscript:msgbox>",
    "<file:///etc/passwd>",
    "<https://example.com/path?a=1&b=2>",
    "<user@example.com>",
    // Reference links
    "[ref link][r1]",
    "[r1]: javascript:alert(1) \"bad title\"",
    "[r2]: https://example.com \"quoted \\\"title\\\"\"",
    "[ref ok][r2]",
    // Images
    "![alt <script>](javascript:alert(1))",
    "![alt \"quoted\"](https://example.com/x.png)",
    // Nested emphasis & strikethrough
    "***nested [01:02]***",
    "**bold _italic ~~strike~~_**",
    "__a *b* c__",
    // Tables
    "| a | b |\n|:--|--:|\n| <script> | [x](javascript:1) |\n",
    "| col1 | col2 |\n|---|---|\n| [01:02] | text |\n",
    // Task lists & nested lists
    "- [ ] task <img onerror=1> [01:02]\n- [x] done\n",
    "1. first\n   - nested\n2. second\n",
    "7. start seven\n",
    // Code spans & fences
    "`<script>alert(1)</script> [01:02]`",
    "```html\n<script>alert(1)</script>\n[01:02]\n```\n",
    "~~~\n<svg onload=1>\n~~~\n",
    // Citations & punctuation
    "[00:00]",
    "[99:59]",
    "[100:00]",
    "[1:00]",
    "[01:02][03:04]",
    "word [01:02].",
    // Separators & blockquotes & headings
    "\n\n",
    "\n",
    " ",
    "> ",
    "# ",
    "---",
    "<",
    ">",
    "&",
    "\"",
    "'",
];

#[test]
fn qa_attack5_fuzz_markdown_to_html_5500_inputs() {
    let mut rng = Rng::new(0xA135_0001_CAFE_BABE_u64);

    // First test every single atom individually.
    for &atom in FUZZ_ATOMS {
        let out = render_rich(atom);
        assert_safe_html(atom, &out.html);
    }

    // Then 5,500 deterministic random compositions mixing 1..=10 atoms.
    for _ in 0..5_500 {
        let count = 1 + rng.gen_range(10);
        let mut input = String::new();
        for _ in 0..count {
            input.push_str(rng.pick(FUZZ_ATOMS));
            match rng.gen_range(4) {
                0 => input.push(' '),
                1 => input.push('\n'),
                2 => input.push_str("\n\n"),
                _ => {}
            }
        }
        let out = render_rich(&input);
        assert_safe_html(&input, &out.html);
    }
}

#[test]
fn qa_attack5_citation_edge_cases() {
    let body = |md: &str| {
        render_rich(md)
            .html
            .strip_prefix("<meta charset=\"utf-8\">")
            .unwrap()
            .to_owned()
    };

    // [00:00], [99:59], [100:00] are valid citations -> stripped.
    assert_eq!(
        body("Start [00:00] mid [99:59] late [100:00] end"),
        "<p>Start mid late end</p>"
    );
    // [1:00] has only 1 minute digit -> NOT a citation -> kept.
    assert_eq!(body("Short [1:00] stays"), "<p>Short [1:00] stays</p>");

    // Citation inside inline code and fenced code -> kept.
    assert_eq!(
        body("Code `[00:00]` and `[99:59]`"),
        "<p>Code <code>[00:00]</code> and <code>[99:59]</code></p>"
    );
    assert_eq!(
        body("```\n[100:00]\n```"),
        "<pre><code>[100:00]\n</code></pre>"
    );

    // Citation inside a link's text -> stripped from text, link preserved.
    assert_eq!(
        body("[Design doc [01:02]](https://example.com/doc)"),
        "<p><a href=\"https://example.com/doc\">Design doc</a></p>"
    );

    // Adjacent citations [01:02][03:04] -> both stripped cleanly.
    assert_eq!(body("Agreed [01:02][03:04] today"), "<p>Agreed today</p>");
    assert_eq!(body("[01:02][03:04]"), "");

    // Citation at end of line before punctuation.
    assert_eq!(body("Ship it [01:02]."), "<p>Ship it.</p>");
    assert_eq!(
        body("Ready [01:02], right [03:04]?"),
        "<p>Ready, right?</p>"
    );
    assert_eq!(body("Done [01:02]!\nNext [03:04];"), "<p>Done!\nNext;</p>");
}

#[test]
fn qa_attack5_copy_markdown_returns_exact_saved_text() {
    let root = TempDir::new().unwrap();
    let audio = root.path().join("audio");
    let vault = root.path().join("vault");
    fs::create_dir_all(&audio).unwrap();
    fs::create_dir_all(&vault).unwrap();
    let store = Store::open_with_trasher(
        &root.path().join("data").join("notetaker.sqlite3"),
        &audio,
        Box::new(|p| fs::remove_file(p).map_err(|e| AppError::Storage(e.to_string()))),
    )
    .unwrap();
    store
        .save_settings(&Settings {
            vault_path: Some(vault.to_string_lossy().into_owned()),
            ..Settings::default()
        })
        .unwrap();

    let meeting = store
        .create_meeting(Some("Exact Copy"), MeetingStatus::Ready)
        .unwrap();
    let saved_raw = "## Agenda\n\n- Check `[00:00]` and budget [12:34].\n- Link [doc](https://example.com) [100:00]\n";
    let saved_enhanced = "## Summary\n\n- Approved [00:00][99:59].\n- Keep [1:00] literal.";
    store.save_raw_notes(&meeting.id, saved_raw, &[]).unwrap();
    store
        .save_enhanced_notes(&meeting.id, saved_enhanced)
        .unwrap();

    let raw_resolved = resolve_note(&store, &meeting.id, &NoteSource::Raw).unwrap();
    assert_eq!(
        copy_payload(raw_resolved.text, CopyFormat::Markdown),
        PasteboardPayload::Plain(saved_raw.to_owned())
    );

    let enh_resolved = resolve_note(&store, &meeting.id, &NoteSource::Enhanced).unwrap();
    assert_eq!(
        copy_payload(enh_resolved.text, CopyFormat::Markdown),
        PasteboardPayload::Plain(saved_enhanced.to_owned())
    );
}
