//! High-Speed Background PDF Preloader & Persistent Document Render Thread (MIT License).
//!
//! Solves slow scrolling and prevents blank white pages by:
//! 1. Sharing the single process-wide, thread-safe PDFium singleton (`bind_pdfium`) — eliminating
//!    `FPDF_InitLibrary` / `FPDF_DestroyLibrary` multi-thread teardown races!
//! 2. Keeping the PDFium document handle OPEN in memory on a dedicated background render thread
//!    and automatically falling back to UTF-16 byte-buffer loading (`load_pdf_safe`) for Unicode paths.
//! 3. Clamping rendered texture dimensions to safe GPU limits (`<= max_texture_side`) and reporting
//!    every completion/failure back to the UI so `in_flight` can never stall permanently.

use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;

use image::RgbaImage;
use pdfium_render::prelude::*;

use crate::pdf_engine::{bind_pdfium, load_pdf_safe};
use crate::view_features::{apply_visual_mode, VisualMode};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PrefetchKey {
    pub doc_generation: u64,
    pub page_idx: usize,
    pub dpi_key: u32,
    pub rot_deg: i32,
    pub visual: VisualMode,
    pub is_thumb: bool,
}

pub struct RenderedBitmap {
    pub key: PrefetchKey,
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

enum PrefetchOutcome {
    Rendered(RenderedBitmap),
    CancelledOrFailed(PrefetchKey),
}

enum PrefetchCmd {
    OpenDocument {
        doc_generation: u64,
        path: PathBuf,
    },
    CloseDocument,
    RequestPage {
        key: PrefetchKey,
        high_priority: bool,
    },
    ClearQueue,
}

/// Manages a persistent background PDFium worker thread for instant, jitter-free GPU scrolling.
pub struct PdfPrefetchPool {
    cmd_tx: Sender<PrefetchCmd>,
    res_rx: Receiver<PrefetchOutcome>,
    in_flight: HashSet<PrefetchKey>,
    current_gen: u64,
    max_texture_side: Arc<AtomicU32>,
}

impl PdfPrefetchPool {
    pub fn new() -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<PrefetchCmd>();
        let (res_tx, res_rx) = mpsc::channel::<PrefetchOutcome>();
        let max_texture_side = Arc::new(AtomicU32::new(2400));
        let max_tex_worker = Arc::clone(&max_texture_side);

        thread::Builder::new()
            .name("pdfstudio-prefetch".into())
            .spawn(move || prefetch_worker_loop(cmd_rx, res_tx, max_tex_worker))
            .expect("Failed to spawn PDF prefetch thread");

        Self {
            cmd_tx,
            res_rx,
            in_flight: HashSet::new(),
            current_gen: 0,
            max_texture_side,
        }
    }

    /// Updates the maximum rendered texture edge based on the active GPU's `GL_MAX_TEXTURE_SIZE`.
    pub fn set_max_texture_side(&self, gpu_max_side: usize) {
        let safe = (gpu_max_side as u32).clamp(1024, 2800);
        self.max_texture_side.store(safe, Ordering::Relaxed);
    }

    pub fn generation(&self) -> u64 {
        self.current_gen
    }

    pub fn open_document(&mut self, path: PathBuf) -> u64 {
        self.current_gen = self.current_gen.wrapping_add(1).max(1);
        self.in_flight.clear();
        let _ = self.cmd_tx.send(PrefetchCmd::ClearQueue);
        let _ = self.cmd_tx.send(PrefetchCmd::OpenDocument {
            doc_generation: self.current_gen,
            path,
        });
        self.current_gen
    }

    pub fn close_document(&mut self) {
        self.current_gen = self.current_gen.wrapping_add(1);
        self.in_flight.clear();
        let _ = self.cmd_tx.send(PrefetchCmd::ClearQueue);
        let _ = self.cmd_tx.send(PrefetchCmd::CloseDocument);
    }

    pub fn request(&mut self, key: PrefetchKey, high_priority: bool) {
        if key.doc_generation != self.current_gen {
            return;
        }
        if self.in_flight.insert(key) {
            let _ = self.cmd_tx.send(PrefetchCmd::RequestPage { key, high_priority });
        }
    }

    /// Cancels stale queued prefetch jobs (e.g., after zoom or visual mode changed).
    pub fn reset_pending(&mut self) {
        self.in_flight.clear();
        let _ = self.cmd_tx.send(PrefetchCmd::ClearQueue);
    }

