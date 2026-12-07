//! Outgoing mail: the text an agent or the user writes, made into a clean
//! e-mail. The text is plain with a little markdown (blank lines between
//! paragraphs, `- ` and `1. ` lists, `**bold**`, `*italic*`, `[text](url)`);
//! [`to_html`] makes restrained HTML of it and [`to_plain`] the text part.
//!
//! The words are never changed, only how they are laid out. Every style is
//! inline: a reply written by Outlook carries a style sheet that takes the
//! space between paragraphs away (`P {margin-top:0;margin-bottom:0;}`), and
//! inline styles win over it.

/// The font of the text pidge writes: the one Outlook writes with, then
/// what every system has.
const FONT: &str = "font-family:Aptos,Calibri,'Segoe UI',Helvetica,Arial,sans-serif;font-size:11pt;line-height:1.4;color:#1f1f1f";
const P: &str = "margin:0 0 12px 0";
const LIST: &str = "margin:0 0 12px 0;padding-left:24px";
const LI: &str = "margin:0 0 4px 0";

/// One block of the text.
#[derive(Debug, PartialEq)]
enum Block {
    /// Lines of one paragraph.
    Para(Vec<String>),
    /// A heading line (`# x`), written as a bold line.
    Heading(String),
    /// A list: ordered or not, its items (each its lines).
    List(bool, Vec<Vec<String>>),
}

/// `- x`, `* x`, `• x` → (false, "x"); `1. x`, `1) x` → (true, "x").
fn list_item(line: &str) -> Option<(bool, &str)> {
    let t = line.trim_start();
    for b in ["- ", "* ", "• ", "– "] {
        if let Some(rest) = t.strip_prefix(b) {
            return Some((false, rest));
        }
    }
    let digits = t.chars().take_while(char::is_ascii_digit).count();
    if (1..=3).contains(&digits) {
        let rest = &t[digits..];
        if let Some(r) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            return Some((true, r));
        }
    }
    None
}

fn heading(line: &str) -> Option<&str> {
    let t = line.trim_start();
    let hashes = t.chars().take_while(|c| *c == '#').count();
    if (1..=6).contains(&hashes) {
        return t[hashes..].strip_prefix(' ').map(str::trim);
    }
    None
}

fn blocks(text: &str) -> Vec<Block> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = Vec::new();
    for chunk in text.split("\n\n") {
        let lines: Vec<&str> = chunk.trim_matches('\n').split('\n').collect();
        if lines.iter().all(|l| l.trim().is_empty()) {
            continue;
        }
        let mut para: Vec<String> = Vec::new();
        let flush = |para: &mut Vec<String>, out: &mut Vec<Block>| {
            if !para.is_empty() {
                out.push(Block::Para(std::mem::take(para)));
            }
        };
        // A numbered line is a list item only next to another one: "12.
        // december passar" on its own is a sentence.
        let numbered: Vec<bool> = lines
            .iter()
            .map(|l| list_item(l).is_some_and(|(o, _)| o))
            .collect();
        for (n, line) in lines.iter().copied().enumerate() {
            let item = list_item(line).filter(|(ordered, _)| {
                !ordered
                    || (n > 0 && numbered[n - 1])
                    || numbered.get(n + 1).copied().unwrap_or(false)
            });
            if let Some(h) = heading(line) {
                flush(&mut para, &mut out);
                out.push(Block::Heading(h.to_string()));
            } else if let Some((ordered, item)) = item {
                flush(&mut para, &mut out);
                match out.last_mut() {
                    Some(Block::List(o, items)) if *o == ordered => {
                        items.push(vec![item.to_string()]);
                    }
                    _ => out.push(Block::List(ordered, vec![vec![item.to_string()]])),
                }
            } else if line.starts_with([' ', '\t'])
                && para.is_empty()
                && let Some(Block::List(_, items)) = out.last_mut()
                && let Some(last) = items.last_mut()
            {
                // An indented line goes on with the item above it.
                last.push(line.trim().to_string());
            } else {
                para.push(line.trim_end().to_string());
            }
        }
        flush(&mut para, &mut out);
        // A list with blank lines between its items is one list.
        if let [.., Block::List(a, _), Block::List(b, _)] = out.as_slice()
            && a == b
            && let Some(Block::List(_, items)) = out.pop()
            && let Some(Block::List(_, prev)) = out.last_mut()
        {
            prev.extend(items);
        }
    }
    out
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Find the closing `marker` for an opening at `from`, on text that is not
/// empty and does not start or end with a space.
fn closing(s: &str, from: usize, marker: &str) -> Option<usize> {
    let rest = &s[from..];
    if rest.is_empty() || rest.starts_with(char::is_whitespace) || rest.starts_with(marker) {
        return None;
    }
    let end = rest.find(marker)?;
    let inner = &rest[..end];
    if inner.ends_with(char::is_whitespace) || inner.is_empty() {
        return None;
    }
    Some(from + end)
}

