//! Receipts as files: one to look at or save, or all of a list in one zip
//! file with the list itself as CSV.

use std::collections::{BTreeMap, HashSet};
use std::io::Write;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::ctx::{FileRef, User, What};
use crate::error::{OpError, OpResult};
use crate::ops::mail_receipts::attachment_names;
use crate::receipts::{self, Purchase, Receipt};
use pidge_core::Attachment;

/// Most receipts in one zip file.
pub(crate) const MAX_FILES: usize = 100;
/// Its largest size: it is put together in memory.
const MAX_BYTES: u64 = 50 * 1024 * 1024;

const DOC: &str = "bundle";
const MINUTES: i64 = 60;

/// What a zip file will have, kept until its link stops working.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Bundle {
    entries: Vec<Entry>,
    csv: String,
    /// What the list may lack.
    #[serde(default)]
    gaps: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Entry {
    account: String,
    message: String,
    what: What,
    name: String,
}

impl User {
    /// The file of a receipt: its attachment, or the mail itself as a PDF,
    /// named to be filed (`2026-11-03_Supplier_1495.00.pdf`).
    pub(crate) async fn receipt_file(&self, p: &Purchase, show: bool) -> OpResult<FileRef> {
        let f = &p.main;
        let name = |ext: &str| f.receipt.file_name(f.day(), ext);
        let mail = self.message(&f.account, &f.message).await?;
        if f.receipt.source.is_some() {
            let att = source(&mail.attachments, &f.receipt)
                .ok_or_else(|| OpError::not_found(format!("the attachment of {}", f.handle)))?;
            let ext = att.name.rsplit_once('.').map_or("pdf", |(_, e)| e);
            return Ok(FileRef {
                account: f.account.clone(),
                message: f.message.clone(),
                what: What::Attachment { id: att.id.clone() },
                name: name(ext),
                content_type: att.content_type.clone(),
                size: att.size_bytes,
                show,
            });
        }
        let pictures = self.wants_pictures(&f.account, &f.message);
        let made = self.mail_pdf(&f.account, &f.message, pictures).await?;
        let file = self
            .mail_file(&f.account, &f.message, pictures, &made)
            .await?;
        Ok(FileRef {
            name: name(made.extension()),
            show,
            ..file
        })
    }

    /// All of `purchases` as one zip file, to hand over. The files are
    /// fetched when it is opened.
    pub(crate) async fn bundle(
        self: &Arc<Self>,
        purchases: &[Purchase],
        name: &str,
        gaps: &[String],
    ) -> OpResult<FileRef> {
        if purchases.len() > MAX_FILES {
            return Err(OpError::usage(format!(
                "{} receipts are too many for one file (at most {MAX_FILES}); take a shorter period",
                purchases.len()
            )));
        }
        let mut entries = Vec::new();
        let mut size = 0;
        for p in purchases {
            let f = &p.main;
            let mail = self.message(&f.account, &f.message).await?;
            let (what, ext) = match &f.receipt.source {
                Some(id) => {
                    let att = source(&mail.attachments, &f.receipt);
                    size += att.map_or(0, |a| a.size_bytes);
                    let ext = att
                        .and_then(|a| a.name.rsplit_once('.'))
                        .map_or("pdf", |(_, e)| e);
                    let id = att.map_or(id, |a| &a.id).clone();
                    (What::Attachment { id }, ext)
                }
                None => {
                    let pictures = self.wants_pictures(&f.account, &f.message);
                    (What::Mail { pictures }, "pdf")
                }
            };
            entries.push(Entry {
                account: f.account.clone(),
                message: f.message.clone(),
                what,
                name: f.receipt.file_name(f.day(), ext),
            });
        }
        if size > MAX_BYTES {
            return Err(too_large());
        }
        unique(&mut entries);
        let names: Vec<String> = entries.iter().map(|e| e.name.clone()).collect();
        let bundle = Bundle {
            csv: receipts::csv(purchases, &names),
            gaps: gaps.to_vec(),
            entries,
        };
        let id = format!("{:032x}", rand::random::<u128>());
        let until = chrono::Utc::now() + chrono::Duration::minutes(MINUTES);
        self.store.put_doc(DOC, &id, &bundle, Some(until))?;
        // Making PDFs takes a while: begin before the link is opened.
        if self.host.gives_links() {
            let user = self.clone();
            tokio::spawn(async move {
                for e in bundle.entries {
                    if let What::Mail { pictures } = e.what {
                        let _ = user.mail_pdf(&e.account, &e.message, pictures).await;
                    }
                }
            });
        }
        Ok(FileRef {
            account: String::new(),
            message: String::new(),
            what: What::Bundle { id },
            name: name.into(),
            content_type: "application/zip".into(),
            size,
            show: false,
        })
    }

