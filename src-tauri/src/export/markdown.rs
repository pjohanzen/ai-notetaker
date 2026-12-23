//! Markdown to semantic HTML and plain text, with `[MM:SS]` citation stripping for rich copy.
//!
//! The HTML is written here, from parser events, so nothing the notes contain can add markup:
//! raw HTML becomes escaped text, only `http`, `https` and `mailto` links keep an `href`, images
//! become their alt text, and no `style`, `class`, `id` or `align` attribute is ever written.

use std::fmt::Write as _;

use pulldown_cmark::{CowStr, Event, LinkType, Options, Parser, Tag, TagEnd, TextMergeStream};

/// Rendered output for `CopyFormat::Rich`: an HTML fragment and plain text from the same events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RichCopy {
    pub html: String,
    pub plain: String,
}

/// Converts Markdown to HTML and plain text for "Copy for Docs/Slack", without `[MM:SS]`
/// citations (they are kept inside inline code and code blocks).
pub(crate) fn render_rich(markdown: &str) -> RichCopy {
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    // `[` and `]` split text events, so merge them or citations would be missed.
    let events: Vec<Event<'_>> = TextMergeStream::new(Parser::new_ext(markdown, options)).collect();
    let events = clean_citations(&events);
    RichCopy {
        html: events_to_html(&events),
        plain: events_to_plain(&events),
    }
}

// ------------------------------------------------------------------ citations

fn is_horiz_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t')
}

fn is_inline_tag(tag: &Tag<'_>) -> bool {
    matches!(
        tag,
        Tag::Emphasis | Tag::Strong | Tag::Strikethrough | Tag::Link { .. } | Tag::Image { .. }
    )
}

fn is_inline_end(end: &TagEnd) -> bool {
    matches!(
        end,
        TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough | TagEnd::Link | TagEnd::Image
    )
}

/// What stands before a citation, once the whitespace in front of it is set aside.
#[derive(Clone, Copy)]
enum Before {
    LineStart,
    Char(char),
}

/// What follows a citation, once the whitespace behind it is set aside.
#[derive(Clone, Copy)]
enum After {
    Boundary,
    Char(char),
}

/// One open block or inline element while citations are removed, so one left with nothing but
/// whitespace after a removal can be dropped whole.
struct Frame<'a> {
    start: Option<Tag<'a>>,
    events: Vec<Event<'a>>,
    has_content: bool,
    stripped_citation: bool,
}

impl<'a> Frame<'a> {
    fn new(start: Option<Tag<'a>>) -> Self {
        Self {
            start,
            events: Vec::new(),
            has_content: false,
            stripped_citation: false,
        }
    }
}

