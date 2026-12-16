//! OCR for scanned pages and photos, ported from RapidOCR 1.2.3 (what the
//! Python sidecar used): PaddleOCR's text detector (DB) finds the lines,
//! a small classifier turns upside-down ones, and the recognizer (CTC)
//! reads each line. Same detector, classifier and settings, run with ort.
//!
//! The recognizer is PaddleOCR's Latin one (latin_PP-OCRv5_mobile_rec,
//! PaddlePaddle's ONNX on Hugging Face, Apache-2.0), not RapidOCR's
//! Chinese/English one, which has no ê ç ù ô î ö å ñ € £: on a French bank
//! statement it read 80% of the words right, the Latin one 100%, and it
//! put Chinese characters in French scans. Its alphabet is in the .txt
//! next to it (from the model's inference.yml).

use image::{Rgb, RgbImage};
use imageproc::geometric_transformations::{warp_into, Border, Interpolation, Projection};
use ort::ep;
use ort::session::Session;
use ort::value::Tensor;
use std::path::{Path, PathBuf};

const DET_MODEL: &str = "ch_PP-OCRv3_det_infer.onnx";
const CLS_MODEL: &str = "ch_ppocr_mobile_v2.0_cls_infer.onnx";
const REC_MODEL: &str = "latin_PP-OCRv5_mobile_rec.onnx";

// RapidOCR's config.yaml.
const TEXT_SCORE: f32 = 0.5;
const MIN_HEIGHT: u32 = 30;
const WIDTH_HEIGHT_RATIO: f32 = 8.0;
const LIMIT_SIDE_LEN: f32 = 736.0;
const DET_THRESH: f32 = 0.3;
const BOX_THRESH: f32 = 0.5;
const MAX_CANDIDATES: usize = 1000;
const UNCLIP_RATIO: f32 = 1.6;
const MIN_SIZE: f32 = 3.0;
const CLS_SHAPE: (u32, u32) = (48, 192);
const CLS_THRESH: f32 = 0.9;
const REC_HEIGHT: u32 = 48;
const BATCH: usize = 6;

/// A piece of text found on an image, in its pixels.
#[derive(Clone, Debug)]
pub struct Piece {
    pub left: f32,
    pub right: f32,
    pub top: f32,
    pub bottom: f32,
    pub text: String,
}

pub struct Ocr {
    _env: ort::environment::Environment,
    det: Session,
    cls: Session,
    rec: Session,
    /// The recognizer's alphabet: index 0 is CTC's blank, the last a space.
    chars: Vec<String>,
    /// Paddle's models were trained on BGR images (the detector and
    /// classifier get RGB, as RapidOCR in the sidecar gave them).
    rec_bgr: bool,
}

/// Efitra's OCR models: `ocr` next to the executable (they come with the
/// installer), else `ocr` in the models folder (development).
pub fn models_dir() -> Option<PathBuf> {
    let installed = super::location::install_dir()?.join("ocr");
    if installed.join(DET_MODEL).exists() {
        return Some(installed);
    }
    Some(super::models::gguf_dir()?.join("ocr"))
}

/// The OCR models for one document. They load in under a second, and
/// are dropped once it's read, so their memory (about 170 MB while
/// reading) goes back to the system instead of staying for the run.
pub fn open() -> Result<Ocr, String> {
    Ocr::load(&models_dir().ok_or("No models folder")?)
}

/// Whether the OCR models are there (they load on first use).
pub fn available() -> bool {
    models_dir().is_some_and(|d| [DET_MODEL, CLS_MODEL, REC_MODEL].iter().all(|m| d.join(m).exists()) && d.join(REC_MODEL).with_extension("txt").exists())
}

/// The text of an image file's bytes (png, jpg, tiff, bmp).
pub fn image_text(data: &[u8]) -> Result<String, String> {
    let img = image::load_from_memory(data).map_err(|e| e.to_string())?.to_rgb8();
    Ok(text_of(&open()?.pieces(&img)?))
}