    /// Non-blocking drain of completed bitmaps ready for immediate GPU texture upload.
    pub fn poll_completed(&mut self) -> Vec<RenderedBitmap> {
        let mut out = Vec::new();
        while let Ok(outcome) = self.res_rx.try_recv() {
            match outcome {
                PrefetchOutcome::Rendered(item) => {
                    self.in_flight.remove(&item.key);
                    if item.key.doc_generation == self.current_gen {
                        out.push(item);
                    }
                }
                PrefetchOutcome::CancelledOrFailed(key) => {
                    self.in_flight.remove(&key);
                }
            }
        }
        out
    }

    pub fn has_pending(&self) -> bool {
        !self.in_flight.is_empty()
    }
}

impl Default for PdfPrefetchPool {
    fn default() -> Self {
        Self::new()
    }
}

fn prefetch_worker_loop(
    cmd_rx: Receiver<PrefetchCmd>,
    res_tx: Sender<PrefetchOutcome>,
    max_texture_side: Arc<AtomicU32>,
) {
    let mut active_path: Option<(u64, PathBuf)> = None;
    let mut active_doc: Option<(u64, PdfDocument<'static>)> = None;
    let mut high_queue: VecDeque<PrefetchKey> = VecDeque::new();
    let mut low_queue: VecDeque<PrefetchKey> = VecDeque::new();

    loop {
        if high_queue.is_empty() && low_queue.is_empty() {
            match cmd_rx.recv() {
                Ok(cmd) => handle_cmd(
                    cmd,
                    &res_tx,
                    &mut active_path,
                    &mut active_doc,
                    &mut high_queue,
                    &mut low_queue,
                ),
                Err(_) => break,
            }
        }
        while let Ok(cmd) = cmd_rx.try_recv() {
            handle_cmd(
                cmd,
                &res_tx,
                &mut active_path,
                &mut active_doc,
                &mut high_queue,
                &mut low_queue,
            );
        }

        let next_job = high_queue.pop_front().or_else(|| low_queue.pop_front());
        let Some(key) = next_job else {
            continue;
        };

        // Self-healing: if `active_doc` failed transiently on OpenDocument, automatically retry opening!
        let needs_reopen = match &active_doc {
            Some((g, _)) => *g != key.doc_generation,
            None => true,
        };
        if needs_reopen {
            if let Some((path_gen, ref path)) = active_path {
                if path_gen == key.doc_generation {
                    if let Ok(guard) = bind_pdfium() {
                        active_doc = None;
                        if let Ok(doc) = load_pdf_safe(guard.pdfium(), path) {
                            active_doc = Some((path_gen, doc));
                        }
                    }
                }
            }
        }

        let max_side = max_texture_side.load(Ordering::Relaxed).clamp(1024, 2800) as f32;
        let rendered = if let Some((doc_gen, ref doc)) = active_doc {
            if doc_gen == key.doc_generation {
                render_from_open_doc(doc, key, max_side)
            } else {
                None
            }
        } else {
            None
        };

        let msg = match rendered {
            Some(bmp) => PrefetchOutcome::Rendered(bmp),
            None => PrefetchOutcome::CancelledOrFailed(key),
        };
        if res_tx.send(msg).is_err() {
            break;
        }
    }

    // Ensure PdfDocument is always closed while holding the PDFium lock
    if active_doc.is_some() {
        let _guard = bind_pdfium();
        drop(active_doc);
    }
}

fn drain_queue_as_cancelled(q: &mut VecDeque<PrefetchKey>, res_tx: &Sender<PrefetchOutcome>) {
    while let Some(k) = q.pop_front() {
        let _ = res_tx.send(PrefetchOutcome::CancelledOrFailed(k));
    }
}

fn handle_cmd(
    cmd: PrefetchCmd,
    res_tx: &Sender<PrefetchOutcome>,
    active_path: &mut Option<(u64, PathBuf)>,
    active_doc: &mut Option<(u64, PdfDocument<'static>)>,
    high_queue: &mut VecDeque<PrefetchKey>,
    low_queue: &mut VecDeque<PrefetchKey>,
) {
    match cmd {
        PrefetchCmd::OpenDocument { doc_generation, path } => {
            drain_queue_as_cancelled(high_queue, res_tx);
            drain_queue_as_cancelled(low_queue, res_tx);
            *active_path = Some((doc_generation, path.clone()));
            if let Ok(guard) = bind_pdfium() {
                *active_doc = None;
                *active_doc = load_pdf_safe(guard.pdfium(), &path)
                    .ok()
                    .map(|doc| (doc_generation, doc));
            } else {
                *active_doc = None;
            }
        }
        PrefetchCmd::CloseDocument => {
            drain_queue_as_cancelled(high_queue, res_tx);
            drain_queue_as_cancelled(low_queue, res_tx);
            *active_path = None;
            if active_doc.is_some() {
                let _guard = bind_pdfium();
                *active_doc = None;
            }
        }
        PrefetchCmd::ClearQueue => {
            drain_queue_as_cancelled(high_queue, res_tx);
            drain_queue_as_cancelled(low_queue, res_tx);
        }
        PrefetchCmd::RequestPage { key, high_priority } => {
            if high_priority {
                if let Some(pos) = low_queue.iter().position(|k| k == &key) {
                    low_queue.remove(pos);
                }
                if !high_queue.contains(&key) {
                    // Prioritize visible viewport pages cleanly; drop oldest stale high-priority pages on ultra-fast scroll
                    if high_queue.len() >= 18 {
                        if let Some(stale) = high_queue.pop_front() {
                            let _ = res_tx.send(PrefetchOutcome::CancelledOrFailed(stale));
                        }
                    }
                    high_queue.push_back(key);
                }
            } else if !low_queue.contains(&key) && !high_queue.contains(&key) {
                if low_queue.len() >= 48 {
                    if let Some(stale) = low_queue.pop_front() {
                        let _ = res_tx.send(PrefetchOutcome::CancelledOrFailed(stale));
                    }
                }
                low_queue.push_back(key);
            }
        }
    }
}

fn composite_over_white(img: &mut RgbaImage) {
    for p in img.pixels_mut() {
        let a = p[3];
        if a == 255 {
            continue;
        }
        if a == 0 {
            p[0] = 255;
            p[1] = 255;
            p[2] = 255;
            p[3] = 255;
        } else {
            let af = (a as u32) * 255;
            let inv = (255 - a as u32) * 255;
            p[0] = (((p[0] as u32) * af + 255 * inv) / (255 * 255)).min(255) as u8;
            p[1] = (((p[1] as u32) * af + 255 * inv) / (255 * 255)).min(255) as u8;
            p[2] = (((p[2] as u32) * af + 255 * inv) / (255 * 255)).min(255) as u8;
            p[3] = 255;
        }
    }
}

fn render_from_open_doc(
    doc: &PdfDocument<'static>,
    key: PrefetchKey,
    max_side: f32,
) -> Option<RenderedBitmap> {
    // Acquire PDFium lock ONLY for the native FFI page lookup & bitmap render!
    let mut dyn_img = {
        let _guard = bind_pdfium().ok()?;
        let page = doc.pages().get(key.page_idx as u16).ok()?;
        let w_pt = page.width().value.max(10.0);
        let h_pt = page.height().value.max(10.0);
        let scale = (key.dpi_key as f32) / 72.0;

        let mut w_f = (w_pt * scale).max(48.0);
        let mut h_f = (h_pt * scale).max(48.0);
        let cap = if key.is_thumb { 320.0 } else { max_side };
        let longest = w_f.max(h_f);
        if longest > cap {
            let shrink = cap / longest;
            w_f *= shrink;
            h_f *= shrink;
        }
        let w_px = (w_f.round() as i32).max(16);
        let h_px = (h_f.round() as i32).max(16);

        let cfg = PdfRenderConfig::new()
            .set_target_width(w_px)
            .set_maximum_height(h_px)
            .render_form_data(true);

        let bitmap = page.render_with_config(&cfg).ok()?;
        let img = bitmap.as_image();
        drop(bitmap);
        img
    };

    // Pure-Rust post-processing runs OUTSIDE the PDFium mutex for maximum concurrency!
    match key.rot_deg.rem_euclid(360) {
        90 => dyn_img = dyn_img.rotate90(),
        180 => dyn_img = dyn_img.rotate180(),
        270 => dyn_img = dyn_img.rotate270(),
        _ => {}
    }

    let mut rgba_img = dyn_img.into_rgba8();
    composite_over_white(&mut rgba_img);
    if !key.is_thumb && key.visual != VisualMode::Normal {
        apply_visual_mode(&mut rgba_img, key.visual);
    }
    let (w, h) = rgba_img.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    Some(RenderedBitmap {
        key,
        width: w as usize,
        height: h as usize,
        rgba: rgba_img.into_raw(),
    })
}