fn is_link(url: &str) -> bool {
    (url.starts_with("https://") || url.starts_with("http://") || url.starts_with("mailto:"))
        && !url.contains(char::is_whitespace)
}

/// Inline markdown in one line, as HTML (escaped).
fn inline_html(s: &str) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < s.len() {
        let rest = &s[i..];
        if rest.starts_with("**")
            && let Some(end) = closing(s, i + 2, "**")
        {
            out.push_str(&format!("<strong>{}</strong>", inline_html(&s[i + 2..end])));
            i = end + 2;
            continue;
        }
        if rest.starts_with('*')
            && !rest.starts_with("**")
            && (i == 0 || s[..i].ends_with(|c: char| c.is_whitespace() || "([\"'".contains(c)))
            && let Some(end) = closing(s, i + 1, "*")
        {
            out.push_str(&format!("<em>{}</em>", inline_html(&s[i + 1..end])));
            i = end + 1;
            continue;
        }
        if rest.starts_with('[')
            && let Some(close) = rest.find("](")
            && let Some(paren) = rest[close + 2..].find(')')
        {
            let text = &rest[1..close];
            let url = &rest[close + 2..close + 2 + paren];
            if !text.is_empty() && !text.contains(']') && is_link(url) {
                out.push_str(&format!(
                    "<a href=\"{}\">{}</a>",
                    escape(url),
                    inline_html(text)
                ));
                i += close + 3 + paren;
                continue;
            }
        }
        if (rest.starts_with("https://") || rest.starts_with("http://"))
            && (i == 0 || s[..i].ends_with(|c: char| c.is_whitespace() || "(<\"'".contains(c)))
        {
            let len = rest.find(char::is_whitespace).unwrap_or(rest.len());
            let mut url = &rest[..len];
            // Punctuation after a link is not part of it.
            while url.ends_with(['.', ',', ';', ':', '!', '?', ')', '>', '"', '\'']) {
                url = &url[..url.len() - 1];
            }
            if url.len() > 8 {
                out.push_str(&format!("<a href=\"{0}\">{0}</a>", escape(url)));
                i += url.len();
                continue;
            }
        }
        let c = rest.chars().next().unwrap_or(' ');
        out.push_str(&escape(&c.to_string()));
        i += c.len_utf8();
    }
    out
}