/// A piece of text OCR found on an image, in the preview's pixels.
#[derive(serde::Serialize, Clone, Debug)]
pub struct ImageBox {
    pub text: String,
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

/// An imported image for the review screen: a preview (JPEG data URL) and
/// where each piece of its text is on it.
#[derive(serde::Serialize, Clone, Debug)]
pub struct ImageBoxes {
    pub image: String,
    pub width: u32,
    pub height: u32,
    pub boxes: Vec<ImageBox>,
}

/// Longest side of the image the review screen shows.
const PREVIEW_MAX_SIDE: u32 = 1600;

/// An imported image for the review screen: a JPEG preview (data URL) and
/// where each piece of its text is on it, in the preview's pixels.
pub fn image_boxes(data: &[u8]) -> Result<ImageBoxes, String> {
    use base64::Engine;
    let img = image::load_from_memory(data).map_err(|e| e.to_string())?.to_rgb8();
    let pieces = open()?.pieces(&img)?;
    let scale = (PREVIEW_MAX_SIDE as f32 / img.width().max(img.height()) as f32).min(1.0);
    let preview = if scale < 1.0 {
        let (w, h) = ((img.width() as f32 * scale).round() as u32, (img.height() as f32 * scale).round() as u32);
        image::imageops::resize(&img, w.max(1), h.max(1), image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 85)
        .encode_image(&preview)
        .map_err(|e| e.to_string())?;
    Ok(ImageBoxes {
        image: format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(&jpeg)),
        width: preview.width(),
        height: preview.height(),
        boxes: pieces
            .into_iter()
            .filter(|p| !p.text.is_empty())
            .map(|p| ImageBox {
                text: p.text,
                left: (p.left * scale) as f64,
                top: (p.top * scale) as f64,
                right: (p.right * scale) as f64,
                bottom: (p.bottom * scale) as f64,
            })
            .collect(),
    })
}

impl Ocr {
    pub fn load(dir: &Path) -> Result<Self, String> {
        let env = super::onnx_env()?;
        // With ONNX Runtime's memory arena: every batch of lines has its
        // own width, and without it reading a page took twice as long
        // (9.4 s against 4.9 s). The memory goes with the models (see open).
        let open = |name: &str| -> Result<Session, String> {
            Session::builder(&env)
                .map_err(|e| e.to_string())?
                .with_execution_providers([ep::CPU::default().with_arena_allocator(true).build()])
                .map_err(|e| e.to_string())?
                .commit_from_file(dir.join(name))
                .map_err(|e| format!("OCR model {name}: {e}"))
        };
        // For comparing recognizers: EFITRA_OCR_REC names another .onnx
        // (alphabet in its metadata or the .txt next to it); EFITRA_OCR_BGR=0
        // feeds it RGB.
        // Development and tests only.
        let dev = cfg!(any(debug_assertions, test));
        let rec_path = std::env::var_os("EFITRA_OCR_REC")
            .filter(|_| dev)
            .map(PathBuf::from)
            .unwrap_or_else(|| dir.join(REC_MODEL));
        let rec = Session::builder(&env)
            .map_err(|e| e.to_string())?
            .with_execution_providers([ep::CPU::default().with_arena_allocator(true).build()])
            .map_err(|e| e.to_string())?
            .commit_from_file(&rec_path)
            .map_err(|e| format!("OCR recognizer: {e}"))?;
        let alphabet = match rec.metadata().map_err(|e| e.to_string())?.custom("character") {
            Some(a) => a,
            None => std::fs::read_to_string(rec_path.with_extension("txt")).map_err(|_| "OCR recognizer has no alphabet")?,
        };
        let mut chars = vec![String::new()];
        chars.extend(alphabet.lines().map(str::to_string));
        chars.push(" ".to_string());
        let rec_bgr = !dev || std::env::var("EFITRA_OCR_BGR").map_or(true, |v| v != "0");
        Ok(Self { det: open(DET_MODEL)?, cls: open(CLS_MODEL)?, rec, chars, rec_bgr, _env: env })
    }

