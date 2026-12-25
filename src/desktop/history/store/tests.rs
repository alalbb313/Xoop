use super::*;
use image::{Rgba, RgbaImage};
use std::{
    fs,
    time::{Duration, Instant},
};

fn text(id: u32, text: &str) -> Item {
    Item::from_content(id, &Content::Text(text.to_owned()))
}

fn config() -> ClipboardConfig {
    ClipboardConfig {
        persist: true,
        ..Default::default()
    }
}

fn test_store(path: &Path) -> Result<Store> {
    let mut store = Store::default();
    store.io = Some(Io::start(path.to_owned())?);
    Ok(store)
}

fn loaded(store: &mut Store) -> VecDeque<Item> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some((rows, _)) = store.loaded() {
            return rows;
        }
        assert_eq!(store.error(), None);
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn memory_only_never_starts_file_io() {
    let mut storage = Store::default();
    let cfg = ClipboardConfig::default();
    storage.open(cfg, false);
    let catalog = Catalog::parse("\u{1f}private").unwrap();
    storage.observe(&VecDeque::from([text(1, "local")]), &catalog, cfg);
    assert!(storage.io.is_none() && storage.rows.is_empty() && storage.catalog.names.is_empty());
}

#[test]
fn empty_categories_persist_with_order_icon_and_title_and_can_be_removed() -> Result<()> {
    let dir = tempfile::tempdir_in(".")?;
    let path = dir.path().join("archive");
    let mut store = test_store(&path)?;
    let labels = "\u{1f}Zebra\u{1e}2:1:🍐\n\u{1f}A,B";
    let catalog = Catalog::parse(labels).unwrap();
    store.open(config(), false);
    assert!(loaded(&mut store).is_empty());
    store.observe(&VecDeque::new(), &catalog, config());
    drop(store);
    let mut store = test_store(&path)?;
    store.open(config(), false);
    assert!(loaded(&mut store).is_empty());
    assert_eq!(store.catalog.serialize(), labels);
    store.observe(&VecDeque::new(), &Catalog::default(), config());
    drop(store);
    assert!(!path.exists());
    Ok(())
}

#[test]
fn legacy_categories_survive_expiry_and_shutdown_during_the_first_read() -> Result<()> {
    let dir = tempfile::tempdir_in(".")?;
    let path = dir.path().join("archive");
    let mut stale = text(1, "expires");
    stale.tag = "\u{1f}work\u{1e}1:0:⭐\nordinary tag".into();
    stale.created_ms = 1;
    let rows = Row::snapshot(&VecDeque::from([stale]));
    archive::write(&path, &rows, &Catalog::default(), false)?;
    let cfg = ClipboardConfig {
        days: 1,
        ..config()
    };
    let mut store = test_store(&path)?;
    store.open(cfg, false);
    let catalog = Catalog::parse("\u{1f}new").unwrap();
    store.observe(&VecDeque::new(), &catalog, cfg);
    drop(store);
    let (_, entries, catalog) = archive::read(&path)?.unwrap();
    assert!(entries.is_empty());
    assert_eq!(catalog.serialize(), "\u{1f}new\n\u{1f}work\u{1e}1:0:⭐");
    Ok(())
}

#[test]
fn retention_is_in_days_with_a_safe_default_and_protects_favorites() -> Result<()> {
    const DAY: u64 = 86_400_000;
    for days in [-1, 0, 3334] {
        assert_eq!(cutoff(4000 * DAY, days), 0);
    }
    for days in [1, 7, 30, 60, 3333] {
        assert_eq!(cutoff(4000 * DAY, days), (4000 - days as u64) * DAY);
    }
    let dir = tempfile::tempdir_in(".")?;
    let path = dir.path().join("archive");
    let mut expired = text(1, "old");
    expired.created_ms = now() - 8 * DAY;
    expired.pinned = true;
    let mut keep = text(2, "favorite");
    keep.created_ms = expired.created_ms;
    keep.favorite = true;
    let rows = VecDeque::from([text(3, "new"), keep, expired]);
    archive::write(&path, &Row::snapshot(&rows), &Catalog::default(), false)?;
    let mut cfg = config();
    cfg.days = 7;
    let (filtered, _) = load(&path, cfg, true).unwrap();
    assert_eq!(filtered.len(), 2);
    assert!(filtered[1].favorite);
    assert_eq!(archive::read(&path)?.unwrap().1.len(), 2);
    Ok(())
}

