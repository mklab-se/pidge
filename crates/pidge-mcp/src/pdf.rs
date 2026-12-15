//! Renders a mail ([`Page`]) to PDF with WeasyPrint, fenced in like
//! `markitdown`: its own work directory, none of the server's environment,
//! bounded memory, time and output. The script opens no address but the
//! pictures pidge has put beside the page.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use pidge_engine::mail_pdf::{self, Page, RENDERED};
use tokio::process::Command;

use crate::markitdown::{ConvertError, WorkDir, limit_resources, scrub_environment};

/// How long one mail may take.
pub const RENDER_TIMEOUT: Duration = Duration::from_secs(30);
/// Largest PDF handed on.
const MAX_PDF_BYTES: u64 = 30 * 1024 * 1024;
/// Address space of the renderer. It maps about 400 MB for an ordinary mail,
/// and the container has 1 GB for everything.
const MEMORY: u64 = 700 * 1024 * 1024;

/// `page` as a PDF, rendered by `python` within `timeout`.
pub async fn render(
    python: &Path,
    page: &Page,
    timeout: Duration,
) -> Result<Vec<u8>, ConvertError> {
    if mail_pdf::too_large(&page.html) {
        return Err(ConvertError::TooLarge);
    }
    let staging = |_| ConvertError::Failed("could not stage the mail".into());
    let work = WorkDir::create().await.map_err(staging)?;
    let script = page.write_to(work.path()).map_err(staging)?;
    let mut command = Command::new(python);
    command
        .arg("-I")
        .arg(script)
        .current_dir(work.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    scrub_environment(&mut command, work.path());
    limit_resources(&mut command, MEMORY);
    let mut child = command.spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => ConvertError::Missing,
        _ => ConvertError::Failed("the renderer could not be started".into()),
    })?;
    let status = tokio::time::timeout(timeout, child.wait())
        .await
        .map_err(|_| ConvertError::Timeout)?
        .map_err(|_| ConvertError::Failed("the renderer did not finish".into()))?;
    if !status.success() {
        return Err(ConvertError::Failed(format!("rendering failed ({status})")));
    }
    let out = work.path().join(RENDERED);
    let unreadable = |_| ConvertError::Failed("no PDF came out".into());
    if tokio::fs::metadata(&out).await.map_err(unreadable)?.len() > MAX_PDF_BYTES {
        return Err(ConvertError::Failed("the PDF is too large".into()));
    }
    let bytes = tokio::fs::read(&out).await.map_err(unreadable)?;
    if !bytes.starts_with(b"%PDF-") {
        return Err(ConvertError::Failed("no PDF came out".into()));
    }
    Ok(bytes)
}

/// `pidge-mcp --pdf-check`: renders the HTML file at `from` to `to` as a
/// mail would be; returns the size.
pub async fn check(python: &Path, from: &Path, to: &Path) -> Result<usize, String> {
    let html = tokio::fs::read_to_string(from)
        .await
        .map_err(|e| format!("cannot read {}: {e}", from.display()))?;
    let who = |name: &str, address: &str| pidge_core::MessageFrom {
        name: name.into(),
        address: address.into(),
    };
    let now = chrono::Utc::now();
    let mail = pidge_core::FullMessage {
        account: "jane@example.com".into(),
        id: "1".into(),
        conversation_id: String::new(),
        from: who("Example Shop", "shop@example.com"),
        to: vec![who("Jane Doe", "jane@example.com")],
        cc: Vec::new(),
        bcc: Vec::new(),
        subject: "A check of pidge's PDF".into(),
        received_at: now,
        sent_at: now,
        is_read: true,
        body_content_type: pidge_core::BodyContentType::Html,
        body_content: html,
        has_attachments: false,
        flag_status: pidge_core::FlagStatus::NotFlagged,
        is_invite: false,
        event_id: None,
        is_draft: false,
    };
    let page = mail_pdf::page(&mail, &[], chrono_tz::Europe::Stockholm, Vec::new());
    let pdf = render(python, &page, RENDER_TIMEOUT)
        .await
        .map_err(|e| e.to_string())?;
    tokio::fs::write(to, &pdf)
        .await
        .map_err(|e| format!("cannot write {}: {e}", to.display()))?;
    Ok(pdf.len())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::markitdown::tests::{conversion_lock, temp_files};

    /// Stands in for Python: "renders" the page into a PDF with the page and
    /// its environment in it.
    pub(crate) const FAKE: &str =
        concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/fake-python.sh");

    fn page(html: &str) -> Page {
        Page {
            html: html.into(),
            pictures: vec![],
        }
    }

    #[tokio::test]
    async fn the_renderer_gets_the_page_and_nothing_of_the_server() {
        let _guard = conversion_lock().await;
        let before = temp_files();
        let pdf = render(FAKE.as_ref(), &page("<p>Hej"), RENDER_TIMEOUT)
            .await
            .unwrap();
        let text = String::from_utf8(pdf).unwrap();
        assert!(text.contains("<p>Hej"), "{text}");
        assert!(text.contains("args: -I render.py"), "{text}");
        assert!(!text.contains("CARGO"), "{text}");
        assert_eq!(temp_files(), before, "work dir left behind");
    }

    #[tokio::test]
    async fn a_mail_that_takes_too_long_or_gives_nothing_is_an_error() {
        let _guard = conversion_lock().await;
        let before = temp_files();
        let slow = render(FAKE.as_ref(), &page("SLOW"), Duration::from_millis(300)).await;
        assert_eq!(slow, Err(ConvertError::Timeout));
        let odd = render(FAKE.as_ref(), &page("NOT-A-PDF"), RENDER_TIMEOUT).await;
        assert_eq!(odd, Err(ConvertError::Failed("no PDF came out".into())));
        let huge = render(
            FAKE.as_ref(),
            &page(&"x".repeat(mail_pdf::MAX_HTML + 1)),
            RENDER_TIMEOUT,
        )
        .await;
        assert_eq!(huge, Err(ConvertError::TooLarge));
        let none = render("/nonexistent/python".as_ref(), &page("x"), RENDER_TIMEOUT).await;
        assert_eq!(none, Err(ConvertError::Missing));
        assert_eq!(temp_files(), before, "work dir left behind");
    }
}
