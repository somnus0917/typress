use std::collections::HashSet;

use serde::{Deserialize, Serialize};

/// A single entry in the extracted Table of Contents.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TocItem {
    /// Heading level (`1..=4`, corresponding to `<h1>`..`<h4>`).
    pub level: u8,
    /// Deterministic unique HTML `id` attribute of the heading element.
    pub id: String,
    /// Plain-text heading label (HTML tags stripped, entities decoded).
    pub text: String,
}

/// Post-process a full HTML document returned by `typst_html::html`:
/// 1. Extracts any `<style>...</style>` blocks from `<head>` and inner HTML of `<body>`.
/// 2. Scans `<h1>`..`<h4>` elements, injecting deterministic unique `id` attributes
///    (`h-<slug>`, appending `-2`, `-3`, ... on collision) when missing.
/// 3. Wraps top-level `<math ... display="block" ...>...</math>` elements in
///    `<div class="typ-math-block">...</div>` (leaving inline `<math>` untouched and
///    avoiding double-wrapping).
/// 4. Returns `(processed_html_fragment, Vec<TocItem>)`.
pub fn process_html(raw_html: &str) -> (String, Vec<TocItem>) {
    let fragment = extract_head_styles_and_body(raw_html);
    let (with_ids, toc) = inject_heading_ids_and_extract_toc(&fragment);
    let wrapped = wrap_block_math(&with_ids);
    (wrapped, toc)
}