/// Inline markdown in one line, as plain text.
fn inline_plain(s: &str) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < s.len() {
        let rest = &s[i..];
        if rest.starts_with("**")
            && let Some(end) = closing(s, i + 2, "**")
        {
            out.push_str(&inline_plain(&s[i + 2..end]));
            i = end + 2;
            continue;
        }
        if rest.starts_with('*')
            && !rest.starts_with("**")
            && (i == 0 || s[..i].ends_with(|c: char| c.is_whitespace() || "([\"'".contains(c)))
            && let Some(end) = closing(s, i + 1, "*")
        {
            out.push_str(&inline_plain(&s[i + 1..end]));
            i = end + 1;
            continue;
        }
        if rest.starts_with('[')
            && let Some(close) = rest.find("](")
            && let Some(paren) = rest[close + 2..].find(')')
        {
            let text = &rest[1..close];
            let url = &rest[close + 2..close + 2 + paren];
            if !text.is_empty() && !text.contains(']') && is_link(url) {
                let text = inline_plain(text);
                if text == url {
                    out.push_str(url);
                } else {
                    out.push_str(&format!("{text} ({url})"));
                }
                i += close + 3 + paren;
                continue;
            }
        }
        let c = rest.chars().next().unwrap_or(' ');
        out.push(c);
        i += c.len_utf8();
    }
    out
}

/// The text as the inner HTML of an e-mail body (no `<html>` or `<body>`):
/// one `<div>` with the font, paragraphs and lists in it.
pub fn to_html(text: &str) -> String {
    let mut out = format!("<div style=\"{FONT}\">");
    for b in blocks(text) {
        match b {
            Block::Para(lines) => {
                let lines: Vec<String> = lines.iter().map(|l| inline_html(l)).collect();
                out.push_str(&format!("<p style=\"{P}\">{}</p>", lines.join("<br>")));
            }
            Block::Heading(h) => {
                out.push_str(&format!(
                    "<p style=\"{P}\"><strong>{}</strong></p>",
                    inline_html(&h)
                ));
            }
            Block::List(ordered, items) => {
                let tag = if ordered { "ol" } else { "ul" };
                out.push_str(&format!("<{tag} style=\"{LIST}\">"));
                for item in items {
                    let lines: Vec<String> = item.iter().map(|l| inline_html(l)).collect();
                    out.push_str(&format!("<li style=\"{LI}\">{}</li>", lines.join("<br>")));
                }
                out.push_str(&format!("</{tag}>"));
            }
        }
    }
    out.push_str("</div>");
    out
}

/// The text as the plain part of an e-mail: the same words, markdown marks
/// taken away, lists with `- ` and numbers.
pub fn to_plain(text: &str) -> String {
    let mut parts = Vec::new();
    for b in blocks(text) {
        match b {
            Block::Para(lines) => {
                let lines: Vec<String> = lines.iter().map(|l| inline_plain(l)).collect();
                parts.push(lines.join("\n"));
            }
            Block::Heading(h) => parts.push(inline_plain(&h)),
            Block::List(ordered, items) => {
                let lines: Vec<String> = items
                    .iter()
                    .enumerate()
                    .map(|(n, item)| {
                        let mark = if ordered {
                            format!("{}. ", n + 1)
                        } else {
                            "- ".to_string()
                        };
                        let pad = " ".repeat(mark.chars().count());
                        let body: Vec<String> = item.iter().map(|l| inline_plain(l)).collect();
                        format!("{mark}{}", body.join(&format!("\n{pad}")))
                    })
                    .collect();
                parts.push(lines.join("\n"));
            }
        }
    }
    parts.join("\n\n")
}

/// Text that is shown as it is (a quoted message), as HTML: escaped, its
/// lines kept.
pub fn verbatim_html(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let lines: Vec<String> = text.trim_end().lines().map(escape).collect();
    format!("<div style=\"{FONT}\">{}</div>", lines.join("<br>"))
}

