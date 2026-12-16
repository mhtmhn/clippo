use super::*;
use std::thread;
use tempfile::tempdir;

fn text(value: &str) -> Capture {
    Capture::read("text/plain", value.as_bytes())
        .unwrap()
        .unwrap()
}

fn png() -> Vec<u8> {
    let image = image::RgbImage::from_pixel(12, 7, image::Rgb([12, 129, 64]));
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, ImageFormat::Png).unwrap();
    out.into_inner()
}

fn image() -> Capture {
    Capture::read("image/png", png().as_slice())
        .unwrap()
        .unwrap()
}

#[test]
fn unicode_literal_search_and_recency_survive_restart() -> Result<()> {
    let tmp = tempdir()?;
    let body = format!("{}Über\n100%_done", "ab".repeat(200));
    let mut store = Store::open(tmp.path().into())?;
    store.save(text(&body), 10)?;
    store.save(text("another clip"), 20)?;
    store.save(text(&body), 30)?;
    store.save(text(&body), 5)?;
    drop(store);
    let store = Store::open(tmp.path().into())?;
    let items = store.search("ÜBER\n100%_", 10, false)?;
    assert_eq!(items.len(), 1);
    assert_eq!(store.text(items[0].id)?, body);
    let all = store.search("", 10, false)?;
    assert_eq!(all.len(), 2);
    assert_eq!(all[1].id, items[0].id);
    assert_eq!(all[1].seen, 30);
    assert_eq!(store.current()?.unwrap().id, items[0].id);
    Ok(())
}

#[test]
fn byte_and_count_eviction_reclaim_original_files() -> Result<()> {
    let tmp = tempdir()?;
    let mut store = Store::open(tmp.path().into())?;
    store.items = 2;
    store.save(image(), 1)?;
    let item = store.search("PNG", 1, false)?.pop().unwrap();
    assert!(item.title.contains("12 × 7"));
    assert!(item.thumbnail.is_some());
    let path = store.image_path(&item.filename.unwrap());
    assert_eq!(fs::read(&path)?, png());
    store.save(image(), 2)?;
    assert_eq!(store.stats()?.0, 1);
    store.save(text("one"), 3)?;
    store.save(text("two"), 4)?;
    assert!(!path.exists());
    assert_eq!(store.stats()?, (2, 6));
    store.budget = 5;
    store.save(text("12345"), 5)?;
    assert_eq!(store.stats()?, (1, 5));
    store.clear()?;
    assert_eq!(store.stats()?, (0, 0));
    Ok(())
}

#[test]
fn parallel_capture_is_consistent_and_orphans_are_reclaimed() -> Result<()> {
    let tmp = tempdir()?;
    let workers: Vec<_> = (0..8)
        .map(|n| {
            let root = tmp.path().to_owned();
            thread::spawn(move || -> Result<()> {
                let mut s = Store::open(root)?;
                s.save(image(), n)?;
                s.save(text(&format!("item {n}")), n)?;
                Ok(())
            })
        })
        .collect();
    for worker in workers {
        worker.join().unwrap()?;
    }
    let images = tmp.path().join("images");
    fs::write(images.join(".tmp-abandoned"), b"partial")?;
    fs::write(images.join("clippo-orphan.png"), png())?;
    let mut store = Store::open(tmp.path().into())?;
    assert_eq!(store.stats()?.0, 9);
    assert_eq!(fs::read_dir(&images)?.count(), 1);
    let item = store.search("image", 1, false)?.pop().unwrap();
    assert_eq!(item.seen, 7);
    store.edit(&[item.id], Edit::Delete)?;
    assert_eq!(fs::read_dir(images)?.count(), 0);
    Ok(())
}

#[test]
fn invalid_and_oversize_inputs_do_not_create_history() {
    assert!(Capture::read("text/plain", &b""[..]).unwrap().is_none());
    assert!(
        Capture::read("text/plain", std::io::repeat(b'x').take(TEXT_LIMIT + 1))
            .unwrap()
            .is_none()
    );
    assert!(
        Capture::read("image/png", std::io::repeat(0).take(IMAGE_LIMIT + 1))
            .unwrap()
            .is_none()
    );
    assert!(Capture::read("image/png", &b"invalid"[..]).is_err());
    assert!(Capture::read("text/plain", &[0xff][..]).is_err());
}

#[test]
fn deleted_ids_are_not_reused_by_stale_rows() -> Result<()> {
    let tmp = tempdir()?;
    let mut s = Store::open(tmp.path().into())?;
    s.save(text("first"), 1)?;
    let id = s.search("", 1, false)?[0].id;
    s.clear()?;
    s.save(text("second"), 2)?;
    assert!(s.text(id).is_err());
    s.edit(&[id], Edit::Delete)?;
    assert_eq!(s.stats()?.0, 1);
    Ok(())
}