/// Wrap top-level `<math ... display="block" ...>...</math>` elements in
/// `<div class="typ-math-block">...</div>`.
///
/// Inline `<math>` elements (without `display="block"`) and elements already inside a
/// `typ-math-block` container are left untouched.
pub fn wrap_block_math(html: &str) -> String {
    let mut out = String::with_capacity(html.len() + 64);
    let bytes = html.as_bytes();
    let mut pos = 0;
    let mut math_block_div_depth: usize = 0;

    while pos < bytes.len() {
        let Some(rel_lt) = html[pos..].find('<') else {
            out.push_str(&html[pos..]);
            break;
        };
        let lt = pos + rel_lt;
        out.push_str(&html[pos..lt]);

        // Track opening/closing <div> tags for existing `typ-math-block` wrappers.
        if let Some((attrs_start, open_end)) = parse_open_tag_at(html, lt, "div") {
            let attrs = &html[attrs_start..open_end - 1];
            let is_self_closing = attrs.trim_end().ends_with('/');
            if !is_self_closing {
                if math_block_div_depth > 0 {
                    math_block_div_depth += 1;
                } else if has_class_token(attrs, "typ-math-block") {
                    math_block_div_depth = 1;
                }
            }
            out.push_str(&html[lt..open_end]);
            pos = open_end;
            continue;
        }

        if math_block_div_depth > 0 {
            if let Some(close_end) = parse_close_tag_at(html, lt, "div") {
                math_block_div_depth -= 1;
                out.push_str(&html[lt..close_end]);
                pos = close_end;
                continue;
            }
        }

        // Match <math ...>...</math>.
        if let Some((attrs_start, open_end)) = parse_open_tag_at(html, lt, "math") {
            let attrs = &html[attrs_start..open_end - 1];
            let is_self_closing = attrs.trim_end().ends_with('/');
            if !is_self_closing {
                if let Some(close_end) = find_matching_close_tag(html, open_end, "math") {
                    let is_block = extract_attr(attrs, "display")
                        .is_some_and(|v| v.trim().eq_ignore_ascii_case("block"));
                    if is_block && math_block_div_depth == 0 {
                        out.push_str(r#"<div class="typ-math-block">"#);
                        out.push_str(&html[lt..close_end]);
                        out.push_str("</div>");
                    } else {
                        out.push_str(&html[lt..close_end]);
                    }
                    pos = close_end;
                    continue;
                }
            }
        }

        out.push('<');
        pos = lt + 1;
    }

    out
}

/// Extract `<style>...</style>` blocks from `<head>` (if any) and concatenate with
/// the inner HTML of `<body>...</body>` (falling back to the full input if no `<body>`).
pub fn extract_head_styles_and_body(raw_html: &str) -> String {
    let mut out = String::with_capacity(raw_html.len());

    // 1. Extract <style>...</style> blocks from <head>...</head>.
    if let Some((head_inner_start, head_inner_end)) = find_tag_inner_range(raw_html, "head") {
        let head = &raw_html[head_inner_start..head_inner_end];
        let mut cursor = 0;
        while cursor < head.len() {
            let slice = &head[cursor..];
            let Some((open_start, open_end)) = find_open_tag(slice, "style") else {
                break;
            };
            let after_open = cursor + open_end;
            if let Some(close_rel) = find_close_tag(&head[after_open..], "style") {
                let block_end = after_open + close_rel.1;
                out.push_str(&head[cursor + open_start..block_end]);
                cursor = block_end;
            } else {
                break;
            }
        }
    }

    // 2. Extract inner HTML of <body>...</body>.
    if let Some((body_start, body_end)) = find_tag_inner_range(raw_html, "body") {
        out.push_str(raw_html[body_start..body_end].trim());
    } else {
        out.push_str(raw_html.trim());
    }

    out
}

/// Scan `<h1>`..`<h4>` tags, inject deterministic unique `id` attributes when missing,
/// and return `(processed_html, Vec<TocItem>)`.
pub fn inject_heading_ids_and_extract_toc(html: &str) -> (String, Vec<TocItem>) {
    let mut out = String::with_capacity(html.len() + 256);
    let mut toc = Vec::new();
    let mut used_ids: HashSet<String> = HashSet::new();

    // First pass: collect any pre-existing heading IDs so newly generated IDs never collide.
    collect_existing_heading_ids(html, &mut used_ids);

    let bytes = html.as_bytes();
    let mut pos = 0;

    while pos < bytes.len() {
        let Some(rel_lt) = html[pos..].find('<') else {
            out.push_str(&html[pos..]);
            break;
        };
        let lt = pos + rel_lt;
        out.push_str(&html[pos..lt]);

        if let Some((level, attrs_start, open_end)) = parse_heading_open_tag(html, lt) {
            let close_tag_name = match level {
                1 => "h1",
                2 => "h2",
                3 => "h3",
                4 => "h4",
                _ => unreachable!(),
            };

            if let Some((close_start_rel, close_end_rel)) =
                find_close_tag(&html[open_end..], close_tag_name)
            {
                let inner_start = open_end;
                let inner_end = open_end + close_start_rel;
                let close_end = open_end + close_end_rel;

                let attrs = &html[attrs_start..open_end - 1];
                let inner = &html[inner_start..inner_end];
                let text = extract_plain_text(inner);

                let existing_id = extract_id_attr(attrs).filter(|s| !s.is_empty());
                let (final_id, injected) = match existing_id {
                    Some(id) => {
                        used_ids.insert(id.clone());
                        (id, false)
                    }
                    None => {
                        let id = unique_heading_id(&text, &mut used_ids);
                        (id, true)
                    }
                };

                if injected {
                    out.push_str(&format!(
                        "<h{level} id=\"{}\"{attrs}>{inner}</h{level}>",
                        escape_attr(&final_id)
                    ));
                } else {
                    out.push_str(&html[lt..close_end]);
                }

                toc.push(TocItem {
                    level,
                    id: final_id,
                    text,
                });

                pos = close_end;
                continue;
            }
        }

        // Not a matched <h1>..<h4> element; emit `<` and continue.
        out.push('<');
        pos = lt + 1;
    }

    (out, toc)
}

fn collect_existing_heading_ids(html: &str, used_ids: &mut HashSet<String>) {
    let mut pos = 0;
    while pos < html.len() {
        let Some(rel_lt) = html[pos..].find('<') else {
            break;
        };
        let lt = pos + rel_lt;
        if let Some((_level, attrs_start, open_end)) = parse_heading_open_tag(html, lt) {
            let attrs = &html[attrs_start..open_end - 1];
            if let Some(id) = extract_id_attr(attrs).filter(|s| !s.is_empty()) {
                used_ids.insert(id);
            }
            pos = open_end;
        } else {
            pos = lt + 1;
        }
    }
}

/// If `html[lt..]` starts with an opening `<h1`..`<h4` tag, returns
/// `Some((level, attrs_start, open_end_exclusive))`.
fn parse_heading_open_tag(html: &str, lt: usize) -> Option<(u8, usize, usize)> {
    let rest = &html[lt..];
    let bytes = rest.as_bytes();
    if bytes.len() < 4 || bytes[0] != b'<' {
        return None;
    }
    if !matches!(bytes[1], b'h' | b'H') {
        return None;
    }
    let level = match bytes[2] {
        b'1' => 1,
        b'2' => 2,
        b'3' => 3,
        b'4' => 4,
        _ => return None,
    };
    let next = bytes[3];
    if next != b'>' && !next.is_ascii_whitespace() {
        return None;
    }

    let gt_rel = find_tag_end(rest)?;
    Some((level, lt + 3, lt + gt_rel + 1))
}

/// Find the byte index of the closing `>` of an HTML tag starting at `slice[0] == '<'`,
/// respecting single- and double-quoted attribute values.
fn find_tag_end(slice: &str) -> Option<usize> {
    let bytes = slice.as_bytes();
    let mut quote: Option<u8> = None;
    for (i, &b) in bytes.iter().enumerate().skip(1) {
        match quote {
            Some(q) => {
                if b == q {
                    quote = None;
                }
            }
            None => match b {
                b'"' | b'\'' => quote = Some(b),
                b'>' => return Some(i),
                _ => {}
            },
        }
    }
    None
}

/// Find the inner range `(inner_start, inner_end)` of the first `<tag ...>...</tag>` pair.
fn find_tag_inner_range(html: &str, tag: &str) -> Option<(usize, usize)> {
    let (_open_start, open_end) = find_open_tag(html, tag)?;
    let (close_start_rel, _close_end_rel) = find_close_tag(&html[open_end..], tag)?;
    Some((open_end, open_end + close_start_rel))
}

/// Find the first opening `<tag ...>` in `slice`, returning `(start, end_exclusive)`.
fn find_open_tag(slice: &str, tag: &str) -> Option<(usize, usize)> {
    let tag_bytes = tag.as_bytes();
    let tag_len = tag_bytes.len();
    let bytes = slice.as_bytes();
    let mut pos = 0;

    while pos < bytes.len() {
        let rel_lt = slice[pos..].find('<')?;
        let lt = pos + rel_lt;
        let after_lt = lt + 1;
        if after_lt + tag_len < bytes.len()
            && bytes[after_lt..after_lt + tag_len].eq_ignore_ascii_case(tag_bytes)
        {
            let boundary = bytes[after_lt + tag_len];
            if boundary == b'>' || boundary.is_ascii_whitespace() || boundary == b'/' {
                if let Some(gt_rel) = find_tag_end(&slice[lt..]) {
                    return Some((lt, lt + gt_rel + 1));
                }
            }
        }
        pos = lt + 1;
    }

    None
}

/// Find the first closing `</tag>` in `slice`, returning `(start, end_exclusive)`.
fn find_close_tag(slice: &str, tag: &str) -> Option<(usize, usize)> {
    let tag_bytes = tag.as_bytes();
    let tag_len = tag_bytes.len();
    let bytes = slice.as_bytes();
    let mut pos = 0;

    while pos < bytes.len() {
        let rel = slice[pos..].find("</")?;
        let start = pos + rel;
        let name_start = start + 2;
        if name_start + tag_len <= bytes.len()
            && bytes[name_start..name_start + tag_len].eq_ignore_ascii_case(tag_bytes)
        {
            let mut idx = name_start + tag_len;
            while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
                idx += 1;
            }
            if idx < bytes.len() && bytes[idx] == b'>' {
                return Some((start, idx + 1));
            }
        }
        pos = start + 2;
    }

    None
}