/// Removes `[MM:SS]` citations from text outside inline code and code blocks, and drops a list
/// item, paragraph, heading, quote, list or table row that the removal left empty.
fn clean_citations<'a>(events: &[Event<'a>]) -> Vec<Event<'a>> {
    let mut stack: Vec<Frame<'a>> = vec![Frame::new(None)];
    let mut code_depth = 0usize;
    let mut before = Before::LineStart;
    // Set when a removal settled the space itself, so the next text must not bring its own.
    let mut trim_next = false;
    // Set when the space a removal needs belongs after the markup that is about to close.
    let mut space_next = false;

    for (index, event) in events.iter().enumerate() {
        if space_next && !matches!(event, Event::End(end) if is_inline_end(end)) {
            space_next = false;
            before = Before::Char(' ');
            if let Some(frame) = stack.last_mut() {
                frame.events.push(Event::Text(CowStr::Borrowed(" ")));
            }
        }
        let carries_trim = match event {
            Event::Text(_) => true,
            Event::Start(tag) => is_inline_tag(tag),
            Event::End(end) => is_inline_end(end),
            _ => false,
        };
        let pending_trim = trim_next;
        if !carries_trim {
            trim_next = false;
        }
        match event {
            Event::Start(tag) => {
                if matches!(tag, Tag::CodeBlock(_)) {
                    code_depth += 1;
                }
                if !is_inline_tag(tag) {
                    before = Before::LineStart;
                }
                stack.push(Frame::new(Some(tag.clone())));
            }
            Event::End(end) => {
                if matches!(end, TagEnd::CodeBlock) {
                    code_depth = code_depth.saturating_sub(1);
                }
                if !is_inline_end(end) {
                    before = Before::LineStart;
                }
                close_frame(&mut stack, *end);
            }
            Event::Text(text) => {
                trim_next = false;
                let body: &str = if pending_trim {
                    text.trim_start_matches(is_horiz_space)
                } else {
                    text
                };
                let stripped = (code_depth == 0).then(|| strip_text(body, before, events, index));
                if stripped.as_ref().is_some_and(|s| s.trim_previous) {
                    trim_previous_text(&mut stack);
                }
                let Some(frame) = stack.last_mut() else {
                    continue;
                };
                let Some(stripped) = stripped else {
                    frame.has_content |= !text.is_empty();
                    before = after_text(text, before);
                    frame.events.push(event.clone());
                    continue;
                };
                if !stripped.removed && body.len() == text.len() {
                    // Untouched: keep it exactly as it was.
                    frame.has_content |= text.chars().any(|ch| !ch.is_whitespace());
                    before = after_text(text, before);
                    frame.events.push(event.clone());
                    continue;
                }
                trim_next = stripped.trim_next;
                space_next = stripped.space_next;
                frame.stripped_citation |= stripped.removed;
                if !stripped.text.is_empty() {
                    frame.has_content |= stripped.text.chars().any(|ch| !ch.is_whitespace());
                    before = after_text(&stripped.text, before);
                    frame
                        .events
                        .push(Event::Text(CowStr::Boxed(stripped.text.into_boxed_str())));
                }
            }
            Event::Code(_) => {
                if let Some(frame) = stack.last_mut() {
                    frame.has_content = true;
                    frame.events.push(event.clone());
                }
                before = Before::Char('x');
            }
            Event::Html(html) | Event::InlineHtml(html) => {
                if let Some(frame) = stack.last_mut() {
                    if html.chars().any(|ch| !ch.is_whitespace()) {
                        frame.has_content = true;
                        before = Before::Char('x');
                    }
                    frame.events.push(event.clone());
                }
            }
            Event::SoftBreak | Event::HardBreak => {
                before = Before::LineStart;
                if let Some(frame) = stack.last_mut() {
                    frame.events.push(event.clone());
                }
            }
            Event::Rule => {
                before = Before::LineStart;
                if let Some(frame) = stack.last_mut() {
                    frame.has_content = true;
                    frame.events.push(event.clone());
                }
            }
            Event::TaskListMarker(_) => {
                // The marker alone is not content: an item that held only a citation goes.
                before = Before::LineStart;
                if let Some(frame) = stack.last_mut() {
                    frame.events.push(event.clone());
                }
            }
            other => {
                if let Some(frame) = stack.last_mut() {
                    frame.has_content = true;
                    frame.events.push(other.clone());
                }
            }
        }
    }

    stack
        .into_iter()
        .next()
        .map(|root| root.events)
        .unwrap_or_default()
}

/// Drops the space an earlier text left in front of a citation that stood in markup of its
/// own, as in `a **[01:02]**.`
fn trim_previous_text(stack: &mut [Frame<'_>]) {
    for frame in stack.iter_mut().rev() {
        for event in frame.events.iter_mut().rev() {
            match event {
                Event::Start(tag) if is_inline_tag(tag) => {}
                Event::End(end) if is_inline_end(end) => {}
                Event::Text(text) => {
                    let kept: Box<str> = text.trim_end_matches(is_horiz_space).into();
                    *text = CowStr::Boxed(kept);
                    return;
                }
                _ => return,
            }
        }
        if !frame.start.as_ref().is_some_and(is_inline_tag) {
            return;
        }
    }
}

/// Closes the innermost element: keeps it, or drops it when a citation was its only content.
fn close_frame<'a>(stack: &mut Vec<Frame<'a>>, end: TagEnd) {
    if stack.len() < 2 {
        return;
    }
    let Some(frame) = stack.pop() else {
        return;
    };
    let Some(parent) = stack.last_mut() else {
        return;
    };
    let emptied = frame.stripped_citation && !frame.has_content;
    if emptied && matches!(end, TagEnd::TableCell) {
        // A cell stays, empty, so the columns of its row keep their places.
        parent.stripped_citation = true;
        if let Some(start) = frame.start {
            parent.events.push(Event::Start(start));
            parent.events.push(Event::End(end));
        }
        return;
    }
    let droppable = matches!(
        end,
        TagEnd::Paragraph
            | TagEnd::Item
            | TagEnd::Heading(_)
            | TagEnd::BlockQuote(_)
            | TagEnd::List(_)
            | TagEnd::TableRow
            | TagEnd::Strong
            | TagEnd::Emphasis
            | TagEnd::Strikethrough
            | TagEnd::Link
    );
    if emptied && droppable {
        parent.stripped_citation = true;
        return;
    }
    parent.has_content |= frame.has_content;
    parent.stripped_citation |= frame.stripped_citation;
    if let Some(start) = frame.start {
        parent.events.push(Event::Start(start));
    }
    parent.events.extend(frame.events);
    parent.events.push(Event::End(end));
}

