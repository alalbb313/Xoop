//! Persistent card and note records. Keep existing data fields intact when editing.
#[path = "cards.rs"]
pub(super) mod cards;
use super::Content;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;
use std::{
    collections::BTreeMap,
    fs,
    io::{BufWriter, Write},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Serialize, Deserialize, Clone)]
enum Body {
    Text(String),
    Files(Vec<String>),
    Image(String, u32, u32),
    Recording(String),
}
#[derive(Serialize, Deserialize, Clone)]
struct Record {
    id: String,
    time: i64,
    body: Body,
    tags: String,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}
impl Record {
    fn new(body: Body, tags: String) -> Self {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let id = format!("x{:x}", now.as_nanos());
        Self {
            id,
            time: now.as_millis() as i64,
            body,
            tags,
            extra: BTreeMap::new(),
        }
    }
    fn path(&self) -> &str {
        match &self.body {
            Body::Image(path, ..) | Body::Recording(path) => path,
            Body::Files(paths) => paths.first().map_or("", String::as_str),
            _ => "",
        }
    }
}
#[derive(Clone, Default, Serialize, Deserialize)]
struct Saved {
    local: BTreeMap<String, Value>,
    records: Vec<Record>,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}
pub(super) struct Store {
    dir: PathBuf,
    saved: Saved,
}
impl Store {
    pub fn load(dir: PathBuf) -> Result<Self> {
        let saved = match fs::read(dir.join("data/state.json")) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Saved::default(),
            Err(e) => return Err(e.into()),
        };
        Ok(Self { dir, saved })
    }
    fn save(&self) -> Result<()> {
        let dir = self.dir.join("data");
        let mut file = tempfile::NamedTempFile::new_in(&dir)?;
        {
            let mut out = BufWriter::new(&mut file);
            serde_json::to_writer(&mut out, &self.saved)?;
            out.flush()?;
        }
        file.persist(dir.join("state.json"))?;
        Ok(())
    }
    fn find(&self, id: &str) -> Option<&Record> {
        self.saved.records.iter().find(|r| r.id == id)
    }
}

#[test]
fn existing_notes_and_unknown_metadata_survive_a_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("data")).unwrap();
    let path = dir.path().join("data/state.json");
    let existing = serde_json::json!({
        "local":{"rack.notes":{}, "clipCategories":["work"]},
        "records":[{"id":"a","time":1,"body":{"Text":"first"},"tags":"red","custom":17}],
        "version":3
    });
    fs::write(&path, serde_json::to_vec(&existing).unwrap()).unwrap();
    let store = Store::load(dir.path().to_owned()).unwrap();
    assert!(matches!(&store.find("a").unwrap().body, Body::Text(t) if t == "first"));
    store.save().unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(path).unwrap()).unwrap(),
        existing
    );
}