/// If `html[lt..]` starts with an opening `<tag ...>` (case-insensitive), returns
/// `Some((attrs_start, open_end_exclusive))`.
fn parse_open_tag_at(html: &str, lt: usize, tag: &str) -> Option<(usize, usize)> {
    let rest = &html[lt..];
    let bytes = rest.as_bytes();
    let tag_bytes = tag.as_bytes();
    let tag_len = tag_bytes.len();
    if bytes.len() < tag_len + 2 || bytes[0] != b'<' {
        return None;
    }
    if !bytes[1..1 + tag_len].eq_ignore_ascii_case(tag_bytes) {
        return None;
    }
    let boundary = bytes[1 + tag_len];
    if boundary != b'>' && !boundary.is_ascii_whitespace() && boundary != b'/' {
        return None;
    }
    let gt_rel = find_tag_end(rest)?;
    Some((lt + 1 + tag_len, lt + gt_rel + 1))
}

/// If `html[lt..]` starts with a closing `</tag>` (case-insensitive), returns `Some(close_end_exclusive)`.
fn parse_close_tag_at(html: &str, lt: usize, tag: &str) -> Option<usize> {
    let rest = &html[lt..];
    let bytes = rest.as_bytes();
    let tag_bytes = tag.as_bytes();
    let tag_len = tag_bytes.len();
    if bytes.len() < tag_len + 3 || bytes[0] != b'<' || bytes[1] != b'/' {
        return None;
    }
    if !bytes[2..2 + tag_len].eq_ignore_ascii_case(tag_bytes) {
        return None;
    }
    let mut idx = 2 + tag_len;
    while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
        idx += 1;
    }
    if idx < bytes.len() && bytes[idx] == b'>' {
        Some(lt + idx + 1)
    } else {
        None
    }
}

