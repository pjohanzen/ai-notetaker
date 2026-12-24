//! Copy and export of a meeting's notes. Owned by `export-clipboard`.
//!
//! - Markdown to semantic HTML with `pulldown-cmark` (tables, strikethrough, task lists). Raw
//!   and inline HTML become escaped text; only `http`, `https` and `mailto` links survive; images
//!   become their alt text; no `style`, `class` or `id` attributes.
//! - Plain text without Markdown syntax for the same copy.
//! - `[MM:SS]` citations removed outside code spans and fences for "Copy for Docs/Slack", kept
//!   for "Copy Markdown" and for export.
//! - One `clearContents`, then HTML and plain text on the general pasteboard together, on the
//!   main thread. If macOS refuses either, the copy fails; it never reports a success it did
//!   not have.
//! - Export through the native Save panel, opened from Rust: the web view never names a path.
//!
//! The rules are in `docs/swarm/phase3.5/PLAN.md` ("Copy rules").

pub mod commands;
mod markdown;
mod pasteboard;

#[cfg(test)]
mod qa4_tests;
#[cfg(test)]
mod qa_tests;
#[cfg(test)]
mod tests;