    /// The zip file. What cannot be had is named in it, not left out in
    /// silence.
    pub(crate) async fn bundle_bytes(&self, id: &str) -> OpResult<Vec<u8>> {
        let bundle: Bundle = self
            .store
            .get_doc(DOC, id)?
            .ok_or_else(|| OpError::not_found("that file; ask for it again"))?;
        let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        let mut missing = Vec::new();
        let mut size = 0;
        for e in &bundle.entries {
            let got = match &e.what {
                // One zip file in another would never end.
                What::Bundle { .. } => continue,
                What::Mail { pictures } => self
                    .mail_pdf(&e.account, &e.message, *pictures)
                    .await
                    .map(|m| {
                        let name = match e.name.strip_suffix(".pdf") {
                            Some(stem) => format!("{stem}.{}", m.extension()),
                            None => e.name.clone(),
                        };
                        (name, m.bytes())
                    }),
                What::Attachment { id } => self
                    .attachment(&e.account, &e.message, id)
                    .await
                    .map(|b| (e.name.clone(), b)),
            };
            match got {
                Ok((name, bytes)) => {
                    size += bytes.len() as u64;
                    if size > MAX_BYTES {
                        return Err(too_large());
                    }
                    files.insert(name, bytes);
                }
                Err(_) => missing.push(e.name.clone()),
            }
        }
        let zipped = || -> zip::result::ZipResult<Vec<u8>> {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            let options = zip::write::SimpleFileOptions::default();
            for (name, bytes) in &files {
                zip.start_file(name.as_str(), options)?;
                zip.write_all(bytes)?;
            }
            zip.start_file("receipts.csv", options)?;
            // Excel takes a CSV file for UTF-8 only with this mark.
            zip.write_all("\u{feff}".as_bytes())?;
            zip.write_all(bundle.csv.as_bytes())?;
            let mut text = String::new();
            if !missing.is_empty() {
                text.push_str(&format!(
                    "These could not be fetched. Ask for the file again, or open them in the mail.\r\n\r\n{}\r\n\r\n",
                    missing.join("\r\n")
                ));
            }
            for gap in &bundle.gaps {
                text.push_str(&format!("{gap}\r\n"));
            }
            if !text.is_empty() {
                zip.start_file("MISSING.txt", options)?;
                zip.write_all(text.as_bytes())?;
            }
            Ok(zip.finish()?.into_inner())
        };
        zipped().map_err(|e| OpError::internal(format!("could not make the zip file: {e}")))
    }
}

/// The document a receipt was read from. Some mail services give it a new id
/// each time, and then its name tells.
fn source<'a>(attachments: &'a [Attachment], r: &Receipt) -> Option<&'a Attachment> {
    let id = r.source.as_ref()?;
    attachments.iter().find(|a| a.id == *id).or_else(|| {
        let name = r.source_name.as_ref()?;
        let at = attachment_names(attachments)
            .iter()
            .position(|n| n == name)?;
        attachments.get(at)
    })
}

fn too_large() -> OpError {
    OpError::usage(format!(
        "the files are more than {} MB together; take a shorter period",
        MAX_BYTES / 1024 / 1024
    ))
}

/// Two receipts of one day, shop and amount are two files.
fn unique(entries: &mut [Entry]) {
    let mut taken: HashSet<String> = HashSet::new();
    for e in entries {
        let (stem, ext) = match e.name.rsplit_once('.') {
            Some((s, x)) if x.chars().all(|c| c.is_ascii_alphanumeric()) => {
                (s.to_string(), format!(".{x}"))
            }
            _ => (e.name.clone(), String::new()),
        };
        let mut n = 2;
        while !taken.insert(e.name.to_lowercase()) {
            e.name = format!("{stem} ({n}){ext}");
            n += 1;
        }
    }
}