    /// Every piece of text on the image, top to bottom.
    pub fn pieces(&mut self, img: &RgbImage) -> Result<Vec<Piece>, String> {
        let (w, h) = img.dimensions();
        if w == 0 || h == 0 {
            return Ok(Vec::new());
        }
        // A thin strip is read whole, without looking for lines first.
        let boxes: Vec<[(f32, f32); 4]> = if h <= MIN_HEIGHT || w as f32 / h as f32 > WIDTH_HEIGHT_RATIO {
            vec![[(0.0, 0.0), (w as f32, 0.0), (w as f32, h as f32), (0.0, h as f32)]]
        } else {
            sorted_boxes(self.detect(img)?)
        };
        if boxes.is_empty() {
            return Ok(Vec::new());
        }
        let mut crops: Vec<RgbImage> = boxes.iter().map(|b| crop(img, b)).collect();
        self.turn_upside_down(&mut crops)?;
        let read = self.recognize(&crops)?;
        Ok(boxes
            .iter()
            .zip(read)
            .filter(|(_, (_, score))| *score >= TEXT_SCORE)
            .map(|(b, (text, _))| Piece {
                left: b.iter().map(|p| p.0).fold(f32::MAX, f32::min),
                right: b.iter().map(|p| p.0).fold(f32::MIN, f32::max),
                top: b.iter().map(|p| p.1).fold(f32::MAX, f32::min),
                bottom: b.iter().map(|p| p.1).fold(f32::MIN, f32::max),
                text: text.trim().to_string(),
            })
            .collect())
    }

    /// The text lines' boxes (DB detector), in the image's pixels.
    fn detect(&mut self, img: &RgbImage) -> Result<Vec<[(f32, f32); 4]>, String> {
        let (w, h) = img.dimensions();
        // At least 736 px on the short side, both sides multiples of 32.
        let ratio = if (w.min(h) as f32) < LIMIT_SIDE_LEN { LIMIT_SIDE_LEN / w.min(h) as f32 } else { 1.0 };
        let rh = (((h as f32 * ratio) as i64 as f64 / 32.0).round_ties_even() * 32.0) as u32;
        let rw = (((w as f32 * ratio) as i64 as f64 / 32.0).round_ties_even() * 32.0) as u32;
        if rh == 0 || rw == 0 {
            return Ok(Vec::new());
        }
        let resized = resize_linear(img, rw, rh);
        let (mean, std) = ([0.485f32, 0.456, 0.406], [0.229f32, 0.224, 0.225]);
        let plane = (rw * rh) as usize;
        let mut input = vec![0f32; 3 * plane];
        for (i, p) in resized.pixels().enumerate() {
            for c in 0..3 {
                input[c * plane + i] = (p[c] as f32 / 255.0 - mean[c]) / std[c];
            }
        }
        let tensor = Tensor::from_array(([1usize, 3, rh as usize, rw as usize], input)).map_err(|e| e.to_string())?;
        let outputs = self.det.run(ort::inputs![tensor]).map_err(|e| e.to_string())?;
        let (_, pred) = outputs[0].try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
        let pred = pred.to_vec();
        drop(outputs);

        // Above the threshold, dilated by a 2x2 square (OpenCV's anchor at
        // its centre: each pixel takes the max of itself, left, up, up-left).
        let (pw, ph) = (rw as usize, rh as usize);
        let seg: Vec<bool> = pred.iter().map(|&v| v > DET_THRESH).collect();
        let mut mask = image::GrayImage::new(rw, rh);
        for y in 0..ph {
            for x in 0..pw {
                let on = seg[y * pw + x]
                    || (x > 0 && seg[y * pw + x - 1])
                    || (y > 0 && seg[(y - 1) * pw + x])
                    || (x > 0 && y > 0 && seg[(y - 1) * pw + x - 1]);
                if on {
                    mask.put_pixel(x as u32, y as u32, image::Luma([255]));
                }
            }
        }

        let mut boxes = Vec::new();
        for contour in imageproc::contours::find_contours::<i32>(&mask).into_iter().take(MAX_CANDIDATES) {
            let points: Vec<(f32, f32)> = contour.points.iter().map(|p| (p.x as f32, p.y as f32)).collect();
            let (rect, sside) = mini_box(&points);
            if sside < MIN_SIZE {
                continue;
            }
            if box_score(&pred, pw, ph, &rect) < BOX_THRESH {
                continue;
            }
            let (rect, sside) = mini_box(&unclip(&rect));
            if sside < MIN_SIZE + 2.0 {
                continue;
            }
            // Back to the image's pixels, whole numbers like the sidecar's int16.
            let scaled = rect.map(|(x, y)| {
                (
                    (x / pw as f32 * w as f32).round_ties_even().clamp(0.0, w as f32),
                    (y / ph as f32 * h as f32).round_ties_even().clamp(0.0, h as f32),
                )
            });
            let ordered = order_clockwise(scaled).map(|(x, y)| (x.clamp(0.0, (w - 1) as f32).trunc(), y.clamp(0.0, (h - 1) as f32).trunc()));
            if dist(ordered[0], ordered[1]) as i32 <= 3 || dist(ordered[0], ordered[3]) as i32 <= 3 {
                continue;
            }
            boxes.push(ordered);
        }
        Ok(boxes)
    }