#[test]
fn restores_canonical_payloads_tags_and_sources_without_opening_file_references() -> Result<()> {
    let dir = tempfile::tempdir_in(".")?;
    let path = dir.path().join("archive");
    let image = RgbaImage::from_pixel(5, 6, Rgba([40, 60, 10, 128]));
    let mut rows = VecDeque::from([
        text(1, "午餐 🥗"),
        Item::from_content(2, &Content::Image(image)),
        Item::from_content(3, &Content::Files(vec!["never-opened.mp4".into()])),
    ]);
    rows[0].favorite = true;
    rows[0].tag = "示例".into();
    rows[1].source = Source::Capture;
    rows[2].source = Source::Recording;
    rows[2].pinned = true;
    archive::write(&path, &Row::snapshot(&rows), &Catalog::default(), false)?;
    let (protected, restored, _) = archive::read(&path)?.unwrap();
    assert!(!protected);
    assert_eq!(restored.len(), rows.len());
    for (before, after) in rows.iter().zip(restored) {
        assert_eq!(before.created_ms, after.created_ms);
        assert_eq!(before.data, after.data);
        assert_eq!(before.tag, after.tag);
        assert_eq!(before.pinned, after.pinned);
        assert_eq!(before.favorite, after.favorite);
        assert!(before.source == after.source);
    }
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    Ok(())
}

#[test]
fn new_copies_win_the_startup_race_and_keep_saved_tags() {
    let mut old = text(7, "copied");
    old.tag = "work".into();
    old.favorite = true;
    old.created_ms = 1;
    let saved = VecDeque::from([old, text(1, "other")]);
    let mut current = VecDeque::from([text(1, "copied")]);
    merge(&mut current, saved);
    assert_eq!(current.len(), 2);
    assert_eq!(current[0].id, 1);
    assert_ne!(current[1].id, 1);
    assert_eq!(current[0].tag, "work");
    assert!(current[0].favorite && current[0].created_ms > 1);
}

#[test]
fn shutdown_during_first_read_merges_new_rows_and_does_not_clear_saved_history() -> Result<()> {
    let dir = tempfile::tempdir_in(".")?;
    let path = dir.path().join("archive");
    let saved = VecDeque::from([text(1, "saved")]);
    archive::write(&path, &Row::snapshot(&saved), &Catalog::default(), false)?;
    let mut storage = test_store(&path)?;
    storage.open(config(), false);
    storage.observe(
        &VecDeque::from([text(2, "recent")]),
        &Catalog::default(),
        config(),
    );
    storage.close();
    drop(storage);
    let (_, rows, _) = archive::read(&path)?.unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].title, "recent");
    assert_eq!(rows[1].title, "saved");
    Ok(())
}

#[test]
fn latest_snapshot_wins_and_explicit_clear_removes_the_local_archive() -> Result<()> {
    let dir = tempfile::tempdir_in(".")?;
    let path = dir.path().join("archive");
    let mut storage = test_store(&path)?;
    storage.open(config(), false);
    assert!(loaded(&mut storage).is_empty());
    let mut live = VecDeque::from([text(1, "row")]);
    for i in 0..15 {
        live[0].tag = i.to_string();
        storage.observe(&live, &Catalog::default(), config());
    }
    storage.close();
    storage.open(config(), false);
    assert_eq!(loaded(&mut storage)[0].tag, "14");
    storage.observe(
        &VecDeque::from([text(2, "pending")]),
        &Catalog::default(),
        config(),
    );
    storage.clear(true);
    drop(storage);
    assert_eq!(fs::read_dir(dir.path())?.count(), 0);
    Ok(())
}