#[test]
fn file_groups_deduplicate_across_order_and_formats_without_touching_originals() -> Result<()> {
    let tmp = tempdir()?;
    let folder = tmp.path().join("folder with spaces");
    fs::create_dir(&folder)?;
    let path = folder.join("original.txt");
    fs::write(&path, b"keep me")?;
    let a = gio::File::for_path(&folder).uri();
    let b = gio::File::for_path(&path).uri();
    let mut store = Store::open(tmp.path().join("history"))?;
    let from_nautilus = format!("cut\n{a}\n{b}\n{a}");
    store.save(
        Capture::read("x-special/gnome-copied-files", from_nautilus.as_bytes())?.unwrap(),
        20,
    )?;
    let first = store.current()?.unwrap();
    let uri_list = format!("# offered by source\r\n{b}\r\n{a}\r\n");
    store.save(
        Capture::read("text/uri-list", uri_list.as_bytes())?.unwrap(),
        30,
    )?;
    assert_eq!(store.stats()?.0, 1);
    assert_eq!(store.current()?.unwrap().id, first.id);
    assert_eq!(store.text(first.id)?, format!("{a}\n{b}"));
    assert_eq!(store.search("folder with spaces", 20, false)?.len(), 1);
    store.edit(&[first.id], Edit::Trash)?;
    assert!(store.current()?.is_none());
    assert_eq!(store.search("", 20, true)?.len(), 1);
    store.edit(&[first.id], Edit::Restore)?;
    assert_eq!(store.stats()?.0, 1);
    store.edit(&[first.id], Edit::Delete)?;
    assert!(folder.exists());
    assert_eq!(fs::read(path)?, b"keep me");
    Ok(())
}

#[test]
fn selecting_and_bulk_restoring_keep_history_in_its_original_order() -> Result<()> {
    let tmp = tempdir()?;
    let mut s = Store::open(tmp.path().into())?;
    for (n, v) in ["one", "two", "three"].iter().enumerate() {
        s.save(text(v), n as i64 + 1)?;
    }
    let ids = |s: &Store| -> Result<Vec<i64>> {
        Ok(s.search("", 10, false)?.into_iter().map(|i| i.id).collect())
    };
    let before = ids(&s)?;
    s.select(Some(before[2]), 100)?;
    assert_eq!(s.current()?.unwrap().id, before[2]);
    assert_eq!(ids(&s)?, before);
    s.select(None, 99)?;
    assert!(s.current()?.is_some());
    s.edit(&before[1..], Edit::Trash)?;
    assert_eq!(s.stats()?.0, 1);
    drop(s);
    let mut s = Store::open(tmp.path().into())?;
    assert_eq!(s.search("", 10, true)?.len(), 2);
    s.edit(&before[1..], Edit::Restore)?;
    assert_eq!(ids(&s)?, before);
    Ok(())
}

#[test]
fn migration_preserves_old_history() -> Result<()> {
    let root = tempdir()?;
    let db = Connection::open(root.path().join("history.sqlite3"))?;
    db.execute_batch("CREATE TABLE clips (id INTEGER PRIMARY KEY AUTOINCREMENT,digest TEXT UNIQUE NOT NULL,mime TEXT NOT NULL,body TEXT, description TEXT NOT NULL, filename TEXT UNIQUE,thumb BLOB,bytes INTEGER NOT NULL,seen INTEGER NOT NULL);
        INSERT INTO clips(digest,mime,body,description,bytes,seen) VALUES('legacy','text/plain','old clip','',8,42);")?;
    drop(db);
    let s = Store::open(root.path().into())?;
    assert_eq!(s.search("", 10, false)?[0].title, "old clip");
    Ok(())
}

#[test]
fn grouped_clipboard_is_references_only_and_replaced_atomically() -> Result<()> {
    let tmp = tempdir()?;
    let mut s = Store::open(tmp.path().into())?;
    s.save(text("one"), 1)?;
    s.save(text("two"), 2)?;
    let before = s.stats()?;
    let ids: Vec<_> = s.search("", 10, false)?.iter().map(|i| i.id).collect();
    s.select_group(&ids, 5)?;
    assert_eq!(s.current_items()?.len(), 2);
    assert_eq!(s.stats()?, before);
    s.select(None, 4)?;
    assert_eq!(s.current_items()?.len(), 2);
    s.edit(&[ids[1]], Edit::Trash)?;
    assert!(s.current_items()?.is_empty());
    s.save(text("three"), 10)?;
    assert_eq!(s.current_items()?.len(), 1);
    Ok(())
}
