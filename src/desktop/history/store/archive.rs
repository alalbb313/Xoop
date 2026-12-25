//! A single versioned archive. Only canonical clipboard payloads and user
//! annotations are stored. No OCR index, file contents, thumbnail sidecars or
//! plaintext temporary files in protected mode.
use super::super::rich;
use super::super::{
    CF_DIBV5, CF_HDROP, CF_UNICODETEXT, Item, MAX_HISTORY, MAX_IMAGE_BYTES, MAX_ITEMS, MAX_LABELS,
    MAX_TEXT_BYTES, Source,
};
use super::{Catalog, Row, dpapi};
use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::Path,
};

const MAGIC: &[u8] = b"XoopClip\x01";
// Optional category section inside the existing checksum and DPAPI envelope.
// The v1 row layout remains unchanged, including archives without categories.
const CATEGORIES: &[u8] = b"CAT\x01";
const MAX_CATALOG: usize = Catalog::MAX_ROWS * (Catalog::MAX_ENTRY + 1);
pub(super) const FILE_LIMIT: usize = MAX_HISTORY + (1 << 20) + MAX_CATALOG;
const MAX_TAG: usize = MAX_LABELS * (80 * 4 + 88);

fn valid_labels(tag: &str) -> bool {
    tag.len() <= MAX_TAG
        && tag.lines().count() <= MAX_LABELS
        && tag.lines().all(|line| {
            if let Some(raw) = line.strip_prefix('\u{1f}') {
                let (name, style) = super::super::panel::categories::catalog::decode(raw);
                name.chars().count() <= 80 && (style.is_some() || !raw.contains('\u{1e}'))
            } else {
                line.chars().count() <= 80
            }
        })
}

fn encode(rows: &[Row], catalog: &Catalog) -> Result<Vec<u8>> {
    ensure!(rows.len() <= MAX_ITEMS, "count");
    ensure!(catalog.names.len() <= Catalog::LIMIT, "categories");
    let labels = catalog.serialize();
    ensure!(labels.len() <= MAX_CATALOG, "categories");
    let length = rows
        .iter()
        .map(|r| {
            r.data.len() + r.tag.len() + 18 + r.rich.as_ref().map_or(0, |d| 4 + d.fragment.len())
        })
        .sum::<usize>();
    ensure!(length + labels.len() <= FILE_LIMIT - 68, "length");
    let mut bytes = Vec::with_capacity(length + labels.len() + 40);
    bytes.extend((rows.len() as u32).to_le_bytes());
    for row in rows {
        ensure!(valid_labels(&row.tag), "tag");
        bytes.push(match row.source {
            Source::Clipboard => 0,
            Source::Capture => 1,
            Source::Recording => 2,
        });
        bytes.push(
            u8::from(row.favorite)
                | (u8::from(row.pinned) << 1)
                | (u8::from(row.rich.is_some()) << 2),
        );
        bytes.extend(row.format.to_le_bytes());
        bytes.extend(row.created_ms.to_le_bytes());
        bytes.extend((row.tag.len() as u16).to_le_bytes());
        bytes.extend((row.data.len() as u32).to_le_bytes());
        bytes.extend(row.tag.as_bytes());
        bytes.extend(&*row.data);
        if let Some(doc) = &row.rich {
            ensure!(doc.fragment.len() <= rich::MAX_HTML, "html");
            bytes.extend((doc.fragment.len() as u32).to_le_bytes());
            bytes.extend(doc.fragment.as_bytes());
        }
    }
    if !labels.is_empty() {
        bytes.extend_from_slice(CATEGORIES);
        bytes.extend_from_slice(labels.as_bytes());
    }
    // Detect damaged or truncated plaintext files as well. This checksum is
    // not used in place of DPAPI's authenticated protection.
    let checksum = Sha256::digest(&bytes);
    bytes.extend_from_slice(&checksum);
    Ok(bytes)
}

fn take<'a>(input: &mut &'a [u8], len: usize) -> Result<&'a [u8]> {
    let (value, rest) = input
        .split_at_checked(len)
        .ok_or_else(|| anyhow::anyhow!("truncated"))?;
    *input = rest;
    Ok(value)
}