/// What precedes whatever comes after `text`.
fn after_text(text: &str, previous: Before) -> Before {
    match text.chars().next_back() {
        None => previous,
        Some('\n') => Before::LineStart,
        Some(ch) => Before::Char(ch),
    }
}

/// Matches `[MM:SS]` at `start`: two or more digits of minutes, seconds `00` to `59`.
fn match_citation_at(bytes: &[u8], start: usize) -> Option<usize> {
    if bytes.get(start) != Some(&b'[') {
        return None;
    }
    let mut i = start + 1;
    let digits_start = i;
    while bytes.get(i).is_some_and(u8::is_ascii_digit) {
        i += 1;
    }
    if i - digits_start < 2 || bytes.get(i) != Some(&b':') {
        return None;
    }
    i += 1;
    let tens = *bytes.get(i)?;
    let ones = *bytes.get(i + 1)?;
    if !tens.is_ascii_digit() || !ones.is_ascii_digit() || tens > b'5' {
        return None;
    }
    (bytes.get(i + 2) == Some(&b']')).then_some(i + 3)
}

/// Matches parentheses that hold nothing but citations, as in `([01:02], [03:04])`: they go
/// with them.
fn match_citation_group_at(bytes: &[u8], start: usize) -> Option<usize> {
    if bytes.get(start) != Some(&b'(') {
        return None;
    }
    let skip = |mut i: usize, also: &[u8]| {
        while bytes
            .get(i)
            .is_some_and(|b| matches!(b, b' ' | b'\t') || also.contains(b))
        {
            i += 1;
        }
        i
    };
    let mut i = match_citation_at(bytes, skip(start + 1, b""))?;
    loop {
        if let Some(b')') = bytes.get(skip(i, b"")) {
            return Some(skip(i, b"") + 1);
        }
        i = match_citation_at(bytes, skip(i, b",;"))?;
    }
}

struct Stripped {
    text: String,
    removed: bool,
    /// The next text must lose its leading spaces.
    trim_next: bool,
    /// The previous text must lose its trailing spaces.
    trim_previous: bool,
    /// A space is owed after the inline markup that closes here.
    space_next: bool,
}