/// Starting immediately after an opening `<tag ...>`, find the matching closing `</tag>`,
/// accounting for any nested `<tag ...>...</tag>` elements. Returns `close_end_exclusive`.
fn find_matching_close_tag(html: &str, after_open: usize, tag: &str) -> Option<usize> {
    let mut pos = after_open;
    let mut depth: usize = 1;

    while pos < html.len() {
        let rel_lt = html[pos..].find('<')?;
        let lt = pos + rel_lt;

        if let Some(close_end) = parse_close_tag_at(html, lt, tag) {
            depth -= 1;
            if depth == 0 {
                return Some(close_end);
            }
            pos = close_end;
            continue;
        }

        if let Some((attrs_start, open_end)) = parse_open_tag_at(html, lt, tag) {
            let attrs = &html[attrs_start..open_end - 1];
            if !attrs.trim_end().ends_with('/') {
                depth += 1;
            }
            pos = open_end;
            continue;
        }

        pos = lt + 1;
    }

    None
}

fn has_class_token(attrs: &str, token: &str) -> bool {
    extract_attr(attrs, "class")
        .is_some_and(|classes| classes.split_ascii_whitespace().any(|c| c == token))
}

/// Extract the `id` attribute value from an element's raw attribute slice, if present.
fn extract_id_attr(attrs: &str) -> Option<String> {
    extract_attr(attrs, "id")
}

/// Extract an attribute's value (case-insensitive name match) from an element's raw attribute slice.
fn extract_attr(attrs: &str, target_name: &str) -> Option<String> {
    let bytes = attrs.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }

        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
        {
            i += 1;
        }
        let name = &attrs[name_start..i];

        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }

        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= bytes.len() {
                break;
            }

            let val = if bytes[i] == b'"' || bytes[i] == b'\'' {
                let q = bytes[i];
                i += 1;
                let v_start = i;
                while i < bytes.len() && bytes[i] != q {
                    i += 1;
                }
                let v = &attrs[v_start..i];
                if i < bytes.len() {
                    i += 1;
                }
                v
            } else {
                let v_start = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                &attrs[v_start..i]
            };

            if name.eq_ignore_ascii_case(target_name) {
                return Some(decode_html_entities(val));
            }
        } else if i < bytes.len() && bytes[i] == b'/' {
            i += 1;
        }
    }

    None
}