/// Something to tell the writer about the layout of `text`, if it reads as
/// one block: long, with no blank line between paragraphs, or a paragraph
/// that goes on and on.
pub fn layout_advice(text: &str) -> Option<String> {
    let words = text.split_whitespace().count();
    let bs = blocks(text);
    let paras = bs.iter().filter(|b| matches!(b, Block::Para(_))).count();
    if words > 90 && bs.len() <= 1 {
        return Some(
            "the text is one block: put a blank line between paragraphs (greeting, each point, closing)"
                .into(),
        );
    }
    let longest = bs
        .iter()
        .filter_map(|b| match b {
            Block::Para(lines) => Some(lines.join(" ").split_whitespace().count()),
            _ => None,
        })
        .max()
        .unwrap_or(0);
    if longest > 160 && paras >= 1 {
        return Some("one paragraph is very long: split it where the subject changes".into());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const LETTER: &str = "Hej Leon,\n\nStort tack för offerten!\nBilen ser bra ut.\n\nJag har några frågor:\n\n- Leverans: Hur säker är den?\n- Vinterhjul: Hur räknas de?\n\nÅterkom gärna!\n\nMed vänlig hälsning,\nKristofer";

    #[test]
    fn paragraphs_and_lists_become_html_with_inline_space() {
        let h = to_html(LETTER);
        assert!(h.starts_with("<div style=\"font-family:Aptos"));
        assert!(h.contains("<p style=\"margin:0 0 12px 0\">Hej Leon,</p>"));
        assert!(h.contains("Stort tack för offerten!<br>Bilen ser bra ut.</p>"));
        assert!(h.contains("<ul style=\"margin:0 0 12px 0;padding-left:24px\"><li style=\"margin:0 0 4px 0\">Leverans: Hur säker är den?</li><li"));
        assert!(h.contains("Med vänlig hälsning,<br>Kristofer</p>"));
        assert_eq!(h.matches("<ul").count(), 1);
    }

    #[test]
    fn a_list_right_under_its_lead_line_is_still_a_list() {
        let h = to_html("Tre saker:\n1. Ett\n2. Två\n3) Tre");
        assert!(h.contains("<p style=\"margin:0 0 12px 0\">Tre saker:</p><ol"));
        assert_eq!(h.matches("<li").count(), 3);
    }

    #[test]
    fn inline_marks_links_and_escaping() {
        let h = to_html(
            "**Viktigt:** se [avtalet](https://example.com/a?b=1&c=2) och https://example.com/x. <b>5 * 3</b> *ok*",
        );
        assert!(h.contains("<strong>Viktigt:</strong>"));
        assert!(h.contains("<a href=\"https://example.com/a?b=1&amp;c=2\">avtalet</a>"));
        assert!(h.contains("<a href=\"https://example.com/x\">https://example.com/x</a>."));
        assert!(h.contains("&lt;b&gt;5 * 3&lt;/b&gt;"));
        assert!(h.contains("<em>ok</em>"));
        assert!(!h.contains("<b>"));
        let p = to_plain("**Viktigt:** se [avtalet](https://example.com/a) och *ok*");
        assert_eq!(p, "Viktigt: se avtalet (https://example.com/a) och ok");
    }

    #[test]
    fn javascript_links_stay_text() {
        let h = to_html("[klicka](javascript:alert(1))");
        assert!(!h.contains("<a "));
    }

    #[test]
    fn plain_keeps_the_words_and_tidies_the_lists() {
        let p = to_plain("Hej,\n\n* ett\n* två\n\n# Rubrik\n\nSlut");
        assert_eq!(p, "Hej,\n\n- ett\n- två\n\nRubrik\n\nSlut");
        assert_eq!(to_plain(LETTER).matches("\n\n").count(), 5);
    }

    #[test]
    fn a_date_at_the_start_of_a_line_is_not_a_list() {
        let h = to_html("Hej,\n12. december passar bra.");
        assert!(!h.contains("<ol"));
        assert!(h.contains("Hej,<br>12. december passar bra."));
    }

    #[test]
    fn crlf_and_blank_runs() {
        let h = to_html("A\r\nB\r\n\r\n\r\n\r\nC");
        assert!(h.contains(">A<br>B</p>"));
        assert!(h.contains(">C</p>"));
    }

    #[test]
    fn a_wall_of_text_gets_advice() {
        let wall = "Det här är en mening som fortsätter. ".repeat(20);
        assert!(layout_advice(&wall).unwrap().contains("blank line"));
        assert!(layout_advice(LETTER).is_none());
        assert!(layout_advice("Tack, det låter bra!").is_none());
    }
}
