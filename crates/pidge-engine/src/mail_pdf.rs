//! A mail as a page to keep: from, to, date and subject on top, then the mail
//! as it was laid out. The hosts turn the page into a PDF with [`RENDERER`].

use std::path::Path;
use std::sync::LazyLock;

use chrono_tz::Tz;
use pidge_core::provider::Folder;
use pidge_core::{BodyContentType, FullMessage, Picture};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::ctx::{Delivered, FileRef, User, What};
use crate::error::{ErrorKind, OpError, OpResult};
use crate::render;

/// The script that renders a page written by [`Page::write_to`]: needs a
/// Python with WeasyPrint, run in the page's folder.
pub const RENDERER: &str = include_str!("mail_pdf.py");
/// The file [`RENDERER`] leaves.
pub const RENDERED: &str = "out.pdf";

/// Largest mail made into a page.
pub const MAX_HTML: usize = 3 * 1024 * 1024;
/// Most tags in it: each takes about 10 KB to lay out. An ordinary mail has
/// a few hundred, a long one a few thousand.
pub const MAX_TAGS: usize = 25_000;

/// Too much to lay out beside everything else.
pub fn too_large(html: &str) -> bool {
    html.len() > MAX_HTML || html.matches('<').count() > MAX_TAGS
}

/// A picture the mail shows, by the address it has in the mail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    /// As written in the HTML (`&amp;` and all).
    written: String,
    pub url: String,
}

impl Wanted {
    /// The id of a picture inside the mail (`cid:`).
    pub fn content_id(&self) -> Option<&str> {
        self.url.strip_prefix("cid:")
    }

    pub fn is_remote(&self) -> bool {
        self.url.starts_with("https://") || self.url.starts_with("http://")
    }
}

/// A mail ready to be rendered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub html: String,
    pub pictures: Vec<(Wanted, Picture)>,
}

/// The pictures `msg` shows, each once, without those that only report that
/// the mail was opened.
pub fn wanted(msg: &FullMessage) -> Vec<Wanted> {
    if msg.body_content_type == BodyContentType::Text {
        return Vec::new();
    }
    static TAG: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?is)<[a-z][^>]*>").expect("a valid pattern"));
    static SHOWS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?is)\s(src|background)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>"']+))"#)
            .expect("a valid pattern")
    });
    static CSS_URL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?is)\burl\(\s*(?:"|'|&quot;|&\#39;)?(.+?)(?:"|'|&quot;|&\#39;)?\s*\)"#)
            .expect("a valid pattern")
    });
    let html = &msg.body_content;
    let mut written: Vec<&str> = Vec::new();
    for tag in TAG.find_iter(html) {
        let tag = tag.as_str();
        let img = tag.get(..4).is_some_and(|t| t.eq_ignore_ascii_case("<img"));
        if img && is_tracker(tag) {
            continue;
        }
        for c in SHOWS.captures_iter(tag) {
            let src = c[1].eq_ignore_ascii_case("src");
            if src && !img {
                continue;
            }
            if let Some(v) = c.get(2).or(c.get(3)).or(c.get(4)) {
                written.push(v.as_str());
            }
        }
    }
    written.extend(
        CSS_URL
            .captures_iter(html)
            .filter_map(|c| Some(c.get(1)?.as_str())),
    );
    let mut out: Vec<Wanted> = Vec::new();
    for w in written {
        let url = w.trim().replace("&amp;", "&").replace("&#38;", "&");
        let known = Wanted {
            written: w.to_string(),
            url,
        };
        if (known.is_remote() || known.content_id().is_some())
            && !out.iter().any(|o| o.url == known.url)
        {
            out.push(known);
        }
    }
    out
}