fn decode(bytes: &[u8]) -> Result<(VecDeque<Item>, Catalog)> {
    ensure!((36..=FILE_LIMIT).contains(&bytes.len()), "length");
    let (mut body, checksum) = bytes.split_at(bytes.len() - 32);
    ensure!(&Sha256::digest(body)[..] == checksum, "checksum");
    let count = u32::from_le_bytes(take(&mut body, 4)?.try_into()?) as usize;
    ensure!(count <= MAX_ITEMS, "count");
    let mut items = VecDeque::new();
    let mut payload = 0;
    for i in 0..count {
        let header = take(&mut body, 18)?;
        let source = match header[0] {
            0 => Source::Clipboard,
            1 => Source::Capture,
            2 => Source::Recording,
            _ => anyhow::bail!("source"),
        };
        ensure!(header[1] < 8, "flags");
        let format = u16::from_le_bytes(header[2..4].try_into()?);
        let limit = match format {
            CF_DIBV5 => MAX_IMAGE_BYTES + 124,
            CF_HDROP | CF_UNICODETEXT => MAX_TEXT_BYTES,
            _ => anyhow::bail!("format"),
        };
        let created_ms = u64::from_le_bytes(header[4..12].try_into()?);
        let tag_len = u16::from_le_bytes(header[12..14].try_into()?) as usize;
        let data_len = u32::from_le_bytes(header[14..18].try_into()?) as usize;
        payload += data_len;
        ensure!(
            payload <= MAX_HISTORY && (1..=limit).contains(&data_len),
            "payload"
        );
        ensure!(tag_len <= MAX_TAG, "tag");
        let tag = std::str::from_utf8(take(&mut body, tag_len)?)?;
        ensure!(valid_labels(tag), "tag");
        let row = Row {
            source,
            format,
            created_ms,
            favorite: header[1] & 1 != 0,
            pinned: header[1] & 2 != 0,
            tag: tag.to_owned(),
            data: take(&mut body, data_len)?.into(),
            rich: if header[1] & 4 != 0 {
                ensure!(matches!(format, CF_UNICODETEXT | CF_DIBV5), "format");
                let len = u32::from_le_bytes(take(&mut body, 4)?.try_into()?) as usize;
                ensure!(len <= rich::MAX_HTML, "html");
                let doc = rich::Document::parse(take(&mut body, len)?, None)
                    .ok_or_else(|| anyhow::anyhow!("html"))?;
                payload += doc.bytes();
                ensure!(payload <= MAX_HISTORY, "payload");
                Some(std::sync::Arc::new(doc))
            } else {
                None
            },
        };
        items.push_back(row.item(u32::MAX - i as u32)?);
    }
    let catalog = if body.is_empty() {
        Catalog::legacy(&items)
    } else {
        let labels = body
            .strip_prefix(CATEGORIES)
            .ok_or_else(|| anyhow::anyhow!("trailing bytes"))?;
        ensure!(labels.len() <= MAX_CATALOG, "categories");
        Catalog::parse(std::str::from_utf8(labels)?).ok_or_else(|| anyhow::anyhow!("categories"))?
    };
    Ok((items, catalog))
}

fn unpack(file: File) -> Result<(bool, Vec<u8>)> {
    let len = file.metadata()?.len();
    ensure!(len <= FILE_LIMIT as u64, "length");
    let mut bytes = Vec::with_capacity(len as usize);
    file.take(FILE_LIMIT as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 == len && bytes.starts_with(MAGIC),
        "archive"
    );
    let mut payload = &bytes[MAGIC.len()..];
    match take(&mut payload, 1)?[0] {
        0 => {
            bytes.drain(..MAGIC.len() + 1);
            Ok((false, bytes))
        }
        1 => Ok((true, dpapi::transform(payload, false)?)),
        _ => anyhow::bail!("mode"),
    }
}

pub(super) fn read(path: &Path) -> Result<Option<(bool, VecDeque<Item>, Catalog)>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let (protected, payload) = unpack(file)?;
    let (items, catalog) = decode(&payload)?;
    Ok(Some((protected, items, catalog)))
}

pub(super) fn erase(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

pub(super) fn write(path: &Path, rows: &[Row], catalog: &Catalog, protect: bool) -> Result<()> {
    if rows.is_empty() && catalog.is_empty() {
        return erase(path);
    }
    let parent = path.parent().ok_or_else(|| anyhow::anyhow!("parent"))?;
    let bytes = encode(rows, catalog)?;
    fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(MAGIC)?;
    temp.write_all(&[u8::from(protect)])?;
    if protect {
        temp.write_all(&dpapi::transform(&bytes, true)?)?;
    } else {
        temp.write_all(&bytes)?;
    }
    temp.flush()?;
    temp.as_file().sync_all()?;
    // Read back using the same account before replacing the sole good copy.
    // Even a failed encryption-mode switch leaves the old file untouched.
    let (mode, verified) = unpack(temp.reopen()?)?;
    ensure!(mode == protect && bytes == verified, "verify");
    temp.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::history::Content;
    #[test]
    fn mixed_parts_survive_the_normal_archive_without_links() -> Result<()> {
        let image = Content::Image(image::RgbaImage::new(12, 5));
        let doc = rich::Document::parse(
            b"<div>first</div><img src='unused'><div>last</div>",
            Some(&image),
        )
        .unwrap();
        let mut entry = Item::from_content(1, &doc.plain().unwrap());
        entry.rich = Some(std::sync::Arc::new(doc));
        let rows = VecDeque::from([entry]);
        let bytes = encode(&Row::snapshot(&rows), &Catalog::default())?;
        let (restored, _) = decode(&bytes)?;
        assert!(rich::same(&rows[0], &restored[0]));
        assert_eq!(restored[0].rich.as_ref().unwrap().parts.len(), 3);
        Ok(())
    }

    #[test]
    fn old_labels_and_multiline_annotations_round_trip_in_memory() -> Result<()> {
        let mut item = Item::from_content(1, &Content::Text("data".into()));
        for labels in [
            "legacy".to_string(),
            format!("\u{1f}group\n{}\n{}", "a".repeat(80), "b".repeat(80)),
        ] {
            item.tag = labels.clone();
            let rows = VecDeque::from([item]);
            let bytes = encode(&Row::snapshot(&rows), &Catalog::default())?;
            item = decode(&bytes)?.0.pop_front().unwrap();
            assert_eq!(item.tag, labels);
        }
        assert!(!valid_labels(&"a".repeat(81)));
        assert!(!valid_labels(&"a\n".repeat(MAX_LABELS + 1)));
        Ok(())
    }
}