    /// Lines the classifier is sure are upside down are turned the right way.
    fn turn_upside_down(&mut self, crops: &mut [RgbImage]) -> Result<(), String> {
        let (ch, cw) = CLS_SHAPE;
        for batch in by_width(crops).chunks(BATCH) {
            let mut input = vec![0f32; batch.len() * 3 * (ch * cw) as usize];
            for (b, &i) in batch.iter().enumerate() {
                normalize_into(&crops[i], ch, cw, &mut input[b * 3 * (ch * cw) as usize..]);
            }
            let tensor = Tensor::from_array(([batch.len(), 3, ch as usize, cw as usize], input)).map_err(|e| e.to_string())?;
            let outputs = self.cls.run(ort::inputs![tensor]).map_err(|e| e.to_string())?;
            let (_, probs) = outputs[0].try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
            for (b, &i) in batch.iter().enumerate() {
                let (p0, p180) = (probs[b * 2], probs[b * 2 + 1]);
                if p180 > p0 && p180 > CLS_THRESH {
                    crops[i] = image::imageops::rotate180(&crops[i]);
                }
            }
        }
        Ok(())
    }

    /// Each line's text and confidence (CTC, repeats and blanks dropped).
    fn recognize(&mut self, crops: &[RgbImage]) -> Result<Vec<(String, f32)>, String> {
        let mut out = vec![(String::new(), 0.0); crops.len()];
        for batch in by_width(crops).chunks(BATCH) {
            let max_ratio = batch.iter().map(|&i| crops[i].width() as f32 / crops[i].height() as f32).fold(0.0, f32::max);
            let width = ((REC_HEIGHT as f32 * max_ratio) as u32).max(1);
            let size = 3 * (REC_HEIGHT * width) as usize;
            let mut input = vec![0f32; batch.len() * size];
            for (b, &i) in batch.iter().enumerate() {
                normalize_into(&crops[i], REC_HEIGHT, width, &mut input[b * size..]);
                if self.rec_bgr {
                    let plane = (REC_HEIGHT * width) as usize;
                    let one = &mut input[b * size..(b + 1) * size];
                    let (r, rest) = one.split_at_mut(plane);
                    r.swap_with_slice(&mut rest[plane..2 * plane]);
                }
            }
            let tensor = Tensor::from_array(([batch.len(), 3, REC_HEIGHT as usize, width as usize], input)).map_err(|e| e.to_string())?;
            let outputs = self.rec.run(ort::inputs![tensor]).map_err(|e| e.to_string())?;
            let (shape, preds) = outputs[0].try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
            let (steps, classes) = (shape[1] as usize, shape[2] as usize);
            for (b, &i) in batch.iter().enumerate() {
                let mut text = String::new();
                let (mut sum, mut kept) = (0f32, 0usize);
                let mut last = usize::MAX;
                for t in 0..steps {
                    let row = &preds[(b * steps + t) * classes..(b * steps + t + 1) * classes];
                    let (idx, &p) = row.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap();
                    if idx != 0 && idx != last {
                        text.push_str(self.chars.get(idx).map(String::as_str).unwrap_or(""));
                        sum += p;
                        kept += 1;
                    }
                    last = idx;
                }
                // RapidOCR's mean has one extra, near-zero value.
                out[i] = (text, sum / (kept + 1) as f32);
            }
        }
        Ok(out)
    }
}

/// Indices of the crops, narrowest (width / height) first.
fn by_width(crops: &[RgbImage]) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..crops.len()).collect();
    idx.sort_by(|&a, &b| {
        let ra = crops[a].width() as f32 / crops[a].height() as f32;
        let rb = crops[b].width() as f32 / crops[b].height() as f32;
        ra.total_cmp(&rb)
    });
    idx
}