#[test]
fn retention_changes_without_a_watcher_do_not_restore_rows_into_the_panel() -> Result<()> {
    let dir = tempfile::tempdir_in(".")?;
    let path = dir.path().join("archive");
    let mut stale = text(1, "stale");
    stale.created_ms = 1;
    let saved = VecDeque::from([stale, text(2, "recent")]);
    archive::write(&path, &Row::snapshot(&saved), &Catalog::default(), false)?;
    let mut storage = test_store(&path)?;
    storage.update_existing(
        ClipboardConfig {
            days: 1,
            ..config()
        },
        false,
    );
    assert!(storage.loaded().is_none());
    assert!(storage.rows.is_empty() && !storage.active);
    drop(storage);
    let (_, rows, _) = archive::read(&path)?.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].title, "recent");
    Ok(())
}

#[test]
fn damaged_file_is_reported_and_left_untouched_until_explicit_clear() -> Result<()> {
    let dir = tempfile::tempdir_in(".")?;
    let path = dir.path().join("archive");
    let mut saved = VecDeque::from([text(1, "saved")]);
    archive::write(&path, &Row::snapshot(&saved), &Catalog::default(), false)?;
    let mut bytes = fs::read(&path)?;
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&path, &bytes)?;
    let mut storage = test_store(&path)?;
    storage.open(config(), false);
    let limit = Instant::now() + Duration::from_secs(5);
    while storage.opening.is_some() {
        assert!(storage.loaded().is_none());
        assert!(Instant::now() < limit);
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(storage.error(), Some(READ));
    saved.push_front(text(2, "new"));
    storage.observe(&saved, &Catalog::default(), config());
    assert_eq!(fs::read(&path)?, bytes);
    storage.clear(false);
    drop(storage);
    assert!(!path.exists());
    Ok(())
}

#[test]
fn failed_read_cannot_replace_the_only_copy_even_during_shutdown() -> Result<()> {
    let dir = tempfile::tempdir_in(".")?;
    let path = dir.path().join("archive");
    let mut bytes = b"XoopClip\x01\x01invalid DPAPI payload".to_vec();
    for _ in 0..2 {
        fs::write(&path, &bytes)?;
        let mut storage = test_store(&path)?;
        storage.open(config(), true);
        storage.observe(
            &VecDeque::from([text(1, "other")]),
            &Catalog::default(),
            config(),
        );
        drop(storage);
        assert_eq!(fs::read(&path)?, bytes);
        bytes = b"XoopClip\x01\x00truncated plaintext".to_vec();
    }
    Ok(())
}

#[cfg(windows)]
#[test]
fn protected_migration_round_trips_only_with_explicit_downgrade() -> Result<()> {
    let dir = tempfile::tempdir_in(".")?;
    let path = dir.path().join("archive");
    let rows = VecDeque::from([text(1, "synthetic document for DPAPI")]);
    let catalog = Catalog::parse("\u{1f}private custom category").unwrap();
    archive::write(&path, &Row::snapshot(&rows), &catalog, false)?;
    let encrypted = ClipboardConfig {
        encrypt: true,
        ..config()
    };
    assert_eq!(load(&path, encrypted, true).unwrap().0.len(), 1);
    assert!(archive::read(&path)?.unwrap().0);
    let bytes = fs::read(&path)?;
    let label = catalog.serialize();
    assert!(!bytes.windows(label.len()).any(|w| w == label.as_bytes()));
    assert!(
        !bytes
            .windows(rows[0].data.len())
            .any(|w| w == &*rows[0].data)
    );
    assert!(matches!(load(&path, config(), false), Err(READ)));
    assert_eq!(fs::read(&path)?, bytes);
    assert_eq!(load(&path, config(), true).unwrap().0[0].data, rows[0].data);
    let (protected, _, restored) = archive::read(&path)?.unwrap();
    assert!(!protected);
    assert_eq!(restored.serialize(), label);
    Ok(())
}
