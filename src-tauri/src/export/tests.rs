use std::fs;

use objc2::rc::Retained;
use objc2_app_kit::{NSPasteboard, NSPasteboardTypeHTML, NSPasteboardTypeString};
use tempfile::TempDir;

use crate::{
    contracts::{
        AppError, CopyFormat, LlmProviderKind, MeetingStatus, NewRecipeRun, NoteSource,
        RecipeFormat, Settings,
    },
    storage::Store,
};

use super::{
    commands::{copy_payload, export_file_name, export_markdown_body, resolve_note, write_export},
    markdown::render_rich,
    pasteboard::{PasteboardPayload, write_to_pasteboard},
};

const META: &str = "<meta charset=\"utf-8\">";

/// The HTML without its charset tag, and the plain text.
fn render(markdown: &str) -> (String, String) {
    let out = render_rich(markdown);
    let body = out.html.strip_prefix(META).expect("charset tag first");
    (body.to_owned(), out.plain)
}

#[track_caller]
fn check(markdown: &str, html: &str, plain: &str) {
    let (got_html, got_plain) = render(markdown);
    assert_eq!(got_html, html, "HTML of {markdown:?}");
    assert_eq!(got_plain, plain, "plain text of {markdown:?}");
}

/// Every `<` in the output opens a tag we wrote, since text is escaped. Each must be on the
/// list, with no attribute beyond `href` (allowed scheme), `start` and the charset.
#[track_caller]
fn assert_only_our_markup(html: &str) {
    const BARE: &[&str] = &[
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
    for piece in html.split('<').skip(1) {
        let (tag, _) = piece.split_once('>').expect("closed tag");
        let name = tag.strip_prefix('/').unwrap_or(tag);
        if BARE.contains(&name) || tag == "meta charset=\"utf-8\"" {
            continue;
        }
        if let Some(number) = tag.strip_prefix("ol start=\"") {
            let digits = number.strip_suffix('"').expect("quoted start");
            assert!(digits.parse::<u64>().is_ok(), "bad start: {tag}");
            continue;
        }
        let href = tag
            .strip_prefix("a href=\"")
            .and_then(|rest| rest.strip_suffix('"'))
            .unwrap_or_else(|| panic!("unexpected tag <{tag}> in {html}"));
        assert!(!href.contains('"'), "attribute breakout: {tag}");
        let scheme = href.split_once(':').map(|(s, _)| s.to_ascii_lowercase());
        assert!(
            matches!(scheme.as_deref(), Some("http" | "https" | "mailto")),
            "unsafe href: {tag}"
        );
    }
}

// ------------------------------------------------------------------ escaping

#[test]
fn raw_and_inline_html_become_escaped_text() {
    for markdown in [
        "<script>alert(1)</script>",
        "<img src=x onerror=alert(1)>",
        "text <img src=x onerror=alert(1)> more",
        "<span style=\"a\" class=\"b\" id=\"c\">x</span>",
        "<div onclick=\"x()\">\n<script>y()</script>\n</div>",
        "- <iframe src=javascript:alert(1)></iframe>",
        "| a |\n|---|\n| <b onmouseover=x>b</b> |",
    ] {
        let (html, _) = render(markdown);
        assert_only_our_markup(&html);
        for live in ["<script", "<img", "<span", "<div", "<iframe", "<b "] {
            assert!(!html.contains(live), "{live} in {html}");
        }
    }
    check("a <b>x</b>", "<p>a &lt;b&gt;x&lt;/b&gt;</p>", "a <b>x</b>");
    check(
        "a & b < c > d \" e ' f",
        "<p>a &amp; b &lt; c &gt; d &quot; e &#39; f</p>",
        "a & b < c > d \" e ' f",
    );
}

#[test]
fn only_web_and_mail_links_keep_an_address() {
    for markdown in [
        "[x](javascript:alert(1))",
        "[x](JaVaScRiPt:alert(1))",
        "[x](  javascript:alert(1))",
        "[x](<  javascript:alert(1)>)",
        "[x](<\u{1}javascript:alert(1)>)",
        "[x](<java\tscript:alert(1)>)",
        "[x](java&#10;script:alert(1))",
        "[x](&#106;avascript:alert(1))",
        "[x](data:text/html;base64,PHNjcmlwdD4=)",
        "[x](vbscript:msgbox)",
        "[x](file:///etc/passwd)",
        "[x](/relative)",
        "[x]()",
        "[x][r]\n\n[r]: javascript:alert(1)",
    ] {
        let (html, plain) = render(markdown);
        assert_eq!(html, "<p>x</p>", "{markdown:?}");
        assert_eq!(plain, "x", "{markdown:?}");
    }
    // An autolink's text is its address: it stays as inert text, never as a link.
    check(
        "<javascript:alert(1)>",
        "<p>javascript:alert(1)</p>",
        "javascript:alert(1)",
    );
    check(
        "[h](HTTPS://A.example) <https://b.example> <me@example.com> [m](mailto:a@b.example)",
        "<p><a href=\"HTTPS://A.example\">h</a> \
         <a href=\"https://b.example\">https://b.example</a> \
         <a href=\"mailto:me@example.com\">me@example.com</a> \
         <a href=\"mailto:a@b.example\">m</a></p>",
        "h (HTTPS://A.example) https://b.example me@example.com m (mailto:a@b.example)",
    );
}

#[test]
fn a_quote_in_an_address_cannot_leave_the_attribute() {
    let (html, _) = render("[q](https://a.example/\"onmouseover=\"x) [s](https://a.example/'&b)");
    assert_eq!(
        html,
        "<p><a href=\"https://a.example/&quot;onmouseover=&quot;x\">q</a> \
         <a href=\"https://a.example/&#39;&amp;b\">s</a></p>"
    );
    assert_only_our_markup(&html);
}

#[test]
fn images_become_their_alt_text() {
    check(
        "![a <b>](javascript:alert(1))",
        "<p>a &lt;b&gt;</p>",
        "a <b>",
    );
    check(
        "![\"q\" **b** `c`](https://i.example/x.png)",
        "<p>&quot;q&quot; b c</p>",
        "\"q\" b c",
    );
}

#[test]
fn alignment_and_code_language_leave_no_attribute() {
    check(
        "| l | c | r |\n|:--|:-:|--:|\n| 1 | 2 | 3 |\n| 4 | 5 | 6 |\n\n\
         ```rust\nfn a() -> &'static str { \"<x>\" }\n```",
        "<table><thead><tr><th>l</th><th>c</th><th>r</th></tr></thead><tbody>\
         <tr><td>1</td><td>2</td><td>3</td></tr><tr><td>4</td><td>5</td><td>6</td></tr>\
         </tbody></table><pre><code>fn a() -&gt; &amp;&#39;static str \
         { &quot;&lt;x&gt;&quot; }\n</code></pre>",
        "l\tc\tr\n1\t2\t3\n4\t5\t6\n\nfn a() -> &'static str { \"<x>\" }",
    );
}

// ---------------------------------------------------------------- structure

#[test]
fn headings_emphasis_quotes_rules_and_breaks() {
    check(
        "# H1\n\n## H2\n\n###### H6\n\n**b** *i* ~~s~~ [l](https://a.example/x)",
        "<h1>H1</h1><h2>H2</h2><h6>H6</h6><p><strong>b</strong> <em>i</em> <del>s</del> \
         <a href=\"https://a.example/x\">l</a></p>",
        "H1\n\nH2\n\nH6\n\nb i s l (https://a.example/x)",
    );
    check(
        "> quote\n\n---\n\nhard  \nbreak\nsoft",
        "<blockquote><p>quote</p></blockquote><hr><p>hard<br>break\nsoft</p>",
        "> quote\n\n---\n\nhard\nbreak\nsoft",
    );
    check(
        "> > deep\n> > two",
        "<blockquote><blockquote><p>deep\ntwo</p></blockquote></blockquote>",
        "> > deep\n> > two",
    );
    check("", "", "");
}

#[test]
fn nested_numbered_bullet_and_task_lists() {
    check(
        "1. a\n2. b\n   - c\n     1. d\n3. e",
        "<ol><li>a</li><li>b<ul><li>c<ol><li>d</li></ol></li></ul></li><li>e</li></ol>",
        "1. a\n2. b\n  - c\n    1. d\n3. e",
    );
    check(
        "5. five\n6. six",
        "<ol start=\"5\"><li>five</li><li>six</li></ol>",
        "5. five\n6. six",
    );
    check(
        "- [ ] todo\n- [x] done",
        "<ul><li>☐ todo</li><li>☑ done</li></ul>",
        "- ☐ todo\n- ☑ done",
    );
    check("- - a", "<ul><li><ul><li>a</li></ul></li></ul>", "-\n  - a");
    check(
        "> - a\n>   - b\n> - c\n\nafter",
        "<blockquote><ul><li>a<ul><li>b</li></ul></li><li>c</li></ul></blockquote><p>after</p>",
        "> - a\n>   - b\n> - c\n\nafter",
    );
}

// A: blocks inside list items and quotes.

#[test]
fn a_code_block_in_a_list_item_is_indented_on_every_line() {
    check(
        "- item\n\n  ```\n  line1\n\n  line2\n  ```\n- next",
        "<ul><li><p>item</p><pre><code>line1\n\nline2\n</code></pre></li>\
         <li><p>next</p></li></ul>",
        "- item\n  line1\n\n  line2\n- next",
    );
}

#[test]
fn a_heading_quote_html_block_or_table_in_an_item_starts_its_own_line() {
    check(
        "- item\n  ## head\n- next",
        "<ul><li>item<h2>head</h2></li><li>next</li></ul>",
        "- item\n  head\n- next",
    );
    check(
        "- item\n  > quoted\n  > more\n- next",
        "<ul><li>item<blockquote><p>quoted\nmore</p></blockquote></li><li>next</li></ul>",
        "- item\n  > quoted\n  > more\n- next",
    );
    check(
        "- item\n\n  > one\n  >\n  > two",
        "<ul><li><p>item</p><blockquote><p>one</p><p>two</p></blockquote></li></ul>",
        "- item\n  > one\n  >\n  > two",
    );
    check(
        "- item\n\n  <div>\n  a\n  </div>\n- next",
        "<ul><li><p>item</p><p>&lt;div&gt;<br>a<br>&lt;/div&gt;</p></li>\
         <li><p>next</p></li></ul>",
        "- item\n  <div>\n  a\n  </div>\n- next",
    );
    check(
        "- item\n\n  | a | b |\n  |---|---|\n  | 1 | 2 |\n- next",
        "<ul><li><p>item</p><table><thead><tr><th>a</th><th>b</th></tr></thead><tbody>\
         <tr><td>1</td><td>2</td></tr></tbody></table></li><li><p>next</p></li></ul>",
        "- item\n  a\tb\n  1\t2\n- next",
    );
}

#[test]
fn multi_line_blocks_in_a_quote_keep_the_prefix() {
    check(
        "> ```\n> a\n> b\n> ```",
        "<blockquote><pre><code>a\nb\n</code></pre></blockquote>",
        "> a\n> b",
    );
    check(
        "> <div>\n> a\n> </div>",
        "<blockquote><p>&lt;div&gt;<br>a<br>&lt;/div&gt;</p></blockquote>",
        "> <div>\n> a\n> </div>",
    );
}

// B: HTML blocks keep their lines.

#[test]
fn an_html_block_keeps_its_line_breaks_and_drops_only_the_last() {
    check(
        "<div>\n  <b>x</b>\nline two\n</div>\n\nafter",
        "<p>&lt;div&gt;<br>  &lt;b&gt;x&lt;/b&gt;<br>line two<br>&lt;/div&gt;</p><p>after</p>",
        "<div>\n  <b>x</b>\nline two\n</div>\n\nafter",
    );
}

// ---------------------------------------------------------------- citations

/// Both outputs of a one-paragraph note are the same words.
#[track_caller]
fn check_line(markdown: &str, text: &str) {
    check(markdown, &format!("<p>{text}</p>"), text);
}

#[test]
fn citations_go_with_the_space_before_them() {
    check_line("We ship Friday [12:34].", "We ship Friday.");
    check_line("[00:01] Start of line", "Start of line");
    check_line("End [01:02]", "End");
    check_line("Two [01:02] [03:04] in a row.", "Two in a row.");
    check_line("a [01:02][03:04] b", "a b");
    check_line("[01:02][03:04] b", "b");
    check_line("Big [99:59] and [123:45] gone", "Big and gone");
    check_line(
        "word [01:02], next [03:04]: and (see [05:06]) ok",
        "word, next: and (see) ok",
    );
    // Parentheses that held nothing else go too; with words in them they stay.
    check_line("done ([01:02]) x", "done x");
    check_line("done ([01:02], [03:04]).", "done.");
    check_line("done ( [01:02] [03:04] )", "done");
    check_line("a ([01:02] Dana) b", "a (Dana) b");
    check_line("call f() and g(x) [01:02]", "call f() and g(x)");
    check_line("open ([01:02]", "open (");
    check("line [01:02]\nnext", "<p>line\nnext</p>", "line\nnext");
    check("line\n[01:02] next", "<p>line\nnext</p>", "line\nnext");
    check("a [01:02]  \nb", "<p>a<br>b</p>", "a\nb");
}

#[test]
fn what_is_not_a_citation_stays() {
    check_line(
        "[1:02] [01:99] [12:60] [1:23] [[3]] z",
        "[1:02] [01:99] [12:60] [1:23] [[3]] z",
    );
}

#[test]
fn a_link_labelled_like_a_citation_stays_a_link() {
    // Its brackets are link syntax, so the text is "01:02": there is no citation to remove.
    check(
        "[01:02](https://example.com)",
        "<p><a href=\"https://example.com\">01:02</a></p>",
        "01:02 (https://example.com)",
    );
}

#[test]
fn citations_in_code_are_kept() {
    check(
        "`[01:02]` and [01:02] end",
        "<p><code>[01:02]</code> and end</p>",
        "[01:02] and end",
    );
    check(
        "```\n[01:02]\n```\n\n    [03:04]",
        "<pre><code>[01:02]\n</code></pre><pre><code>[03:04]</code></pre>",
        "[01:02]\n\n[03:04]",
    );
    check(
        "a [01:02] `code` [03:04] b",
        "<p>a <code>code</code> b</p>",
        "a code b",
    );
}

#[test]
fn whatever_only_held_a_citation_disappears() {
    check(
        "- keep\n- [01:02]\n- also",
        "<ul><li>keep</li><li>also</li></ul>",
        "- keep\n- also",
    );
    check("[01:02]\n\nbody", "<p>body</p>", "body");
    check("# [01:02]\n\n> [03:04]\n\nb", "<p>b</p>", "b");
    check("[01:02]", "", "");
    check(
        "- [ ] [01:02]\n- [x] done [01:02]",
        "<ul><li>☑ done</li></ul>",
        "- ☑ done",
    );
    check(
        "- parent [01:02]\n  - [03:04]",
        "<ul><li>parent</li></ul>",
        "- parent",
    );
    // An item with a child is not empty.
    check(
        "- [01:02]\n  - child",
        "<ul><li><ul><li>child</li></ul></li></ul>",
        "-\n  - child",
    );
    check(
        "- a [01:02]\n  - b [03:04]\n    1. c [05:06]",
        "<ul><li>a<ul><li>b<ol><li>c</li></ol></li></ul></li></ul>",
        "- a\n  - b\n    1. c",
    );
}

#[test]
fn a_table_cell_stays_when_its_citation_goes() {
    check(
        "| a | b |\n|---|---|\n| [01:02] | x |",
        "<table><thead><tr><th>a</th><th>b</th></tr></thead><tbody>\
         <tr><td></td><td>x</td></tr></tbody></table>",
        "a\tb\n\tx",
    );
    // A row of nothing but citations goes as a whole.
    check(
        "| a | b |\n|---|---|\n| [01:02] | [03:04] |\n| 1 | 2 |",
        "<table><thead><tr><th>a</th><th>b</th></tr></thead><tbody>\
         <tr><td>1</td><td>2</td></tr></tbody></table>",
        "a\tb\n1\t2",
    );
}

#[test]
fn a_citation_inside_markup_leaves_the_space_outside_it() {
    check(
        "See [the plan [01:02]](https://e.example/p) now",
        "<p>See <a href=\"https://e.example/p\">the plan</a> now</p>",
        "See the plan (https://e.example/p) now",
    );
    check(
        "**bold[01:02]** text",
        "<p><strong>bold</strong> text</p>",
        "bold text",
    );
    check(
        "**a [01:02]**[l](https://e.example)",
        "<p><strong>a</strong> <a href=\"https://e.example\">l</a></p>",
        "a l (https://e.example)",
    );
    check(
        "**a[01:02]**`c`",
        "<p><strong>a</strong> <code>c</code></p>",
        "a c",
    );
}

#[test]
fn markup_that_only_held_a_citation_leaves_no_trace() {
    check_line("See [[01:02]](https://e.example) now", "See now");
    check_line("See[[01:02]](https://e.example)now", "See now");
    check_line("See [[01:02]](https://e.example).", "See.");
    check_line("a ![[01:02]](x.png)b", "a b");
    check_line("a[[01:02] [03:04]](https://e.example)b", "a b");
    check_line("a **[01:02]**.", "a.");
    check_line("text **[01:02]**", "text");
    check_line("**[01:02]** rest", "rest");
    check_line("*[01:02]* [03:04] end", "end");
    check("x ~~[01:02]~~\ny", "<p>x\ny</p>", "x\ny");
}

// C: two words are never joined.

#[test]
fn words_around_a_citation_stay_apart() {
    check_line("Ship it [01:02]and go", "Ship it and go");
    check_line("Text[01:02]more", "Text more");
    check(
        "text [01:02]**bold**",
        "<p>text <strong>bold</strong></p>",
        "text bold",
    );
    check(
        "**bold** [01:02]text",
        "<p><strong>bold</strong> text</p>",
        "bold text",
    );
}

// D: text the stripping did not change is left alone.

#[test]
fn spacing_elsewhere_is_untouched() {
    check_line("Prix : 5 €  net [01:02]", "Prix : 5 €  net");
    check_line("wait  ... ok , fine", "wait  ... ok , fine");
}

// ------------------------------------------------------- formats and pasteboard

const NOTE: &str = "## Plan\n\n- ship it [01:02]\n";

#[test]
fn markdown_copy_is_the_saved_text_with_citations() {
    assert_eq!(
        copy_payload(NOTE.to_owned(), CopyFormat::Markdown),
        PasteboardPayload::Plain(NOTE.to_owned())
    );
    assert_eq!(
        copy_payload(NOTE.to_owned(), CopyFormat::Rich),
        PasteboardPayload::Rich {
            html: format!("{META}<h2>Plan</h2><ul><li>ship it</li></ul>"),
            plain: "Plan\n\n- ship it".to_owned(),
        }
    );
}

/// A private pasteboard: the general one is the user's clipboard.
fn private_pasteboard() -> Retained<NSPasteboard> {
    NSPasteboard::pasteboardWithUniqueName()
}

fn read(pasteboard: &NSPasteboard) -> (Option<String>, Option<String>) {
    // SAFETY: both are constant AppKit string globals.
    let (html, plain) = unsafe { (NSPasteboardTypeHTML, NSPasteboardTypeString) };
    (
        pasteboard.stringForType(html).map(|s| s.to_string()),
        pasteboard.stringForType(plain).map(|s| s.to_string()),
    )
}

#[test]
fn the_pasteboard_holds_what_was_written_and_nothing_older() {
    let pasteboard = private_pasteboard();

    let rich = PasteboardPayload::Rich {
        html: format!("{META}<p>é ☑</p>"),
        plain: "é ☑".to_owned(),
    };
    write_to_pasteboard(&pasteboard, &rich).unwrap();
    assert_eq!(
        read(&pasteboard),
        (Some(format!("{META}<p>é ☑</p>")), Some("é ☑".to_owned()))
    );

    write_to_pasteboard(&pasteboard, &PasteboardPayload::Plain(NOTE.to_owned())).unwrap();
    assert_eq!(read(&pasteboard), (None, Some(NOTE.to_owned())));

    pasteboard.clearContents();
}

// ------------------------------------------------------------------- lookup

struct Env {
    _root: TempDir,
    store: Store,
}

impl Env {
    fn new() -> Self {
        let root = TempDir::new().unwrap();
        let audio = root.path().join("audio");
        let vault = root.path().join("vault");
        fs::create_dir_all(&audio).unwrap();
        fs::create_dir_all(&vault).unwrap();
        let store = Store::open_with_trasher(
            &root.path().join("data").join("notetaker.sqlite3"),
            &audio,
            Box::new(|_| Ok(())),
        )
        .unwrap();
        store
            .save_settings(&Settings {
                vault_path: Some(vault.to_string_lossy().into_owned()),
                ..Settings::default()
            })
            .unwrap();
        Self { _root: root, store }
    }

    fn meeting(&self, title: &str) -> String {
        self.store
            .create_meeting(Some(title), MeetingStatus::Ready)
            .unwrap()
            .id
    }

    fn run(&self, meeting_id: &str, output: &str) -> NoteSource {
        let run = self
            .store
            .save_recipe_run(&NewRecipeRun {
                meeting_id: meeting_id.to_owned(),
                recipe_id: "recipe".to_owned(),
                recipe_name: "Follow-up".to_owned(),
                output_format: RecipeFormat::Markdown,
                output: output.to_owned(),
                llm_provider: LlmProviderKind::Ollama,
                llm_model: "model".to_owned(),
            })
            .unwrap();
        NoteSource::RecipeRun { run_id: run.id }
    }
}

#[test]
fn missing_and_blank_notes_are_typed_errors() {
    let env = Env::new();
    let id = env.meeting("Weekly");

    let enhanced = resolve_note(&env.store, &id, &NoteSource::Enhanced).unwrap_err();
    assert!(
        matches!(&enhanced, AppError::NotFound(m) if m == "This meeting has no enhanced notes yet."),
        "{enhanced:?}"
    );

    env.store.save_raw_notes(&id, " \n\t\n", &[]).unwrap();
    let raw = resolve_note(&env.store, &id, &NoteSource::Raw).unwrap_err();
    assert!(
        matches!(&raw, AppError::InvalidInput(m) if m == "There are no notes to copy."),
        "{raw:?}"
    );

    let unknown = resolve_note(&env.store, "nope", &NoteSource::Raw).unwrap_err();
    assert!(matches!(unknown, AppError::NotFound(_)), "{unknown:?}");
}

#[test]
fn each_source_reads_its_own_saved_text() {
    let env = Env::new();
    let id = env.meeting("Weekly");
    env.store.save_raw_notes(&id, "mine [00:05]", &[]).unwrap();
    env.store.save_enhanced_notes(&id, "enhanced").unwrap();
    let run = env.run(&id, "recipe output");

    for (source, text, label) in [
        (NoteSource::Raw, "mine [00:05]", "My Notes"),
        (NoteSource::Enhanced, "enhanced", "Enhanced Notes"),
        (run, "recipe output", "Follow-up"),
    ] {
        let note = resolve_note(&env.store, &id, &source).unwrap();
        assert_eq!(note.text.trim_end(), text);
        assert_eq!(note.source_label, label);
        assert_eq!(note.meeting_title, "Weekly");
    }
}

#[test]
fn a_recipe_run_of_another_meeting_is_not_found() {
    let env = Env::new();
    let mine = env.meeting("Mine");
    let other = env.meeting("Other");
    let run = env.run(&other, "private to the other meeting");

    let err = resolve_note(&env.store, &mine, &run).unwrap_err();
    assert!(matches!(err, AppError::NotFound(_)), "{err:?}");
}

// ------------------------------------------------------------------- export

#[test]
fn file_names_from_awkward_titles() {
    assert_eq!(
        export_file_name("Weekly sync", "Enhanced Notes"),
        "Weekly sync - Enhanced Notes.md"
    );
    assert_eq!(
        export_file_name("../../etc: a/b?", "My Notes"),
        "etc- a-b - My Notes.md"
    );
    assert_eq!(
        export_file_name("  ...  ", "My Notes"),
        "Meeting - My Notes.md"
    );
    assert_eq!(
        export_file_name("Sync", "To: a/b"),
        "Sync - To- a-b.md",
        "a recipe name is sanitized too"
    );

    // A long title gives up its end, not the label.
    for title in ["x".repeat(300), "é".repeat(300), "word ".repeat(60)] {
        let name = export_file_name(&title, "Enhanced Notes");
        assert!(name.ends_with(" - Enhanced Notes.md"), "{name}");
        assert!(!name.contains("  "), "{name}");
        assert!(name.len() <= 103, "{name}");
    }
    let name = export_file_name("Title", &"r".repeat(300));
    assert!(
        name.starts_with("Title - rr") && name.len() <= 103,
        "{name}"
    );
}

#[test]
fn exported_markdown_ends_with_one_newline_and_keeps_citations() {
    assert_eq!(export_markdown_body("a [01:02]"), "a [01:02]\n");
    assert_eq!(export_markdown_body("a\n"), "a\n");
}

fn names(dir: &TempDir) -> Vec<String> {
    fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

#[test]
fn export_writes_only_the_chosen_file_and_replaces_all_of_it() {
    let dir = TempDir::new().unwrap();
    let dest = dir.path().join("notes.md");

    write_export(&dest, b"a much longer first version of the notes\n").unwrap();
    write_export(&dest, b"short\n").unwrap();

    assert_eq!(fs::read(&dest).unwrap(), b"short\n");
    assert_eq!(names(&dir), ["notes.md"]);
}

#[test]
fn export_into_a_missing_folder_is_a_storage_error() {
    let dir = TempDir::new().unwrap();
    let dest = dir.path().join("gone").join("notes.md");

    let err = write_export(&dest, b"text\n").unwrap_err();

    assert!(matches!(err, AppError::Storage(_)), "{err:?}");
    assert!(names(&dir).is_empty());
}