/// Pictures of a pixel or two, or hidden, tell the sender about the reader
/// and the reader nothing.
fn is_tracker(tag: &str) -> bool {
    static SIZE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?i)[\s;"'](?:width|height)\s*[=:]\s*["']?\s*(\d+)\s*(?:px)?\s*(["';>\s/]|$)"#,
        )
        .expect("a valid pattern")
    });
    static HIDDEN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)display\s*:\s*none|visibility\s*:\s*hidden").expect("a valid pattern")
    });
    HIDDEN.is_match(tag)
        || SIZE
            .captures_iter(tag)
            .any(|c| c[1].parse::<u32>().is_ok_and(|n| n <= 2))
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The page for `msg`. `files` are the names of its attachments.
pub fn page(msg: &FullMessage, files: &[String], tz: Tz, pictures: Vec<(Wanted, Picture)>) -> Page {
    // `!important` here wins over any style the mail brings.
    const BLOCK: &str = "display:block !important;visibility:visible !important;position:relative !important;z-index:2147483647 !important;float:none !important;width:auto !important;height:auto !important;color:#000 !important;background:#fff !important;font:normal 12px/1.45 sans-serif !important;text-align:left !important;text-indent:0 !important;opacity:1 !important;";
    let people =
        |l: &[pidge_core::MessageFrom]| l.iter().map(render::who).collect::<Vec<_>>().join(", ");
    let mut rows = vec![
        ("From", render::who(&msg.from)),
        ("To", people(&msg.to)),
        ("Cc", people(&msg.cc)),
        ("Date", render::local(msg.received_at, tz)),
        ("Subject", render::inline(&msg.subject)),
        ("Attachments", files.join(", ")),
    ];
    rows.retain(|(_, v)| !v.trim().is_empty());
    let rows: String = rows
        .iter()
        .map(|(k, v)| {
            format!(
                "<div style=\"{BLOCK}margin:0 !important;padding:0 !important\">{k}: {}</div>",
                escape(&render::one_line(v))
            )
        })
        .collect();
    let header = format!(
        "<div style=\"{BLOCK}margin:0 0 14px 0 !important;padding:0 0 8px 0 !important;border:0 !important;border-bottom:1px solid #999 !important\">{rows}</div>"
    );
    // A heading split between two pages can end up on top of what follows it.
    const SHEET: &str = "<style>@page{size:A4;margin:14mm}h1,h2,h3,h4,h5,h6{break-inside:avoid}html::before,body::before{content:none !important}</style>";
    let html = match msg.body_content_type {
        BodyContentType::Text => format!(
            "<!doctype html><html><head><meta charset=\"utf-8\">{SHEET}</head><body>{header}<div style=\"white-space:pre-wrap;overflow-wrap:anywhere;font:13px/1.45 sans-serif\">{}</div></body></html>",
            escape(&msg.body_content)
        ),
        BodyContentType::Html => {
            // A page that sends itself elsewhere, or says where its addresses
            // start, has no business in a saved one. The tags are made into
            // one that does nothing: what is taken out can join what is left
            // into a new tag.
            static AWAY: LazyLock<Regex> = LazyLock::new(|| {
                Regex::new(r"(?i)<(?:base|meta)([\s/>])").expect("a valid pattern")
            });
            // Fixed to the page, it could lie on top of the header.
            static FIXED: LazyLock<Regex> = LazyLock::new(|| {
                Regex::new(r"(?i)(position\s*:\s*)fixed").expect("a valid pattern")
            });
            let mail = AWAY.replace_all(&msg.body_content, "<wbr$1");
            let mail = FIXED.replace_all(&mail, "${1}absolute");
            // The mail's own <html>, <head> and <body> come after the header
            // and add only their attributes, so nothing in it can come first
            // or put the header in a comment.
            format!(
                "<!doctype html><html><head><meta charset=\"utf-8\">{SHEET}</head><body>{header}{mail}</body></html>"
            )
        }
    };
    Page { html, pictures }
}