/// Convert an HTML fragment or document into normalized plain text suitable for
/// full-text search indexing and word counting.
///
/// 1. Strips complete `<style ...>...</style>` and `<script ...>...</script>` blocks
///    (case-insensitive) so CSS/JS never leaks into plain text.
/// 2. Strips HTML comments and remaining tags (preserving word boundaries across
///    block-level tags), decodes HTML entities, and collapses whitespace into single spaces.
pub fn extract_plain_text_from_html(html: &str) -> String {
    let without_blocks = strip_style_and_script_blocks(html);
    let mut stripped = String::with_capacity(without_blocks.len());
    let bytes = without_blocks.as_bytes();
    let mut pos = 0;

    while pos < bytes.len() {
        let Some(rel_lt) = without_blocks[pos..].find('<') else {
            stripped.push_str(&without_blocks[pos..]);
            break;
        };
        let lt = pos + rel_lt;
        stripped.push_str(&without_blocks[pos..lt]);

        let rest = &without_blocks[lt..];
        if let Some(after_comment) = rest.strip_prefix("<!--") {
            if let Some(end_rel) = after_comment.find("-->") {
                pos = lt + 4 + end_rel + 3;
                continue;
            } else {
                break;
            }
        }

        if let Some(gt_rel) = find_tag_end(rest) {
            let inner_tag = &without_blocks[lt + 1..lt + gt_rel];
            let trimmed = inner_tag.trim_start();
            let name_slice = trimmed.strip_prefix('/').unwrap_or(trimmed).trim_start();
            let name_end = name_slice
                .find(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
                .unwrap_or(name_slice.len());
            if is_block_tag_name(&name_slice[..name_end]) {
                stripped.push(' ');
            }
            pos = lt + gt_rel + 1;
        } else {
            // Unclosed `<...` at end of input: stop stripping cleanly.
            break;
        }
    }

    let decoded = decode_html_entities(&stripped);
    decoded.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn strip_style_and_script_blocks(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let bytes = html.as_bytes();
    let mut pos = 0;

    while pos < bytes.len() {
        let Some(rel_lt) = html[pos..].find('<') else {
            out.push_str(&html[pos..]);
            break;
        };
        let lt = pos + rel_lt;
        out.push_str(&html[pos..lt]);

        let matched = if let Some((attrs_start, open_end)) = parse_open_tag_at(html, lt, "style") {
            Some(("style", attrs_start, open_end))
        } else if let Some((attrs_start, open_end)) = parse_open_tag_at(html, lt, "script") {
            Some(("script", attrs_start, open_end))
        } else {
            None
        };

        if let Some((tag, attrs_start, open_end)) = matched {
            let attrs = &html[attrs_start..open_end - 1];
            let is_self_closing = attrs.trim_end().ends_with('/');
            out.push(' ');
            if is_self_closing {
                pos = open_end;
            } else if let Some((_close_start_rel, close_end_rel)) =
                find_close_tag(&html[open_end..], tag)
            {
                pos = open_end + close_end_rel;
            } else {
                // Unclosed <style> or <script>: consume to EOF so raw CSS/JS never leaks.
                break;
            }
            continue;
        }

        out.push('<');
        pos = lt + 1;
    }

    out
}

fn is_block_tag_name(tag: &str) -> bool {
    const BLOCK_TAGS: &[&str] = &[
        "address",
        "article",
        "aside",
        "blockquote",
        "br",
        "caption",
        "dd",
        "details",
        "div",
        "dl",
        "dt",
        "figcaption",
        "figure",
        "footer",
        "h1",
        "h2",
        "h3",
        "h4",
        "h5",
        "h6",
        "header",
        "hr",
        "li",
        "main",
        "nav",
        "ol",
        "p",
        "pre",
        "section",
        "summary",
        "table",
        "tbody",
        "td",
        "tfoot",
        "th",
        "thead",
        "tr",
        "ul",
    ];
    BLOCK_TAGS.iter().any(|&t| tag.eq_ignore_ascii_case(t))
}

/// Strip HTML tags, decode HTML entities, and normalize whitespace to produce plain text.
fn extract_plain_text(html_fragment: &str) -> String {
    let mut stripped = String::with_capacity(html_fragment.len());
    let mut in_tag = false;
    let mut quote: Option<char> = None;

    for ch in html_fragment.chars() {
        if in_tag {
            match quote {
                Some(q) if ch == q => quote = None,
                Some(_) => {}
                None if ch == '"' || ch == '\'' => quote = Some(ch),
                None if ch == '>' => in_tag = false,
                None => {}
            }
        } else if ch == '<' {
            in_tag = true;
        } else {
            stripped.push(ch);
        }
    }

    let decoded = decode_html_entities(&stripped);
    decoded.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn decode_html_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }

    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp + 1..];
        if let Some(semi) = rest.find(';') {
            let entity = &rest[..semi];
            let decoded_char = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                    u32::from_str_radix(&entity[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                }
                _ if entity.starts_with('#') => {
                    entity[1..].parse::<u32>().ok().and_then(char::from_u32)
                }
                _ => None,
            };

            if let Some(c) = decoded_char {
                out.push(c);
                rest = &rest[semi + 1..];
                continue;
            }
        }
        out.push('&');
    }
    out.push_str(rest);
    out
}