/// The crop at `height`, as wide as its shape allows up to `width`, scaled
/// to -1..1 in CHW order; the rest of the row stays 0 (padding).
fn normalize_into(img: &RgbImage, height: u32, width: u32, out: &mut [f32]) {
    let ratio = img.width() as f32 / img.height() as f32;
    let rw = ((height as f32 * ratio).ceil() as u32).clamp(1, width);
    let resized = resize_linear(img, rw, height);
    let plane = (height * width) as usize;
    for y in 0..height {
        for x in 0..rw {
            let p = resized.get_pixel(x, y);
            for c in 0..3 {
                out[c * plane + (y * width + x) as usize] = (p[c] as f32 / 255.0 - 0.5) / 0.5;
            }
        }
    }
}

/// OpenCV's INTER_LINEAR: pixel centres at half-pixels, edges clamped,
/// no smoothing when shrinking.
fn resize_linear(img: &RgbImage, w: u32, h: u32) -> RgbImage {
    let (sw, sh) = img.dimensions();
    let axis = |dst: u32, src: u32| -> Vec<(u32, u32, f32)> {
        let scale = src as f32 / dst as f32;
        (0..dst)
            .map(|d| {
                let f = (d as f32 + 0.5) * scale - 0.5;
                let mut i = f.floor() as i64;
                let mut t = f - i as f32;
                if i < 0 {
                    i = 0;
                    t = 0.0;
                }
                if i >= src as i64 - 1 {
                    i = src as i64 - 1;
                    t = 0.0;
                }
                (i as u32, (i as u32 + 1).min(src - 1), t)
            })
            .collect()
    };
    let (xs, ys) = (axis(w, sw), axis(h, sh));
    let mut out = RgbImage::new(w, h);
    for (y, &(y0, y1, ty)) in ys.iter().enumerate() {
        for (x, &(x0, x1, tx)) in xs.iter().enumerate() {
            let (a, b, c, d) = (img.get_pixel(x0, y0), img.get_pixel(x1, y0), img.get_pixel(x0, y1), img.get_pixel(x1, y1));
            let mut px = [0u8; 3];
            for k in 0..3 {
                let top = a[k] as f32 * (1.0 - tx) + b[k] as f32 * tx;
                let bottom = c[k] as f32 * (1.0 - tx) + d[k] as f32 * tx;
                px[k] = (top * (1.0 - ty) + bottom * ty).round().clamp(0.0, 255.0) as u8;
            }
            out.put_pixel(x as u32, y as u32, Rgb(px));
        }
    }
    out
}

fn dist(a: (f32, f32), b: (f32, f32)) -> f32 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

/// The smallest rotated rectangle around the points (OpenCV's
/// minAreaRect), its corners in RapidOCR's order (left-top, right-top,
/// right-bottom, left-bottom by its sort), and its shorter side.
fn mini_box(points: &[(f32, f32)]) -> ([(f32, f32); 4], f32) {
    let corners = min_area_rect(points);
    let mut pts = corners.to_vec();
    pts.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (i1, i4) = if pts[1].1 > pts[0].1 { (0, 1) } else { (1, 0) };
    let (i2, i3) = if pts[3].1 > pts[2].1 { (2, 3) } else { (3, 2) };
    let sside = dist(corners[0], corners[1]).min(dist(corners[1], corners[2]));
    ([pts[i1], pts[i2], pts[i3], pts[i4]], sside)
}