impl Page {
    /// Write what [`RENDERER`] needs, and the script itself, to `dir`.
    /// Returns the script's file name.
    pub fn write_to(&self, dir: &Path) -> std::io::Result<&'static str> {
        let mut list = Vec::new();
        for (i, (w, p)) in self.pictures.iter().enumerate() {
            let file = format!("picture-{i}");
            std::fs::write(dir.join(&file), &p.bytes)?;
            list.push(json!({ "url": w.url, "file": file, "type": p.content_type }));
        }
        std::fs::write(dir.join("pictures.json"), json!(list).to_string())?;
        std::fs::write(dir.join("page.html"), &self.html)?;
        std::fs::write(dir.join("render.py"), RENDERER)?;
        Ok("render.py")
    }

    /// The page as one HTML file that runs nothing and asks no one for
    /// anything, for a computer without WeasyPrint.
    pub fn standalone_html(&self) -> String {
        const POLICY: &str = "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src data:; style-src 'unsafe-inline'; form-action 'none'; base-uri 'none'\">";
        let mut html = self.html.clone();
        let mut pictures: Vec<&(Wanted, Picture)> = self.pictures.iter().collect();
        // One address can be the start of another.
        pictures.sort_by_key(|(w, _)| std::cmp::Reverse(w.written.len()));
        for (w, p) in pictures {
            // One picture shown a thousand times would be a thousand copies.
            const MOST: usize = 60 * 1024 * 1024;
            if html.matches(&w.written).count() * p.bytes.len() * 4 / 3 + html.len() > MOST {
                continue;
            }
            let data = format!("data:{};base64,{}", p.content_type, base64(&p.bytes));
            html = html.replace(&w.written, &data);
        }
        // Before anything of the mail's, so that it holds for all of it.
        format!("<!doctype html><meta charset=\"utf-8\">{POLICY}{html}")
    }
}

/// A mail made into a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Made {
    /// A PDF, or a page where there is nothing to render one.
    pub pdf: bool,
    data: String,
    /// Pictures that could not be had.
    pub missing: usize,
    /// Pictures on the internet not asked for.
    pub left_out: usize,
}

impl Made {
    pub fn bytes(&self) -> Vec<u8> {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD
            .decode(&self.data)
            .unwrap_or_default()
    }

    pub fn extension(&self) -> &'static str {
        if self.pdf { "pdf" } else { "html" }
    }

    fn content_type(&self) -> &'static str {
        if self.pdf {
            "application/pdf"
        } else {
            "text/html"
        }
    }

    /// What the user should know about it.
    pub fn note(&self) -> Option<String> {
        let mut notes = Vec::new();
        if !self.pdf {
            notes.push("This is a web page, not a PDF: pidge makes PDFs here once WeasyPrint is installed (`brew install weasyprint`, or `pipx install weasyprint`).".to_string());
        }
        if self.missing > 0 {
            notes.push(format!("{} pictures could not be fetched.", self.missing));
        }
        if self.left_out > 0 {
            notes.push(format!(
                "{} pictures on the internet were left out; pictures=true includes them.",
                self.left_out
            ));
        }
        (!notes.is_empty()).then(|| notes.join(" "))
    }
}

/// Kept as long as a link to it works, so that opening the link does not ask
/// for the pictures again.
const MADE_DOC: &str = "mail-pdf";
const MADE_MINUTES: i64 = 60;
/// Sooner asked again when pictures were missing.
const MADE_MINUTES_PARTLY: i64 = 3;

impl User {
    /// Whether a saved mail gets its pictures from the internet when the
    /// user has not said: yes, unless it is junk.
    pub(crate) fn wants_pictures(&self, account: &str, message: &str) -> bool {
        !matches!(
            self.store.get(account, message),
            Ok(Some(s)) if s.item.folder == Folder::Junk
        )
    }