/// Generate a deterministic slug `h-<slug>` and deduplicate with `-2`, `-3`, ... on collision.
fn unique_heading_id(text: &str, used_ids: &mut HashSet<String>) -> String {
    let base = slugify_heading(text);
    if used_ids.insert(base.clone()) {
        return base;
    }

    let mut suffix = 2usize;
    loop {
        let candidate = format!("{base}-{suffix}");
        if used_ids.insert(candidate.clone()) {
            return candidate;
        }
        suffix += 1;
    }
}

pub fn slugify_heading(text: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;

    for ch in text.chars() {
        if ch.is_alphanumeric() {
            for lower in ch.to_lowercase() {
                slug.push(lower);
            }
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }

    while slug.ends_with('-') {
        slug.pop();
    }

    if slug.is_empty() {
        "h-section".to_string()
    } else {
        format!("h-{slug}")
    }
}

fn escape_attr(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_head_styles_and_body() {
        let raw = r#"<!DOCTYPE html>
<html>
  <head>
    <meta charset="utf-8">
    <style>.typ-a { color: red; }</style>
    <title>Doc</title>
  </head>
  <body>
    <h2>Hello World</h2>
    <p>Paragraph</p>
  </body>
</html>"#;

        let (processed, toc) = process_html(raw);
        assert!(processed.starts_with("<style>.typ-a { color: red; }</style>"));
        assert!(processed.contains(r#"<h2 id="h-hello-world">Hello World</h2>"#));
        assert!(!processed.contains("<!DOCTYPE"));
        assert!(!processed.contains("<body"));
        assert_eq!(
            toc,
            vec![TocItem {
                level: 2,
                id: "h-hello-world".into(),
                text: "Hello World".into(),
            }]
        );
    }

    #[test]
    fn test_duplicate_heading_ids_and_existing_id_preservation() {
        let html = r#"
<h1 id="custom-top">Top Title</h1>
<h2>Intro</h2>
<h3>Math &amp; <code>Code</code></h3>
<h2>Intro</h2>
<h2>Intro</h2>
<h4>中文标题 1.0</h4>
<h5>Ignored Level 5</h5>
"#;

        let (processed, toc) = inject_heading_ids_and_extract_toc(html);
        assert!(processed.contains(r#"<h1 id="custom-top">Top Title</h1>"#));
        assert!(processed.contains(r#"<h2 id="h-intro">Intro</h2>"#));
        assert!(processed.contains(r#"<h3 id="h-math-code">Math &amp; <code>Code</code></h3>"#));
        assert!(processed.contains(r#"<h2 id="h-intro-2">Intro</h2>"#));
        assert!(processed.contains(r#"<h2 id="h-intro-3">Intro</h2>"#));
        assert!(processed.contains(r#"<h4 id="h-中文标题-1-0">中文标题 1.0</h4>"#));
        assert!(processed.contains("<h5>Ignored Level 5</h5>"));

        assert_eq!(toc.len(), 6);
        assert_eq!(toc[0].id, "custom-top");
        assert_eq!(toc[1].id, "h-intro");
        assert_eq!(toc[2].id, "h-math-code");
        assert_eq!(toc[2].text, "Math & Code");
        assert_eq!(toc[3].id, "h-intro-2");
        assert_eq!(toc[4].id, "h-intro-3");
        assert_eq!(toc[5].id, "h-中文标题-1-0");
    }

    #[test]
    fn test_wrap_block_math_and_preserve_inline_math() {
        let raw = r#"<!DOCTYPE html>
<html>
  <body>
    <h2>Equations</h2>
    <p>Inline <math><mi>E</mi><mo>=</mo><mi>m</mi><msup><mi>c</mi><mn>2</mn></msup></math> and <math display="inline"><mi>x</mi></math>.</p>
    <math display="block"><mfrac><mn>1</mn><mn>2</mn></mfrac></math>
    <math xmlns="http://www.w3.org/1998/Math/MathML" display="block"><mi>y</mi></math>
    <div class="typ-math-block"><math display="block"><mi>z</mi></math></div>
  </body>
</html>"#;

        let (processed, toc) = process_html(raw);
        assert_eq!(toc.len(), 1);
        assert_eq!(toc[0].id, "h-equations");

        // Inline math must NOT be wrapped.
        assert!(processed.contains(
            r#"<p>Inline <math><mi>E</mi><mo>=</mo><mi>m</mi><msup><mi>c</mi><mn>2</mn></msup></math> and <math display="inline"><mi>x</mi></math>.</p>"#
        ));

        // Block math elements must be wrapped.
        assert!(processed.contains(
            r#"<div class="typ-math-block"><math display="block"><mfrac><mn>1</mn><mn>2</mn></mfrac></math></div>"#
        ));
        assert!(processed.contains(
            r#"<div class="typ-math-block"><math xmlns="http://www.w3.org/1998/Math/MathML" display="block"><mi>y</mi></math></div>"#
        ));

        // Already-wrapped block math must NOT be double-wrapped.
        assert!(!processed.contains(r#"<div class="typ-math-block"><div class="typ-math-block">"#));
        assert_eq!(processed.matches(r#"<div class="typ-math-block">"#).count(), 3);

        // Idempotent when called again.
        assert_eq!(wrap_block_math(&processed), processed);
    }

    #[test]
    fn test_extract_plain_text_from_html() {
        let html = r#"
<style type="text/css">
  .typ-code { color: red; font-weight: bold; }
  body > p { margin: 0; }
</style>
<STYLE>.upper { display: none; }</STYLE>
<script>
  const secret = "do not index";
  if (a < b && c > d) { alert("</p>"); }
</script>
<SCRIPT src="https://example.com/app.js" />
<!-- don't leak html comment -->
<h2 id="h-intro">Hello &amp; <code>Typst</code></h2>
<p>First paragraph with &quot;quotes&quot; &amp; &lt;tags&gt; &apos;ok&apos; &#x2713;.</p><p>Second&nbsp;paragraph with <math><mi>E</mi><mo>=</mo><mi>m</mi><msup><mi>c</mi><mn>2</mn></msup></math>.</p>
<div class="typ-math-block"><math display="block"><mfrac><mn>1</mn><mn>2</mn></mfrac></math></div>
<p>中文内容<br/>第二行</p>
"#;

        let plain = extract_plain_text_from_html(html);
        assert!(
            !plain.contains("typ-code")
                && !plain.contains("font-weight")
                && !plain.contains("upper")
                && !plain.contains("secret")
                && !plain.contains("alert")
                && !plain.contains("html comment"),
            "style/script/comment contents must not leak into plain text: {plain}"
        );
        assert_eq!(
            plain,
            "Hello & Typst First paragraph with \"quotes\" & <tags> 'ok' ✓. Second paragraph with E=mc2. 12 中文内容 第二行"
        );
    }
}