/// Rotating calipers over the convex hull.
fn min_area_rect(points: &[(f32, f32)]) -> [(f32, f32); 4] {
    let hull = convex_hull(points);
    if hull.len() < 3 {
        let (x0, x1) = hull.iter().fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p.0), b.max(p.0)));
        let (y0, y1) = hull.iter().fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p.1), b.max(p.1)));
        return [(x0, y1), (x0, y0), (x1, y0), (x1, y1)];
    }
    let mut best = (f32::MAX, [(0.0, 0.0); 4]);
    for i in 0..hull.len() {
        let (a, b) = (hull[i], hull[(i + 1) % hull.len()]);
        let len = dist(a, b);
        if len == 0.0 {
            continue;
        }
        let (ux, uy) = ((b.0 - a.0) / len, (b.1 - a.1) / len);
        let (mut min_u, mut max_u, mut min_v, mut max_v) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
        for p in &hull {
            let (dx, dy) = (p.0 - a.0, p.1 - a.1);
            let (u, v) = (dx * ux + dy * uy, -dx * uy + dy * ux);
            min_u = min_u.min(u);
            max_u = max_u.max(u);
            min_v = min_v.min(v);
            max_v = max_v.max(v);
        }
        let area = (max_u - min_u) * (max_v - min_v);
        if area < best.0 {
            let at = |u: f32, v: f32| (a.0 + u * ux - v * uy, a.1 + u * uy + v * ux);
            best = (area, [at(min_u, min_v), at(max_u, min_v), at(max_u, max_v), at(min_u, max_v)]);
        }
    }
    best.1
}

/// Andrew's monotone chain.
fn convex_hull(points: &[(f32, f32)]) -> Vec<(f32, f32)> {
    let mut pts = points.to_vec();
    pts.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    pts.dedup();
    if pts.len() < 3 {
        return pts;
    }
    let cross = |o: (f32, f32), a: (f32, f32), b: (f32, f32)| (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0);
    let mut hull: Vec<(f32, f32)> = Vec::new();
    for pass in 0..2 {
        let start = hull.len();
        let iter: Box<dyn Iterator<Item = &(f32, f32)>> = if pass == 0 { Box::new(pts.iter()) } else { Box::new(pts.iter().rev()) };
        for &p in iter {
            while hull.len() >= start + 2 && cross(hull[hull.len() - 2], hull[hull.len() - 1], p) <= 0.0 {
                hull.pop();
            }
            hull.push(p);
        }
        hull.pop();
    }
    hull
}

/// The mean of the detector's map inside the box ("fast" score): its
/// corners truncated to whole pixels, edges included, like cv2.fillPoly.
fn box_score(pred: &[f32], w: usize, h: usize, rect: &[(f32, f32); 4]) -> f32 {
    let xmin = (rect.iter().map(|p| p.0).fold(f32::MAX, f32::min).floor() as i64).clamp(0, w as i64 - 1);
    let xmax = (rect.iter().map(|p| p.0).fold(f32::MIN, f32::max).ceil() as i64).clamp(0, w as i64 - 1);
    let ymin = (rect.iter().map(|p| p.1).fold(f32::MAX, f32::min).floor() as i64).clamp(0, h as i64 - 1);
    let ymax = (rect.iter().map(|p| p.1).fold(f32::MIN, f32::max).ceil() as i64).clamp(0, h as i64 - 1);
    let poly: Vec<(f32, f32)> = rect.iter().map(|p| ((p.0 - xmin as f32).trunc(), (p.1 - ymin as f32).trunc())).collect();
    let (mut sum, mut n) = (0f64, 0usize);
    for y in ymin..=ymax {
        for x in xmin..=xmax {
            if inside(&poly, (x - xmin) as f32, (y - ymin) as f32) {
                sum += pred[y as usize * w + x as usize] as f64;
                n += 1;
            }
        }
    }
    if n == 0 { 0.0 } else { (sum / n as f64) as f32 }
}

/// Inside or on the edge of a convex polygon.
fn inside(poly: &[(f32, f32)], x: f32, y: f32) -> bool {
    let mut sign = 0f32;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
        let c = (b.0 - a.0) * (y - a.1) - (b.1 - a.1) * (x - a.0);
        if c.abs() < 1e-6 {
            continue;
        }
        if sign == 0.0 {
            sign = c.signum();
        } else if c.signum() != sign {
            return false;
        }
    }
    true
}