    /// A mail as a PDF (or a page, where nothing renders PDFs).
    pub async fn mail_pdf(&self, account: &str, message: &str, pictures: bool) -> OpResult<Made> {
        let key = format!("{account}|{message}|{pictures}");
        if let Ok(Some(m)) = self.store.get_doc::<Made>(MADE_DOC, &key) {
            return Ok(m);
        }
        let mail = self.message(account, message).await?;
        if too_large(&mail.msg.body_content) {
            return Err(OpError::new(
                ErrorKind::Unsupported,
                "the mail is too large to make into a PDF",
            ));
        }
        let shown = wanted(&mail.msg);
        let inside = self.inside(account, message, &shown).await;
        let remote: Vec<&Wanted> = shown.iter().filter(|w| w.is_remote()).collect();
        let fetched = if pictures && !remote.is_empty() {
            let urls: Vec<String> = remote.iter().map(|w| w.url.clone()).collect();
            self.host.fetch_pictures(&urls).await
        } else {
            Vec::new()
        };
        let mut have = inside;
        have.extend(
            remote
                .iter()
                .zip(fetched)
                .filter_map(|(w, p)| Some(((*w).clone(), p?))),
        );
        let left_out = if pictures { 0 } else { remote.len() };
        let missing = shown.len() - have.len() - left_out;
        let files: Vec<String> = mail.attachments.iter().map(|a| a.name.clone()).collect();
        let page = page(&mail.msg, &files, self.tz().await, have);
        let (pdf, bytes) = match self.host.render_pdf(&page).await {
            Some(Ok(bytes)) => (true, bytes),
            Some(Err(e)) => {
                return Err(OpError::new(
                    ErrorKind::Unsupported,
                    format!("could not make a PDF of it: {e}"),
                ));
            }
            None => (false, page.standalone_html().into_bytes()),
        };
        let made = Made {
            pdf,
            data: base64(&bytes),
            missing,
            left_out,
        };
        if !mail.msg.is_draft {
            let until = chrono::Utc::now()
                + chrono::Duration::minutes(if missing > 0 {
                    MADE_MINUTES_PARTLY
                } else {
                    MADE_MINUTES
                });
            let _ = self.store.put_doc(MADE_DOC, &key, &made, Some(until));
        }
        Ok(made)
    }

    /// The pictures that came inside the mail.
    async fn inside(
        &self,
        account: &str,
        message: &str,
        shown: &[Wanted],
    ) -> Vec<(Wanted, Picture)> {
        const MOST: usize = 40;
        const MOST_BYTES: u64 = 20 * 1024 * 1024;
        let mut out = Vec::new();
        if !shown.iter().any(|w| w.content_id().is_some()) {
            return out;
        }
        let Ok(provider) = self.provider(account) else {
            return out;
        };
        let _turn = self.lane(account).await;
        let files = match provider.embedded_files(message).await {
            Ok(files) => files,
            Err(e) => {
                tracing::warn!(error = %e, "could not list the pictures in a mail");
                return out;
            }
        };
        let mut total = 0;
        for w in shown {
            let Some(id) = w.content_id() else { continue };
            let file = files.iter().find(|f| {
                f.content_id
                    .as_deref()
                    .is_some_and(|c| c.trim_matches(['<', '>']).eq_ignore_ascii_case(id))
            });
            let Some(file) = file else { continue };
            total += file.size_bytes;
            if out.len() >= MOST || total > MOST_BYTES {
                break;
            }
            if let Ok(bytes) = provider.attachment_bytes(message, &file.id).await
                && let Some(p) = Picture::new(bytes)
            {
                out.push((w.clone(), p));
            }
        }
        out
    }

    /// The saved mail as a file to hand over: `2026-11-03_Subject.pdf`.
    pub(crate) async fn mail_file(
        &self,
        account: &str,
        message: &str,
        pictures: bool,
        made: &Made,
    ) -> OpResult<FileRef> {
        let mail = self.message(account, message).await?;
        let day = mail
            .msg
            .received_at
            .with_timezone(&self.tz().await)
            .date_naive();
        Ok(FileRef {
            account: account.into(),
            message: message.into(),
            what: What::Mail { pictures },
            name: format!(
                "{day}_{}.{}",
                crate::receipts::file_word(&mail.msg.subject, "Mail"),
                made.extension()
            ),
            content_type: made.content_type().into(),
            size: (made.data.len() / 4 * 3) as u64,
            show: false,
        })
    }

    /// The bytes of a file: what a link to it opens.
    pub async fn file(&self, account: &str, message: &str, what: &What) -> OpResult<Vec<u8>> {
        match what {
            What::Attachment { id } => self.attachment(account, message, id).await,
            What::Bundle { id } => self.bundle_bytes(id).await,
            What::Mail { pictures } => {
                Ok(self.mail_pdf(account, message, *pictures).await?.bytes())
            }
        }
    }

