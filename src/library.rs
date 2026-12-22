//! Persistent Library, Collections & Auto-Scan Folder Manager for PDF Studio (MIT License).
//!
//! Stores:
//! - Recently opened files (Row 1 of Library view) with last-read page & timestamp
//! - User-created Collections (e.g., "Sách Toán", "Tài liệu", "Yêu thích")
//! - Manually added files AND watched folders that auto-scan recursively for `.pdf`, `.epub`, `.mobi`, `.docx`

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LibraryDocKind {
    Pdf,
    Epub,
    Mobi,
    Docx,
}

impl LibraryDocKind {
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "pdf" => Some(Self::Pdf),
            "epub" => Some(Self::Epub),
            "mobi" | "prc" | "azw" => Some(Self::Mobi),
            "docx" => Some(Self::Docx),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Pdf => "PDF",
            Self::Epub => "EPUB",
            Self::Mobi => "MOBI",
            Self::Docx => "DOCX",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryItem {
    pub path: String,
    pub title: String,
    pub kind: LibraryDocKind,
    pub file_size_bytes: u64,
    pub last_page: usize,
    pub total_pages: usize,
    pub last_opened_epoch: u64,
    pub added_epoch: u64,
    pub collections: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchedFolder {
    pub folder_path: String,
    pub collection_name: Option<String>,
    pub recursive: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LibraryStore {
    pub collections: Vec<String>,
    pub watched_folders: Vec<WatchedFolder>,
    pub items: Vec<LibraryItem>,
    pub recent_paths: Vec<String>,
}

fn now_epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn library_file_path() -> Option<PathBuf> {
    std::env::var("APPDATA")
        .ok()
        .map(|base| PathBuf::from(base).join("PDFStudio").join("library.json"))
}

fn normalize_path_key(p: &Path) -> String {
    p.to_string_lossy().to_ascii_lowercase()
}

impl LibraryStore {
    pub fn load() -> Self {
        let mut store = if let Some(path) = library_file_path() {
            fs::read_to_string(&path)
                .ok()
                .and_then(|raw| serde_json::from_str::<Self>(&raw).ok())
                .unwrap_or_default()
        } else {
            Self::default()
        };
        // Auto-refresh watched folders on startup so newly dropped files appear automatically!
        store.rescan_watched_folders();
        store
    }

    pub fn save(&self) {
        if let Some(path) = library_file_path() {
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if let Ok(json) = serde_json::to_string_pretty(self) {
                let _ = fs::write(path, json);
            }
        }
    }

    pub fn create_collection(&mut self, name: &str) -> bool {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return false;
        }
        if self.collections.iter().any(|c| c.eq_ignore_ascii_case(trimmed)) {
            return false;
        }
        self.collections.push(trimmed.to_string());
        true
    }

    pub fn delete_collection(&mut self, name: &str) {
        self.collections.retain(|c| !c.eq_ignore_ascii_case(name));
        for item in &mut self.items {
            item.collections.retain(|c| !c.eq_ignore_ascii_case(name));
        }
        for wf in &mut self.watched_folders {
            if wf.collection_name.as_deref().map(|c| c.eq_ignore_ascii_case(name)).unwrap_or(false) {
                wf.collection_name = None;
            }
        }
    }

    /// Adds a single file to the library (optionally tagging it into a collection).
    pub fn add_file(&mut self, path: &Path, collection: Option<&str>) -> bool {
        let Some(kind) = LibraryDocKind::from_path(path) else {
            return false;
        };
        if !path.is_file() {
            return false;
        }
        let key = normalize_path_key(path);
        let size = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        let title = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Untitled")
            .to_string();

        if let Some(col) = collection {
            self.create_collection(col);
        }

        if let Some(existing) = self.items.iter_mut().find(|it| normalize_path_key(Path::new(&it.path)) == key) {
            existing.file_size_bytes = size;
            if let Some(col) = collection {
                let col_t = col.trim();
                if !col_t.is_empty() && !existing.collections.iter().any(|c| c.eq_ignore_ascii_case(col_t)) {
                    existing.collections.push(col_t.to_string());
                }
            }
            return true;
        }

        let mut cols = Vec::new();
        if let Some(col) = collection {
            let col_t = col.trim();
            if !col_t.is_empty() {
                cols.push(col_t.to_string());
            }
        }
        self.items.push(LibraryItem {
            path: path.to_string_lossy().to_string(),
            title,
            kind,
            file_size_bytes: size,
            last_page: 0,
            total_pages: 0,
            last_opened_epoch: 0,
            added_epoch: now_epoch(),
            collections: cols,
        });
        true
    }

    /// Registers a folder for automatic scanning and scans it immediately. Returns count of files added/found.
    pub fn add_watched_folder(&mut self, folder: &Path, collection: Option<&str>, recursive: bool) -> usize {
        if !folder.is_dir() {
            return 0;
        }
        let key = normalize_path_key(folder);
        let col_opt = collection
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if let Some(ref c) = col_opt {
            self.create_collection(c);
        }

        if let Some(wf) = self
            .watched_folders
            .iter_mut()
            .find(|w| normalize_path_key(Path::new(&w.folder_path)) == key)
        {
            wf.collection_name = col_opt.clone();
            wf.recursive = recursive;
        } else {
            self.watched_folders.push(WatchedFolder {
                folder_path: folder.to_string_lossy().to_string(),
                collection_name: col_opt.clone(),
                recursive,
            });
        }
        self.scan_folder_into_library(folder, col_opt.as_deref(), recursive)
    }

    pub fn remove_watched_folder(&mut self, folder_path: &str) {
        let key = folder_path.to_ascii_lowercase();
        self.watched_folders
            .retain(|w| w.folder_path.to_ascii_lowercase() != key);
    }

    pub fn rescan_watched_folders(&mut self) -> usize {
        let folders = self.watched_folders.clone();
        let mut total = 0usize;
        for wf in folders {
            let p = PathBuf::from(&wf.folder_path);
            if p.is_dir() {
                total += self.scan_folder_into_library(&p, wf.collection_name.as_deref(), wf.recursive);
            }
        }
        total
    }

    fn scan_folder_into_library(&mut self, dir: &Path, collection: Option<&str>, recursive: bool) -> usize {
        let mut found = Vec::new();
        collect_supported_files(dir, recursive, 0, &mut found);
        let mut added = 0usize;
        for p in found {
            if self.add_file(&p, collection) {
                added += 1;
            }
        }
        added
    }

    /// Records that a document was opened (puts it at the front of Row 1 "Recently Opened" & ensures it's tracked).
    pub fn record_opened(&mut self, path: &Path, total_pages: usize) {
        let Some(kind) = LibraryDocKind::from_path(path) else {
            return;
        };
        let key = normalize_path_key(path);
        let now = now_epoch();

        // Update recent list (keep up to 12 most recent)
        self.recent_paths
            .retain(|p| normalize_path_key(Path::new(p)) != key);
        self.recent_paths.insert(0, path.to_string_lossy().to_string());
        self.recent_paths.truncate(12);

        if let Some(existing) = self
            .items
            .iter_mut()
            .find(|it| normalize_path_key(Path::new(&it.path)) == key)
        {
            existing.last_opened_epoch = now;
            if total_pages > 0 {
                existing.total_pages = total_pages;
            }
            existing.file_size_bytes = fs::metadata(path).map(|m| m.len()).unwrap_or(existing.file_size_bytes);
        } else {
            let title = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Untitled")
                .to_string();
            let size = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
            self.items.push(LibraryItem {
                path: path.to_string_lossy().to_string(),
                title,
                kind,
                file_size_bytes: size,
                last_page: 0,
                total_pages,
                last_opened_epoch: now,
                added_epoch: now,
                collections: Vec::new(),
            });
        }
    }

    pub fn update_progress(&mut self, path: &Path, current_page: usize, total_pages: usize) {
        let key = normalize_path_key(path);
        if let Some(item) = self
            .items
            .iter_mut()
            .find(|it| normalize_path_key(Path::new(&it.path)) == key)
        {
            item.last_page = current_page;
            if total_pages > 0 {
                item.total_pages = total_pages;
            }
        }
    }

    pub fn toggle_item_collection(&mut self, path: &str, collection: &str) {
        let key = path.to_ascii_lowercase();
        if let Some(item) = self.items.iter_mut().find(|it| it.path.to_ascii_lowercase() == key) {
            if let Some(pos) = item.collections.iter().position(|c| c.eq_ignore_ascii_case(collection)) {
                item.collections.remove(pos);
            } else {
                item.collections.push(collection.to_string());
            }
        }
    }

    pub fn remove_item(&mut self, path: &str) {
        let key = path.to_ascii_lowercase();
        self.items.retain(|it| it.path.to_ascii_lowercase() != key);
        self.recent_paths.retain(|p| p.to_ascii_lowercase() != key);
    }

    /// Returns items for Row 1 (Recently Opened), ordered newest-first.
    pub fn recent_items(&self) -> Vec<LibraryItem> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for rp in &self.recent_paths {
            let key = rp.to_ascii_lowercase();
            if !seen.insert(key.clone()) {
                continue;
            }
            if let Some(it) = self.items.iter().find(|i| i.path.to_ascii_lowercase() == key) {
                out.push(it.clone());
            }
        }
        out
    }

    /// Returns items for the main Library Grid, optionally filtered by collection & search query.
    pub fn filtered_items(&self, collection_filter: Option<&str>, search: &str) -> Vec<LibraryItem> {
        let needle = search.trim().to_ascii_lowercase();
        self.items
            .iter()
            .filter(|it| {
                let col_ok = match collection_filter {
                    None => true,
                    Some(c) => it.collections.iter().any(|x| x.eq_ignore_ascii_case(c)),
                };
                let search_ok = needle.is_empty()
                    || it.title.to_ascii_lowercase().contains(&needle)
                    || it.kind.label().to_ascii_lowercase().contains(&needle);
                col_ok && search_ok
            })
            .cloned()
            .collect()
    }
}

fn collect_supported_files(dir: &Path, recursive: bool, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 6 || out.len() >= 1500 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_file() {
            if LibraryDocKind::from_path(&p).is_some() {
                out.push(p);
            }
        } else if recursive && p.is_dir() {
            // Skip hidden/system directories
            let skip = p
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with('.') || n.eq_ignore_ascii_case("node_modules") || n.eq_ignore_ascii_case("target"))
                .unwrap_or(false);
            if !skip {
                collect_supported_files(&p, true, depth + 1, out);
            }
        }
    }
}