/// The box grown on every side by area * ratio / perimeter (pyclipper's
/// rounded offset, whose smallest rectangle is just the grown box).
fn unclip(rect: &[(f32, f32); 4]) -> Vec<(f32, f32)> {
    let (w, h) = (dist(rect[0], rect[1]), dist(rect[1], rect[2]));
    if w == 0.0 || h == 0.0 {
        return rect.to_vec();
    }
    let d = w * h * UNCLIP_RATIO / (2.0 * (w + h));
    let (ux, uy) = ((rect[1].0 - rect[0].0) / w, (rect[1].1 - rect[0].1) / w);
    let (vx, vy) = ((rect[2].0 - rect[1].0) / h, (rect[2].1 - rect[1].1) / h);
    let grow = |p: (f32, f32), su: f32, sv: f32| (p.0 + d * (su * ux + sv * vx), p.1 + d * (su * uy + sv * vy));
    vec![grow(rect[0], -1.0, -1.0), grow(rect[1], 1.0, -1.0), grow(rect[2], 1.0, 1.0), grow(rect[3], -1.0, 1.0)]
}

/// Left-top, right-top, right-bottom, left-bottom.
fn order_clockwise(pts: [(f32, f32); 4]) -> [(f32, f32); 4] {
    let mut by_x = pts.to_vec();
    by_x.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut left = [by_x[0], by_x[1]];
    let mut right = [by_x[2], by_x[3]];
    left.sort_by(|a, b| a.1.total_cmp(&b.1));
    right.sort_by(|a, b| a.1.total_cmp(&b.1));
    [left[0], right[0], right[1], left[1]]
}

/// Top to bottom, left to right; two boxes within 10 px of height swap
/// once if out of order (RapidOCR's single pass).
fn sorted_boxes(mut boxes: Vec<[(f32, f32); 4]>) -> Vec<[(f32, f32); 4]> {
    boxes.sort_by(|a, b| a[0].1.total_cmp(&b[0].1).then(a[0].0.total_cmp(&b[0].0)));
    for i in 0..boxes.len().saturating_sub(1) {
        if (boxes[i + 1][0].1 - boxes[i][0].1).abs() < 10.0 && boxes[i + 1][0].0 < boxes[i][0].0 {
            boxes.swap(i, i + 1);
        }
    }
    boxes
}

/// The box straightened into its own image (perspective warp, bicubic,
/// edges repeated); a tall one is turned a quarter left to lie flat.
fn crop(img: &RgbImage, b: &[(f32, f32); 4]) -> RgbImage {
    let w = dist(b[0], b[1]).max(dist(b[2], b[3])) as u32;
    let h = dist(b[0], b[3]).max(dist(b[1], b[2])) as u32;
    let (w, h) = (w.max(1), h.max(1));
    let to = [(0.0, 0.0), (w as f32, 0.0), (w as f32, h as f32), (0.0, h as f32)];
    let mut out = RgbImage::new(w, h);
    if let Some(projection) = Projection::from_control_points(*b, to) {
        warp_into(img, projection, Interpolation::Bicubic, Border::Replicate, &mut out);
    }
    if h as f32 / w as f32 >= 1.5 {
        out = image::imageops::rotate270(&out);
    }
    out
}