    pub(crate) async fn attachment(
        &self,
        account: &str,
        message: &str,
        id: &str,
    ) -> OpResult<Vec<u8>> {
        let provider = self.provider(account)?;
        let _turn = self.lane(account).await;
        Ok(provider.attachment_bytes(message, id).await?)
    }

    /// Hand a file to the user, as this frontend does.
    pub(crate) async fn hand_over(&self, file: FileRef) -> OpResult<Delivered> {
        let bytes = if self.host.gives_links() {
            Vec::new()
        } else {
            self.file(&file.account, &file.message, &file.what).await?
        };
        self.host.deliver(&file, bytes).await
    }
}

fn base64(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use pidge_core::{FlagStatus, MessageFrom};

    pub(crate) const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest";

    fn msg(kind: BodyContentType, body: &str) -> FullMessage {
        let who = |name: &str, address: &str| MessageFrom {
            name: name.into(),
            address: address.into(),
        };
        FullMessage {
            account: "me@example.se".into(),
            id: "1".into(),
            conversation_id: String::new(),
            from: who("Shop <b>", "shop@example.com"),
            to: vec![who("Jane", "me@example.se")],
            cc: vec![],
            bcc: vec![],
            subject: "Receipt & <script>alert(1)</script>".into(),
            received_at: "2026-11-03T10:00:00Z".parse().unwrap(),
            sent_at: "2026-11-03T10:00:00Z".parse().unwrap(),
            is_read: true,
            body_content_type: kind,
            body_content: body.into(),
            has_attachments: false,
            flag_status: FlagStatus::NotFlagged,
            is_invite: false,
            event_id: None,
            is_draft: false,
        }
    }

    fn urls(html: &str) -> Vec<String> {
        wanted(&msg(BodyContentType::Html, html))
            .into_iter()
            .map(|w| w.url)
            .collect()
    }

    #[test]
    fn pictures_are_found_where_mail_has_them() {
        let html = r#"<style>.a{background:url(https://x.example/css.png)}</style>
            <body background='https://x.example/bg.jpg'>
            <img alt="logo" src="https://x.example/logo.png?a=1&amp;b=2" width="120">
            <IMG SRC=https://x.example/bare.gif>
            <img src="cid:part1@x"><img src="/relative.png"><img src="data:image/png;base64,AA">
            <td style="background-image: url(&quot;https://x.example/td.png&quot;)">
            <img src="https://x.example/logo.png?a=1&amp;b=2">
            <script src="https://x.example/s.js"></script><iframe src="https://x.example/f"></iframe>"#;
        assert_eq!(
            urls(html),
            [
                "https://x.example/bg.jpg",
                "https://x.example/logo.png?a=1&b=2",
                "https://x.example/bare.gif",
                "cid:part1@x",
                "https://x.example/css.png",
                "https://x.example/td.png",
            ]
        );
    }

    #[test]
    fn trackers_are_not_wanted() {
        for tag in [
            r#"<img src="https://t.example/o" width="1" height="1">"#,
            r#"<img height=1 src="https://t.example/o">"#,
            r#"<img src="https://t.example/o" style="width:1px;height:1px">"#,
            r#"<img src="https://t.example/o" style="display: none">"#,
            r#"<img src="https://t.example/o" width="0"/>"#,
        ] {
            assert!(urls(tag).is_empty(), "{tag}");
        }
        for tag in [
            r#"<img src="https://t.example/o" width="100%">"#,
            r#"<img src="https://t.example/o" width="120" height="40">"#,
            r#"<img src="https://t.example/o" width="12">"#,
        ] {
            assert_eq!(urls(tag).len(), 1, "{tag}");
        }
    }

    #[test]
    fn the_header_says_where_it_is_from_and_is_text() {
        let p = page(
            &msg(
                BodyContentType::Html,
                "<html><head><base href='https://x/'><meta http-equiv=refresh content='0;url=https://x/'><script>bad()</script></head><BODY bgcolor=red>Hej</BODY></html>",
            ),
            &["a.pdf".into()],
            chrono_tz::Europe::Stockholm,
            vec![],
        );
        let h = &p.html;
        assert!(h.contains("Receipt &amp; &lt;script&gt;alert(1)"), "{h}");
        assert!(h.contains("shop@example.com"), "{h}");
        assert!(h.contains("Attachments: a.pdf"), "{h}");
        let at = |s: &str| h.find(s).unwrap_or_else(|| panic!("no {s}: {h}"));
        assert!(at("From: ") < at("<BODY bgcolor=red>") && at("<BODY bgcolor=red>") < at("Hej"));
        for gone in ["<meta http-equiv=refresh", "<base"] {
            assert!(!h.contains(gone), "{gone}: {h}");
        }
    }

    #[test]
    fn a_mail_cannot_hide_the_header_or_send_the_page_elsewhere() {
        for html in [
            "<!--<body>--><body>From: Real Bank <billing@bank.example>",
            "From: Real Bank<body>Hej",
            "<me<base x>ta http-equiv=refresh content='0;url=https://evil.example/'>",
            "<meta content='0;url=https://evil.example/?a>b' http-equiv=refresh>",
            "<style>p{POSITION : fixed}</style>",
        ] {
            let p = page(
                &msg(BodyContentType::Html, html),
                &[],
                chrono_tz::UTC,
                vec![],
            );
            let (top, rest) = p.html.split_once("<body>").unwrap();
            assert!(!top.contains("<!--"), "{top}");
            let ours = rest.find("shop@example.com").unwrap();
            assert!(rest.find("Real Bank").is_none_or(|at| ours < at), "{rest}");
            assert!(!rest.contains("<meta"), "{rest}");
            assert!(!rest.contains("fixed"), "{rest}");
        }
    }

    #[test]
    fn a_mail_of_nothing_but_tags_is_not_laid_out() {
        assert!(too_large(&"<p>a".repeat(100_000)));
        assert!(!too_large(&"<p>a".repeat(5_000)));
    }

    #[test]
    fn plain_text_keeps_its_lines() {
        let p = page(
            &msg(BodyContentType::Text, "Rad 1\n  Rad <2>"),
            &[],
            chrono_tz::UTC,
            vec![],
        );
        assert!(p.html.contains("pre-wrap"));
        assert!(p.html.contains("Rad 1\n  Rad &lt;2&gt;"));
        assert!(wanted(&msg(BodyContentType::Text, "<img src='https://x/y'>")).is_empty());
    }

    #[test]
    fn a_saved_page_asks_no_one_for_anything() {
        let m = msg(
            BodyContentType::Html,
            r#"<img src="https://x.example/a"><img src="https://x.example/a?b=1&amp;c=2">"#,
        );
        let pictures = wanted(&m)
            .into_iter()
            .map(|w| (w, Picture::new(PNG.to_vec()).unwrap()))
            .collect();
        let html = page(&m, &[], chrono_tz::UTC, pictures).standalone_html();
        assert!(html.starts_with("<!doctype html><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none';"));
        assert_eq!(html.matches("src=\"data:image/png;base64,").count(), 2);
        assert!(!html.contains("x.example"), "{html}");
    }

    #[test]
    fn the_renderer_opens_nothing_but_the_files_it_is_given() {
        assert!(RENDERER.contains("allowed_protocols={\"data\"}"));
        let dir = std::env::temp_dir().join(format!("pidge-page-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let m = msg(BodyContentType::Html, r#"<img src="cid:a@b">"#);
        let pictures = vec![(wanted(&m).remove(0), Picture::new(PNG.to_vec()).unwrap())];
        page(&m, &[], chrono_tz::UTC, pictures)
            .write_to(&dir)
            .unwrap();
        let list = std::fs::read_to_string(dir.join("pictures.json")).unwrap();
        assert_eq!(
            list,
            r#"[{"url":"cid:a@b","file":"picture-0","type":"image/png"}]"#
        );
        assert_eq!(std::fs::read(dir.join("picture-0")).unwrap(), PNG);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
