use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{Item, Settings};

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Saved {
    pub next_id: u64,
    pub settings: Settings,
    pub items: Vec<Item>,
    /// Encrypted browser sessions of unfinished downloads, by download id.
    #[serde(default)]
    pub sessions: HashMap<u64, String>,
    #[serde(default)]
    pub extension_seen: bool,
}

impl Saved {
    pub fn new(download_dir: PathBuf) -> Self {
        Self {
            next_id: 1,
            settings: Settings {
                download_dir,
                connections: 8,
                max_active: 3,
                close_to_tray: true,
                extension_tip: true,
                sort_by_type: true,
                folders: HashMap::new(),
                ask_from_browser: true,
                show_details: true,
                check_for_updates: true,
                continue_downloads: true,
                keep_awake: true,
                limit_speed: false,
                speed_limit: crate::two_megabytes(),
                schedule_from: 0,
                schedule_until: crate::six_in_the_morning(),
            },
            items: Vec::new(),
            sessions: HashMap::new(),
            extension_seen: false,
        }
    }
}

/// `None` means there is no usable list. An unreadable one is kept under another name.
pub fn load(path: &Path) -> io::Result<Option<Saved>> {
    let bytes = match std::fs::read(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    match serde_json::from_slice(&bytes) {
        Ok(saved) => Ok(Some(saved)),
        Err(_) => {
            std::fs::rename(path, path.with_extension("damaged.json"))?;
            Ok(None)
        }
    }
}

pub fn save(path: &Path, saved: &Saved) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    let mut file = File::create(&tmp)?;
    file.write_all(&serde_json::to_vec_pretty(saved)?)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(tmp, path)
}