/// Pieces on the same row of the page go on one line, left to right, so a
/// form's label stays next to its value (the sidecar's ocr_image).
pub fn text_of(pieces: &[Piece]) -> String {
    let mut sorted: Vec<&Piece> = pieces.iter().collect();
    sorted.sort_by(|a, b| a.top.total_cmp(&b.top));
    let mut rows: Vec<(f32, f32, Vec<&Piece>)> = Vec::new();
    for p in sorted {
        match rows.iter_mut().find(|r| same_row(r.0, r.1, p.top, p.bottom)) {
            Some(r) => {
                r.0 = r.0.min(p.top);
                r.1 = r.1.max(p.bottom);
                r.2.push(p);
            }
            None => rows.push((p.top, p.bottom, vec![p])),
        }
    }
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    rows.iter()
        .map(|r| {
            let mut parts = r.2.clone();
            parts.sort_by(|a, b| a.left.total_cmp(&b.left));
            let parts: Vec<(f32, f32, &str)> = parts.iter().map(|p| (p.left, p.right, p.text.as_str())).collect();
            super::pdf_text::join_row(&parts)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn same_row(top_a: f32, bottom_a: f32, top_b: f32, bottom_b: f32) -> bool {
    let overlap = bottom_a.min(bottom_b) - top_a.max(top_b);
    overlap > 0.5 * (bottom_a - top_a).min(bottom_b - top_b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn min_area_rect_of_a_tilted_square() {
        let pts = [(0.0, 5.0), (5.0, 0.0), (10.0, 5.0), (5.0, 10.0)];
        let (_, sside) = mini_box(&pts);
        assert!((sside - 50f32.sqrt()).abs() < 1e-3, "{sside}");
    }

    #[test]
    fn unclip_grows_each_side() {
        let rect = [(0.0, 0.0), (100.0, 0.0), (100.0, 20.0), (0.0, 20.0)];
        // d = 100 * 20 * 1.6 / 240 = 13.33
        let grown = unclip(&rect);
        assert!((grown[0].0 + 13.333).abs() < 1e-2 && (grown[2].1 - 33.333).abs() < 1e-2, "{grown:?}");
    }

    #[test]
    fn resize_matches_opencv_on_a_ramp() {
        // A 4-px ramp shrunk to 2 px: OpenCV gives the means of the pairs.
        let mut img = RgbImage::new(4, 1);
        for x in 0..4 {
            img.put_pixel(x, 0, Rgb([(x * 60) as u8; 3]));
        }
        let out = resize_linear(&img, 2, 1);
        assert_eq!((out.get_pixel(0, 0)[0], out.get_pixel(1, 0)[0]), (30, 150));
    }

    #[test]
    fn rows_put_a_label_next_to_its_value() {
        let p = |l: f32, r: f32, t: f32, text: &str| Piece { left: l, right: r, top: t, bottom: t + 20.0, text: text.into() };
        let pieces = [p(400.0, 460.0, 101.0, "5,00"), p(10.0, 120.0, 100.0, "Offrande"), p(10.0, 80.0, 60.0, "Reçu")];
        assert_eq!(text_of(&pieces), "Reçu\nOffrande    5,00");
    }

    /// Time of each step on OCR_IMAGE.
    #[test]
    #[ignore]
    fn time_ocr_steps() {
        let img = image::open(std::env::var("OCR_IMAGE").expect("OCR_IMAGE")).unwrap().to_rgb8();
        let t = std::time::Instant::now();
        let mut ocr = open().unwrap();
        eprintln!("load {:.1} s", t.elapsed().as_secs_f32());
        let t = std::time::Instant::now();
        let boxes = sorted_boxes(ocr.detect(&img).unwrap());
        eprintln!("detect {:.1} s ({} boxes)", t.elapsed().as_secs_f32(), boxes.len());
        let t = std::time::Instant::now();
        let mut crops: Vec<RgbImage> = boxes.iter().map(|b| crop(&img, b)).collect();
        eprintln!("crop {:.1} s", t.elapsed().as_secs_f32());
        let t = std::time::Instant::now();
        ocr.turn_upside_down(&mut crops).unwrap();
        eprintln!("cls {:.1} s", t.elapsed().as_secs_f32());
        let t = std::time::Instant::now();
        ocr.recognize(&crops).unwrap();
        eprintln!("rec {:.1} s", t.elapsed().as_secs_f32());

    }

    /// The review screen's preview and boxes for OCR_IMAGE: inside the preview, with text.
    #[test]
    #[ignore]
    fn image_boxes_fit_the_preview() {
        let data = std::fs::read(std::env::var("OCR_IMAGE").expect("OCR_IMAGE")).unwrap();
        let b = image_boxes(&data).unwrap();
        assert!(b.image.starts_with("data:image/jpeg;base64,") && b.width.max(b.height) <= PREVIEW_MAX_SIDE);
        assert!(!b.boxes.is_empty());
        for x in &b.boxes {
            assert!(x.left >= 0.0 && x.right <= b.width as f64 + 1.0 && x.bottom <= b.height as f64 + 1.0 && !x.text.is_empty());
        }
        eprintln!("preview {}x{}, {} boxes", b.width, b.height, b.boxes.len());
    }
}

#[cfg(test)]
mod shared_env {
    /// OCR and PII-Tracer each load their models more than once a run:
    /// ONNX Runtime's environment must be made once and shared, or every
    /// load after the first fails (every image after the first did).
    #[test]
    fn the_onnx_environment_can_be_had_again() {
        assert!(crate::engine::onnx_env().is_ok());
        assert!(crate::engine::onnx_env().is_ok());
    }
}