/// Removes the citations in one text event. The spaces are tidied only where one was removed:
/// the whitespace in front of it goes, and so does the whitespace behind it when it opened a
/// line; otherwise one space stays, unless the text after it is `. , ; : ! ?` or `)`, or ends
/// the line. Two words are never joined: a citation between them leaves a space. When the
/// citation ends its text, the rest of the line is in later events, so part of the tidying is
/// passed back to the caller.
fn strip_text(text: &str, before: Before, events: &[Event<'_>], index: usize) -> Stripped {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut removed = false;
    let mut trim_next = false;
    let mut trim_previous = false;
    let mut space_next = false;
    let mut segment = 0;
    let mut i = 0;

    while i < bytes.len() {
        let Some(end) = match_citation_at(bytes, i).or_else(|| match_citation_group_at(bytes, i))
        else {
            i += 1;
            continue;
        };
        out.push_str(&text[segment..i]);
        removed = true;

        let kept = out.trim_end_matches(is_horiz_space).len();
        let space_before = kept < out.len();
        out.truncate(kept);
        let left = match out.chars().next_back() {
            None => before,
            Some('\n') => Before::LineStart,
            Some(ch) => Before::Char(ch),
        };

        let mut j = end;
        while j < bytes.len() && is_horiz_space(char::from(bytes[j])) {
            j += 1;
        }
        let mut space_after = j > end;
        let mut ahead = None;
        let right = match text[j..].chars().next() {
            Some('\n') => After::Boundary,
            Some(ch) => After::Char(ch),
            None => {
                let found = look_ahead(events, index);
                space_after |= found.leading_space;
                let after = found.after;
                ahead = Some(found);
                after
            }
        };

        let spaced_left = matches!(left, Before::Char(ch) if ch.is_whitespace());
        let hugs_left = match right {
            After::Boundary => true,
            After::Char(ch) => is_closing_punctuation(ch),
        };
        trim_previous |= out.is_empty() && spaced_left && hugs_left;

        let separate = needs_separator(left, right, space_before, space_after);
        match ahead {
            Some(ahead) if ahead.is_text => {
                if spaced_left || hugs_left || matches!(left, Before::LineStart) {
                    trim_next = true;
                } else if !ahead.leading_space && separate {
                    // Otherwise the next text's own space separates the words.
                    if ahead.closes {
                        space_next = true;
                    } else {
                        out.push(' ');
                    }
                }
            }
            Some(ahead) if ahead.closes && separate => space_next = true,
            _ if separate => out.push(' '),
            _ => {}
        }
        i = j;
        segment = j;
    }
    out.push_str(&text[segment..]);
    Stripped {
        text: out,
        removed,
        trim_next,
        trim_previous,
        space_next,
    }
}

fn is_closing_punctuation(ch: char) -> bool {
    matches!(ch, '.' | ',' | ';' | ':' | '!' | '?' | ')')
}

fn needs_separator(left: Before, right: After, space_before: bool, space_after: bool) -> bool {
    let (Before::Char(l), After::Char(r)) = (left, right) else {
        return false;
    };
    if l.is_whitespace() || l == '(' || is_closing_punctuation(r) {
        return false;
    }
    space_before || space_after || (l.is_alphanumeric() && r.is_alphanumeric())
}

struct Ahead {
    after: After,
    /// The next text starts with spaces.
    leading_space: bool,
    /// What was found is a text event, which the caller may need to trim.
    is_text: bool,
    /// Inline markup closes right after the text.
    closes: bool,
}

/// What follows the end of a text event, looking through the inline markup around it.
fn look_ahead(events: &[Event<'_>], index: usize) -> Ahead {
    let boundary = Ahead {
        after: After::Boundary,
        leading_space: false,
        is_text: false,
        closes: matches!(events.get(index + 1), Some(Event::End(end)) if is_inline_end(end)),
    };
    for event in events.iter().skip(index + 1) {
        match event {
            Event::Start(tag) if is_inline_tag(tag) => {}
            Event::End(end) if is_inline_end(end) => {}
            Event::Text(text) => {
                let lead = text.trim_start_matches(is_horiz_space);
                let leading_space = lead.len() != text.len();
                return match lead.chars().next() {
                    Some('\n') | None => Ahead {
                        leading_space,
                        ..boundary
                    },
                    Some(ch) => Ahead {
                        after: After::Char(ch),
                        leading_space,
                        is_text: true,
                        ..boundary
                    },
                };
            }
            Event::Code(_) | Event::Html(_) | Event::InlineHtml(_) => {
                return Ahead {
                    after: After::Char('x'),
                    ..boundary
                };
            }
            _ => return boundary,
        }
    }
    boundary
}

// ----------------------------------------------------------------------- HTML

/// Escapes `&`, `<`, `>`, `"` and `'`, for text and for attribute values.
fn push_escaped_html(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
}

/// The address a link may keep: only `http:`, `https:` and `mailto:`, the scheme matched
/// without case after trimming. A control character anywhere, or whitespace inside the scheme,
/// rejects the address.
pub(crate) fn sanitize_href(link_type: LinkType, dest_url: &str) -> Option<String> {
    if dest_url.chars().any(char::is_control) {
        return None;
    }
    let trimmed = dest_url.trim();
    if trimmed.is_empty() {
        return None;
    }
    if link_type == LinkType::Email {
        return (!trimmed.chars().any(char::is_whitespace)).then(|| format!("mailto:{trimmed}"));
    }
    let (scheme, _) = trimmed.split_once(':')?;
    match scheme.to_ascii_lowercase().as_str() {
        "http" | "https" | "mailto" => Some(trimmed.to_owned()),
        _ => None,
    }
}

/// Writes the lines of an HTML block as escaped text with a `<br>` between them. Each line
/// arrives as its own event with its newline: the newline is held back until more text follows,
/// so the block ends without a trailing break.
fn push_html_block_text(out: &mut String, pending_breaks: &mut usize, html: &str) {
    for line in html.split_inclusive('\n') {
        let (body, ends_line) = match line.strip_suffix('\n') {
            Some(body) => (body, true),
            None => (line, false),
        };
        if !body.is_empty() {
            for _ in 0..*pending_breaks {
                out.push_str("<br>");
            }
            *pending_breaks = 0;
            push_escaped_html(out, body);
        }
        if ends_line {
            *pending_breaks += 1;
        }
    }
}

fn events_to_html(events: &[Event<'_>]) -> String {
    let mut out = String::from("<meta charset=\"utf-8\">");
    let mut links: Vec<bool> = Vec::new();
    let mut image_depth = 0usize;
    let mut in_table_head = false;
    let mut in_table_body = false;
    let mut pending_breaks = 0usize;

    for event in events {
        match event {
            Event::Start(tag) => {
                if image_depth > 0 {
                    if matches!(tag, Tag::Image { .. }) {
                        image_depth += 1;
                    }
                    continue;
                }
                match tag {
                    Tag::Paragraph => out.push_str("<p>"),
                    Tag::Heading { level, .. } => {
                        let _ = write!(out, "<{level}>");
                    }
                    Tag::BlockQuote(_) => out.push_str("<blockquote>"),
                    Tag::CodeBlock(_) => out.push_str("<pre><code>"),
                    Tag::HtmlBlock => {
                        pending_breaks = 0;
                        out.push_str("<p>");
                    }
                    Tag::List(None) => out.push_str("<ul>"),
                    Tag::List(Some(1)) => out.push_str("<ol>"),
                    Tag::List(Some(start)) => {
                        let _ = write!(out, "<ol start=\"{start}\">");
                    }
                    Tag::Item => out.push_str("<li>"),
                    Tag::Table(_) => {
                        in_table_head = false;
                        in_table_body = false;
                        out.push_str("<table>");
                    }
                    Tag::TableHead => {
                        in_table_head = true;
                        out.push_str("<thead><tr>");
                    }
                    Tag::TableRow => {
                        if !in_table_body {
                            in_table_body = true;
                            out.push_str("<tbody>");
                        }
                        out.push_str("<tr>");
                    }
                    Tag::TableCell => out.push_str(if in_table_head { "<th>" } else { "<td>" }),
                    Tag::Strong => out.push_str("<strong>"),
                    Tag::Emphasis => out.push_str("<em>"),
                    Tag::Strikethrough => out.push_str("<del>"),
                    Tag::Link {
                        link_type,
                        dest_url,
                        ..
                    } => match sanitize_href(*link_type, dest_url) {
                        Some(href) => {
                            out.push_str("<a href=\"");
                            push_escaped_html(&mut out, &href);
                            out.push_str("\">");
                            links.push(true);
                        }
                        None => links.push(false),
                    },
                    Tag::Image { .. } => image_depth += 1,
                    _ => {}
                }
            }
            Event::End(end) => {
                if image_depth > 0 {
                    if matches!(end, TagEnd::Image) {
                        image_depth -= 1;
                    }
                    continue;
                }
                match end {
                    TagEnd::Paragraph => out.push_str("</p>"),
                    TagEnd::Heading(level) => {
                        let _ = write!(out, "</{level}>");
                    }
                    TagEnd::BlockQuote(_) => out.push_str("</blockquote>"),
                    TagEnd::CodeBlock => out.push_str("</code></pre>"),
                    TagEnd::HtmlBlock => {
                        pending_breaks = 0;
                        out.push_str("</p>");
                    }
                    TagEnd::List(false) => out.push_str("</ul>"),
                    TagEnd::List(true) => out.push_str("</ol>"),
                    TagEnd::Item => out.push_str("</li>"),
                    TagEnd::Table => {
                        if in_table_body {
                            out.push_str("</tbody>");
                            in_table_body = false;
                        }
                        out.push_str("</table>");
                    }
                    TagEnd::TableHead => {
                        out.push_str("</tr></thead>");
                        in_table_head = false;
                    }
                    TagEnd::TableRow => out.push_str("</tr>"),
                    TagEnd::TableCell => {
                        out.push_str(if in_table_head { "</th>" } else { "</td>" });
                    }
                    TagEnd::Strong => out.push_str("</strong>"),
                    TagEnd::Emphasis => out.push_str("</em>"),
                    TagEnd::Strikethrough => out.push_str("</del>"),
                    TagEnd::Link if links.pop() == Some(true) => out.push_str("</a>"),
                    _ => {}
                }
            }
            Event::Text(text) => push_escaped_html(&mut out, text),
            Event::Code(code) => {
                if image_depth > 0 {
                    push_escaped_html(&mut out, code);
                } else {
                    out.push_str("<code>");
                    push_escaped_html(&mut out, code);
                    out.push_str("</code>");
                }
            }
            Event::Html(html) => push_html_block_text(&mut out, &mut pending_breaks, html),
            Event::InlineHtml(html) => push_escaped_html(&mut out, html),
            Event::SoftBreak => out.push('\n'),
            Event::HardBreak => out.push_str("<br>"),
            Event::Rule => out.push_str("<hr>"),
            Event::TaskListMarker(checked) => out.push_str(if *checked { "☑ " } else { "☐ " }),
            _ => {}
        }
    }
    out
}

// ----------------------------------------------------------------- plain text

#[derive(Clone, Copy, PartialEq, Eq)]
enum Container {
    Quote,
    /// Lines after the first of an item sit two spaces in.
    Item,
}

struct PendingLink {
    href: Option<String>,
    raw_dest: String,
    text: String,
}

/// Writes plain text line by line. The prefix of every line (`> ` for a quote, two spaces for a
/// list item) is written when the line gets its first character, so each line of a code block
/// or an HTML block inside a list or a quote carries it.
struct PlainWriter {
    out: String,
    containers: Vec<Container>,
    /// Per open list: `None` for bullets, the next number for a numbered list.
    lists: Vec<Option<u64>>,
    links: Vec<PendingLink>,
    /// A line has been started and not yet ended.
    line_open: bool,
    /// Nothing but a marker (or nothing at all) stands where the next block would go.
    at_block_start: bool,
    table_rows: usize,
    table_cell: usize,
}

impl PlainWriter {
    fn new() -> Self {
        Self {
            out: String::new(),
            containers: Vec::new(),
            lists: Vec::new(),
            links: Vec::new(),
            line_open: false,
            at_block_start: true,
            table_rows: 0,
            table_cell: 0,
        }
    }

    fn prefix(&self) -> String {
        self.containers
            .iter()
            .map(|container| match container {
                Container::Quote => "> ",
                Container::Item => "  ",
            })
            .collect()
    }

    fn end_line(&mut self) {
        if self.line_open {
            self.out.push('\n');
            self.line_open = false;
        }
    }

    /// Starts a block on its own line: after a blank line, except inside a list item, where
    /// the next line is enough. A block that opens an item stays on the marker's line.
    fn begin_block(&mut self) {
        if self.at_block_start {
            return;
        }
        self.end_line();
        if self.containers.last() != Some(&Container::Item) {
            let blank = self.prefix();
            self.out.push_str(blank.trim_end());
            self.out.push('\n');
        }
        self.at_block_start = true;
    }

    /// Writes text, to the link being read when there is one.
    fn write(&mut self, text: &str) {
        match self.links.last_mut() {
            Some(link) => link.text.push_str(text),
            None => self.write_raw(text),
        }
    }

    fn write_raw(&mut self, text: &str) {
        for ch in text.chars() {
            if ch == '\n' {
                if !self.line_open {
                    let blank = self.prefix();
                    self.out.push_str(blank.trim_end());
                }
                self.out.push('\n');
                self.line_open = false;
                continue;
            }
            if !self.line_open {
                let prefix = self.prefix();
                self.out.push_str(&prefix);
                self.line_open = true;
            }
            self.out.push(ch);
        }
        if !text.is_empty() {
            self.at_block_start = false;
        }
    }

    fn start_item(&mut self) {
        // An item with no text of its own, only a nested list: the child takes the next line.
        if self.at_block_start && self.line_open && self.containers.last() == Some(&Container::Item)
        {
            self.out.truncate(self.out.trim_end_matches(' ').len());
            self.end_line();
        }
        let continuing = self.at_block_start && self.line_open;
        if !continuing {
            self.end_line();
            let prefix = self.prefix();
            self.out.push_str(&prefix);
        }
        match self.lists.last_mut() {
            Some(Some(number)) => {
                let _ = write!(self.out, "{number}. ");
                *number += 1;
            }
            _ => self.out.push_str("- "),
        }
        self.line_open = true;
        self.containers.push(Container::Item);
        self.at_block_start = true;
    }

    fn start(&mut self, tag: &Tag<'_>) {
        match tag {
            Tag::Paragraph | Tag::Heading { .. } | Tag::CodeBlock(_) | Tag::HtmlBlock => {
                self.begin_block();
            }
            Tag::BlockQuote(_) => {
                let continuing = self.at_block_start && self.line_open;
                self.begin_block();
                self.containers.push(Container::Quote);
                if continuing {
                    self.out.push_str("> ");
                }
            }
            Tag::List(start) => {
                self.begin_block();
                self.lists.push(*start);
            }
            Tag::Item => self.start_item(),
            Tag::Table(_) => {
                self.begin_block();
                self.table_rows = 0;
            }
            Tag::TableHead | Tag::TableRow => {
                if self.table_rows > 0 {
                    self.end_line();
                }
                self.table_rows += 1;
                self.table_cell = 0;
            }
            Tag::TableCell => {
                if self.table_cell > 0 {
                    self.write_raw("\t");
                }
                self.table_cell += 1;
            }
            Tag::Link {
                link_type,
                dest_url,
                ..
            } => self.links.push(PendingLink {
                href: sanitize_href(*link_type, dest_url),
                raw_dest: dest_url.to_string(),
                text: String::new(),
            }),
            _ => {}
        }
    }

    fn end(&mut self, end: TagEnd) {
        match end {
            TagEnd::List(_) => {
                self.lists.pop();
                self.at_block_start = false;
            }
            TagEnd::Item => {
                if self.containers.last() == Some(&Container::Item) {
                    self.containers.pop();
                }
                self.at_block_start = false;
            }
            TagEnd::BlockQuote(_) => {
                if self.containers.last() == Some(&Container::Quote) {
                    self.containers.pop();
                }
                self.at_block_start = false;
            }
            TagEnd::Paragraph
            | TagEnd::Heading(_)
            | TagEnd::CodeBlock
            | TagEnd::HtmlBlock
            | TagEnd::Table => self.at_block_start = false,
            TagEnd::Link => {
                if let Some(link) = self.links.pop() {
                    self.write(&link.text);
                    if let Some(href) = link.href {
                        let shown = link.text.trim();
                        if shown != href && shown != link.raw_dest {
                            self.write(" (");
                            self.write(&href);
                            self.write(")");
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn task_marker(&mut self, checked: bool) {
        // The marker opens the item's text: what follows stays on its line.
        let at_block_start = self.at_block_start;
        self.write_raw(if checked { "☑ " } else { "☐ " });
        self.at_block_start = at_block_start;
    }

    fn finish(mut self) -> String {
        while self.out.ends_with('\n') {
            self.out.pop();
        }
        self.out
    }
}

fn events_to_plain(events: &[Event<'_>]) -> String {
    let mut writer = PlainWriter::new();
    for event in events {
        match event {
            Event::Start(tag) => writer.start(tag),
            Event::End(end) => writer.end(*end),
            Event::Text(text) | Event::Code(text) | Event::Html(text) | Event::InlineHtml(text) => {
                writer.write(text)
            }
            Event::SoftBreak | Event::HardBreak => writer.write("\n"),
            Event::Rule => {
                writer.begin_block();
                writer.write("---");
                writer.at_block_start = false;
            }
            Event::TaskListMarker(checked) => writer.task_marker(*checked),
            _ => {}
        }
    }
    writer.finish()
}
