#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! 軽量シンプル画像ビューア（egui試作 0.1.4）
//!
//! 使い方: Explorerで画像ファイルをクリックして開く（関連付け）か、
//! 画像ファイルをこのexeへドラッグ＆ドロップする。
//! 同じフォルダの画像を名前順（自然順）に一覧化し、キーボードで移動する。
//!
//! 試作0.1.4の範囲（Shift+ホイールの向きの修正のみ）:
//! - Shift+ホイールの拡大縮小の向きを、押さない場合と同じ向きに直す
//!   （0.1.3で入れた横方向の符号の修正が逆だったため、符号を反転させる）。
//!
//! 試作0.1.3の範囲（0.1.2の確認結果への対応 + HEIC対応）:
//! - 手のひらカーソルを、ユーザーが添付した手のひらのイラストをベースに作り直す
//!   （0.1.2はコード内で図形から描いたものだった）。添付画像は assets/hand.png
//! - Shift+ホイールの修正（0.1.2では拡大も縮小もしなかった）。
//!   Windows/winitでは Shift+ホイールは横スクロールとして届くため、
//!   縦方向の量だけを見ていると0になってしまう
//! - 対応していない形式のファイルを開こうとしたときに、ビューア内に開けない旨を
//!   表示する（別ウィンドウのアラートは出さない）
//! - HEIC対応（Pure Rustの heifer クレートでデコーダーを同梱。追加拡張は不要）
//! 対象外（次の段階）: GIFアニメ再生、回転、コピー、RAW、動画

use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

const VERSION: &str = "0.1.4";
const APP_TITLE: &str = "画像ビューア";

/// ホイール1ノッチあたりの倍率（ふつう）。0.1.1の1.1倍は遅く感じられたため速めに戻す。
const WHEEL_BASE: f32 = 1.2;
/// Shift+ホイールで細かくするときの1ノッチあたりの倍率。
const WHEEL_BASE_FINE: f32 = 1.05;
/// 100%への吸着範囲（100%±5%）。
const SNAP_RANGE: f32 = 5.0;
/// eguiの既定（ネイティブ）では、ホイール1ノッチは40ポイントのスクロール量。
const WHEEL_POINTS_PER_NOTCH: f32 = 40.0;
/// 全体表示に対する倍率（zoom）の範囲。100%表示が範囲に入るよう広めに取る。
const ZOOM_MIN: f32 = 0.01;
const ZOOM_MAX: f32 = 128.0;

/// 対応する拡張子（0.1.3でHEICを追加）
const IMAGE_EXTS: &[&str] = &[
    "jpg", "jpeg", "jfif", "png", "gif", "bmp", "dib", "tif", "tiff", "webp", "heic",
    "heif", "hif",
];

/// HEIC系の拡張子かどうか（heifer でデコードする）。
fn is_heic_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| matches!(e.to_ascii_lowercase().as_str(), "heic" | "heif" | "hif"))
        .unwrap_or(false)
}

fn is_image_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| IMAGE_EXTS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

/// ステータスバーに表示する形式名。拡張子から決める。
fn format_name(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "jpg" | "jpeg" | "jfif" => "JPEG",
        "png" => "PNG",
        "gif" => "GIF",
        "bmp" | "dib" => "BMP",
        "tif" | "tiff" => "TIFF",
        "webp" => "WebP",
        "heic" => "HEIC",
        "heif" | "hif" => "HEIF",
        _ => "?",
    }
}

/// ファイルサイズを「2.3 MB」のように表示する。
fn format_file_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b < KB {
        format!("{bytes} B")
    } else if b < MB {
        format!("{:.1} KB", b / KB)
    } else if b < GB {
        format!("{:.1} MB", b / MB)
    } else {
        format!("{:.2} GB", b / GB)
    }
}

/// 角丸矩形の符号付き距離（負＝内側）。pは単位空間（32×32）の座標。
fn sd_round_box(p: (f32, f32), c: (f32, f32), half: (f32, f32), r: f32) -> f32 {
    let qx = (p.0 - c.0).abs() - (half.0 - r);
    let qy = (p.1 - c.1).abs() - (half.1 - r);
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
}

/// 点を中心cの周りで回転させてから角丸矩形の距離を測る。
/// rot = 0.6 で図形の上端が左上に傾く（親指用）。
fn sd_round_box_rot(p: (f32, f32), c: (f32, f32), half: (f32, f32), r: f32, rot: f32) -> f32 {
    let dx = p.0 - c.0;
    let dy = p.1 - c.1;
    let cos = rot.cos();
    let sin = rot.sin();
    let rx = dx * cos - dy * sin;
    let ry = dx * sin + dy * cos;
    sd_round_box((rx + c.0, ry + c.1), c, half, r)
}

/// 手のひら（grabbing=false）またはつかんだ手（grabbing=true）の形の
/// 符号付き距離。32×32の単位空間で、指を上に向けた手を定義する。
/// ホットスポット（つかむ位置）は手のひらの中心あたり。
fn hand_sd(p: (f32, f32), grabbing: bool) -> f32 {
    if grabbing {
        // 拳：手のひら＋指の関節のふくらみ＋前に添えた親指
        let mut d = sd_round_box(p, (16.0, 20.5), (6.0, 6.5), 3.5);
        for (x, y, r) in [
            (12.0, 13.5, 1.8),
            (15.3, 13.0, 1.9),
            (18.6, 13.5, 1.8),
            (21.3, 14.0, 1.6),
        ] {
            let dx = p.0 - x;
            let dy = p.1 - y;
            d = d.min((dx * dx + dy * dy).sqrt() - r);
        }
        d = d.min(sd_round_box(p, (13.2, 22.2), (4.7, 1.7), 1.7));
        d
    } else {
        // 手のひら：手のひら＋4本の指＋左上に傾けた親指
        let mut d = sd_round_box(p, (16.0, 21.0), (6.0, 6.0), 3.5);
        for (cx, cy, hw, hh) in [
            (12.0, 11.0, 1.5, 5.0),
            (15.3, 10.0, 1.5, 6.0),
            (18.6, 11.0, 1.5, 5.0),
            (21.6, 12.5, 1.2, 3.5),
        ] {
            d = d.min(sd_round_box(p, (cx, cy), (hw, hh), hw));
        }
        d = d.min(sd_round_box_rot(p, (7.5, 17.0), (1.7, 5.0), 1.7, 0.6));
        d
    }
}

/// 手のひらカーソル（またはつかんだ手）のビットマップを作る。
/// 32単位の座標空間で手を定義し、`scale`（表示倍率）倍のピクセルに描く。
/// 白地に暗い縁取りで、Windowsのカーソルらしい見た目にする。
/// 4×4のスーパーサンプリングで縁をなめらかにする。
fn make_hand_cursor(grabbing: bool, scale: f32) -> egui::CustomCursorImage {
    let units = 32.0f32;
    let size = ((units * scale).round() as u16).clamp(16, 128);
    let px_per_unit = size as f32 / units;
    let mut rgba = vec![0u8; size as usize * size as usize * 4];
    const SS: usize = 4;
    for j in 0..size as usize {
        for i in 0..size as usize {
            let mut inside = 0usize;
            let mut edge = 0usize;
            for sy in 0..SS {
                for sx in 0..SS {
                    let x = (i as f32 + (sx as f32 + 0.5) / SS as f32) / px_per_unit;
                    let y = (j as f32 + (sy as f32 + 0.5) / SS as f32) / px_per_unit;
                    let sd = hand_sd((x, y), grabbing);
                    if sd < 0.0 {
                        inside += 1;
                        if sd > -1.4 {
                            edge += 1;
                        }
                    }
                }
            }
            let n = (SS * SS) as f32;
            let coverage = inside as f32 / n;
            if coverage > 0.0 {
                // 縁に近いほど暗くする（白地に暗い縁取り）
                let outline = edge as f32 / n;
                let v = (255.0 * (1.0 - outline) + 35.0 * outline).round() as u8;
                let o = (j * size as usize + i) * 4;
                rgba[o] = v;
                rgba[o + 1] = v;
                rgba[o + 2] = v;
                rgba[o + 3] = (coverage * 255.0).round() as u8;
            }
        }
    }
    let hotspot = if grabbing { (16.0, 20.0) } else { (16.0, 21.0) };
    egui::CustomCursorImage {
        rgba: std::sync::Arc::from(rgba.into_boxed_slice()),
        size: [size, size],
        hotspot: [
            (hotspot.0 * px_per_unit).round() as u16,
            (hotspot.1 * px_per_unit).round() as u16,
        ],
    }
}

/// 手のひらカーソルの元画像（ユーザーが添付したイラスト）。
/// 357×468のRGBA PNGだが、実は背景が白一色の不透明画像のため、
/// 外側の白を塗りつぶしで透明にしてから使う。元画像ファイルは変更しない。
const HAND_PNG: &[u8] = include_bytes!("../assets/hand.png");

/// 添付画像を読み、外側の白（境界からつながる白）を透明にしたRGBA画像を返す。
/// 手の内側の白い塗りは黒い輪郭で囲まれているため透明にならない。
/// 戻り値：(RGBAバイト列, 幅, 高さ, 手の外接矩形 [min_x, min_y, max_x, max_y])
fn hand_source_rgba() -> (Vec<u8>, u32, u32, [u32; 4]) {
    let img = image::load_from_memory(HAND_PNG)
        .expect("assets/hand.png")
        .to_rgba8();
    let (w, h) = (img.width(), img.height());
    let mut rgba = img.into_raw();
    let is_white = |rgba: &[u8], i: usize| rgba[i] > 240 && rgba[i + 1] > 240 && rgba[i + 2] > 240;
    // 外側の白を境界からたどる（深さ優先）
    let mut outside = vec![false; (w * h) as usize];
    let mut stack: Vec<(u32, u32)> = Vec::new();
    for x in 0..w {
        for y in [0, h - 1] {
            let idx = (y * w + x) as usize;
            if !outside[idx] && is_white(&rgba, idx * 4) {
                outside[idx] = true;
                stack.push((x, y));
            }
        }
    }
    for y in 0..h {
        for x in [0, w - 1] {
            let idx = (y * w + x) as usize;
            if !outside[idx] && is_white(&rgba, idx * 4) {
                outside[idx] = true;
                stack.push((x, y));
            }
        }
    }
    while let Some((x, y)) = stack.pop() {
        for (nx, ny) in [
            (x + 1, y),
            (x.wrapping_sub(1), y),
            (x, y + 1),
            (x, y.wrapping_sub(1)),
        ] {
            if nx < w && ny < h {
                let idx = (ny * w + nx) as usize;
                if !outside[idx] && is_white(&rgba, idx * 4) {
                    outside[idx] = true;
                    stack.push((nx, ny));
                }
            }
        }
    }
    // 外側を透明にし、手の外接矩形を求める
    let mut bbox = [w, h, 0, 0];
    for y in 0..h {
        for x in 0..w {
            let idx = (y * w + x) as usize;
            if outside[idx] {
                rgba[idx * 4 + 3] = 0;
            } else {
                bbox[0] = bbox[0].min(x);
                bbox[1] = bbox[1].min(y);
                bbox[2] = bbox[2].max(x);
                bbox[3] = bbox[3].max(y);
            }
        }
    }
    (rgba, w, h, bbox)
}

/// 添付画像の手のひらからカーソル用のビットマップを作る。
/// 手の外接矩形を `32×表示倍率` の正方形に収まるよう縮小し、中央に置く。
/// 線がつぶれないよう Triangle フィルタでなめらかに縮小する。
/// ホットスポットは手のひらの中心あたり（外接矩形の中央より少し下）。
fn make_palm_cursor(scale: f32) -> egui::CustomCursorImage {
    let (rgba, w, h, bbox) = hand_source_rgba();
    let size = ((32.0 * scale).round() as u16).clamp(16, 128) as u32;
    let bw = bbox[2] - bbox[0] + 1;
    let bh = bbox[3] - bbox[1] + 1;
    let src = image::RgbaImage::from_raw(w, h, rgba).expect("hand rgba");
    let cropped = image::imageops::crop_imm(&src, bbox[0], bbox[1], bw, bh).to_image();
    // 1px程度の余白を残して正方形に収める
    let margin = (size as f32 * 0.03).round().max(1.0) as u32;
    let fit = size.saturating_sub(margin * 2);
    let longest = bw.max(bh);
    let fw = ((bw as f32 * fit as f32) / longest as f32)
        .round()
        .max(1.0) as u32;
    let fh = ((bh as f32 * fit as f32) / longest as f32)
        .round()
        .max(1.0) as u32;
    let small = image::imageops::resize(&cropped, fw, fh, image::imageops::FilterType::Triangle);
    // 透明な正方形キャンバスの中央に置く
    let mut canvas = vec![0u8; (size * size * 4) as usize];
    let ox = ((size - fw) / 2) as usize;
    let oy = ((size - fh) / 2) as usize;
    for y in 0..fh as usize {
        for x in 0..fw as usize {
            let s = (y * fw as usize + x) * 4;
            let d = ((oy + y) * size as usize + (ox + x)) * 4;
            canvas[d..d + 4].copy_from_slice(&small.as_raw()[s..s + 4]);
        }
    }
    let hx = ox as f32 + fw as f32 * 0.5;
    let hy = oy as f32 + fh as f32 * 0.68;
    egui::CustomCursorImage {
        rgba: std::sync::Arc::from(canvas.into_boxed_slice()),
        size: [size as u16, size as u16],
        hotspot: [hx.round() as u16, hy.round() as u16],
    }
}

/// 手のひらカーソル（添付画像ベース）とつかんだ手カーソル
/// （0.1.2の図形描画の拳を流用）をまとめて作る。
fn make_hand_cursors(scale: f32) -> (egui::CustomCursorImage, egui::CustomCursorImage) {
    (make_palm_cursor(scale), make_hand_cursor(true, scale))
}

/// WindowsのExplorerと同じような「自然順」で比較する。
/// 数字の並びは数値として比べる（2 の次に 10 が来る）。
/// 数字以外は大文字小文字を区別せずに比べる。
fn natural_cmp(a: &str, b: &str) -> Ordering {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut i = 0;
    let mut j = 0;
    while i < a.len() && j < b.len() {
        let ca = a[i];
        let cb = b[j];
        if ca.is_ascii_digit() && cb.is_ascii_digit() {
            // 数字の塊を切り出す
            let mut k = i;
            while k < a.len() && a[k].is_ascii_digit() {
                k += 1;
            }
            let mut l = j;
            while l < b.len() && b[l].is_ascii_digit() {
                l += 1;
            }
            let an: String = a[i..k].iter().collect();
            let bn: String = b[j..l].iter().collect();
            let an_trim = an.trim_start_matches('0');
            let bn_trim = bn.trim_start_matches('0');
            // 桁数が違う方が小さい・大きい
            let ord = an_trim
                .len()
                .cmp(&bn_trim.len())
                .then_with(|| an_trim.cmp(bn_trim))
                .then_with(|| an.len().cmp(&bn.len()));
            if ord != Ordering::Equal {
                return ord;
            }
            i = k;
            j = l;
        } else {
            // 大文字小文字を区別せずに比べる。ここで大文字小文字の違いだけで
            // 順序を決めてしまうと、「IMG3」が「img1」より先に来てしまうため、
            // 大文字小文字の違いは最後にまとめて比べる（呼び出し側で実施）。
            let ord = ca.to_ascii_lowercase().cmp(&cb.to_ascii_lowercase());
            if ord != Ordering::Equal {
                return ord;
            }
            i += 1;
            j += 1;
        }
    }
    (a.len() - i).cmp(&(b.len() - j))
}

fn list_images_in(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() && is_image_file(&path) {
                files.push(path);
            }
        }
    }
    files.sort_by(|a, b| {
        let an = a.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let bn = b.file_name().and_then(|n| n.to_str()).unwrap_or("");
        // 大文字小文字を区別しない自然順。完全に同じと見なせる場合だけ、
        // 大文字小文字の違いで順序を決めて表示を安定させる。
        natural_cmp(an, bn).then_with(|| an.cmp(bn))
    });
    files
}

#[derive(Serialize, Deserialize)]
struct WindowConfig {
    x: Option<f32>,
    y: Option<f32>,
    width: f32,
    height: f32,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            x: None,
            y: None,
            width: 1024.0,
            height: 768.0,
        }
    }
}

fn config_path() -> PathBuf {
    // Windowsでは %APPDATA%\ImageViewer\config.json に保存する。
    // exeと同じフォルダは書き込めない場合があるため。
    if let Ok(appdata) = std::env::var("APPDATA") {
        let dir = PathBuf::from(appdata).join("ImageViewer");
        let _ = fs::create_dir_all(&dir);
        return dir.join("config.json");
    }
    if let Ok(home) = std::env::var("HOME") {
        let dir = PathBuf::from(home).join(".config").join("image-viewer");
        let _ = fs::create_dir_all(&dir);
        return dir.join("config.json");
    }
    PathBuf::from("viewer-config.json")
}

fn load_config(path: &Path) -> WindowConfig {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_config(path: &Path, cfg: &WindowConfig) {
    if let Ok(text) = serde_json::to_string_pretty(cfg) {
        let _ = fs::write(path, text);
    }
}

struct LoadedImage {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

/// HEIC / HEIF を Pure Rust の heifer でデコードする。
/// iPhoneの写真は Display P3 のことが多いため、まず sRGB へ変換して表示する。
/// HDRなど変換できない場合は生のデコードにフォールバックする。
/// heifer は `irot` / `imir` の回転・反転をデコード時に適用するため、
/// EXIFの向きをあとから適用する必要はない。
fn load_heic(path: &Path) -> Result<LoadedImage, String> {
    let bytes = fs::read(path).map_err(|e| format!("ファイルが読めませんでした: {e}"))?;
    let options = heifer::Options::new();
    let img = heifer::decode_srgb_rgba8(&bytes, &options)
        .or_else(|_| heifer::decode_rgba8(&bytes, &options))
        .map_err(|e| format!("画像として開けませんでした: {e}"))?;
    Ok(LoadedImage {
        width: img.width,
        height: img.height,
        rgba: img.data,
    })
}

fn load_image(path: &Path) -> Result<LoadedImage, String> {
    if is_heic_file(path) {
        return load_heic(path);
    }
    use image::{ImageDecoder, ImageReader};
    let reader =
        ImageReader::open(path).map_err(|e| format!("ファイルが読めませんでした: {e}"))?;
    let mut decoder = reader
        .into_decoder()
        .map_err(|e| format!("画像として開けませんでした: {e}"))?;
    // EXIFのOrientation（主にJPEG）を読み、画素を正しい向きに回転させる。
    // 読めない形式では回転なしとして扱う。
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    // GIFは最初のコマだけを表示する（試作0.1.0ではアニメーション再生しない）。
    let mut img = image::DynamicImage::from_decoder(decoder)
        .map_err(|e| format!("画像として開けませんでした: {e}"))?;
    img.apply_orientation(orientation);
    let rgba = img.to_rgba8();
    let (width, height) = (rgba.width(), rgba.height());
    Ok(LoadedImage {
        width,
        height,
        rgba: rgba.into_raw(),
    })
}

struct ViewerApp {
    files: Vec<PathBuf>,
    index: usize,
    texture: Option<egui::TextureHandle>,
    tex_path: PathBuf,
    img_size: (u32, u32),
    file_size: u64,
    file_format: &'static str,
    load_error: Option<String>,
    /// 対応していない形式のファイルを開こうとしたときに表示する通知
    /// （開こうとしたファイル名）。別ウィンドウは出さず、ビューア内に表示する。
    unsupported_notice: Option<String>,
    /// 1.0 = ウィンドウに合わせた全体表示。ホイールで変更する。
    zoom: f32,
    /// 拡大時の移動量（画面座標、ポイント単位）。
    offset: egui::Vec2,
    /// ウィンドウに合わせた全体表示の倍率（前フレームの値。ステータスバーの
    /// 倍率表示に使う。百分率 = fit_scale * zoom * 100）。
    fit_scale: f32,
    /// logic()で「0」キーを受け取ったら立て、ui()でfitが分かってから
    /// 100%表示に切り替えるためのフラグ。
    pending_100: bool,
    /// 手のひらカーソル（拡大時・はみ出し時）。OSカーソルとして使うビットマップ。
    cursor_palm: egui::CustomCursorImage,
    /// つかんだ手カーソル（ドラッグ中）。
    cursor_grab: egui::CustomCursorImage,
    /// カーソル画像を作ったときの表示倍率（DPIが変わったら作り直す）。
    cursor_scale: f32,
    toast: Option<(String, Instant)>,
    last_title: String,
    last_rect: Option<egui::Rect>,
    last_save: Instant,
    config_path: PathBuf,
}

impl ViewerApp {
    fn new(cc: &eframe::CreationContext<'_>, start_file: Option<PathBuf>) -> Self {
        // Windowsの明暗テーマに合わせる（eframeの既定でもWindowsでは追従する）。
        cc.egui_ctx.set_theme(egui::ThemePreference::System);

        let config_path = config_path();
        // 手のひらカーソルは表示倍率1.0で作っておき、ui()で実際の表示倍率に
        // 合わせて作り直す。
        let (cursor_palm, cursor_grab) = make_hand_cursors(1.0);
        let mut app = Self {
            files: Vec::new(),
            index: 0,
            texture: None,
            tex_path: PathBuf::new(),
            img_size: (0, 0),
            file_size: 0,
            file_format: "?",
            load_error: None,
            unsupported_notice: None,
            zoom: 1.0,
            offset: egui::Vec2::ZERO,
            fit_scale: 1.0,
            pending_100: false,
            cursor_palm,
            cursor_grab,
            cursor_scale: 1.0,
            toast: None,
            last_title: String::new(),
            last_rect: None,
            last_save: Instant::now(),
            config_path,
        };
        if let Some(path) = start_file {
            app.open_file(&path);
        }
        app
    }

    fn current_path(&self) -> Option<&Path> {
        self.files.get(self.index).map(|p| p.as_path())
    }

    /// ファイルを開き、同じフォルダの画像一覧を作る。
    /// 対応していない形式のファイルを開こうとしたときは、一覧だけ作って
    /// 開けない旨の通知を出す（別ウィンドウは出さない）。一覧には開ける
    /// 形式のファイルだけを並べる従来の動作を残す。
    fn open_file(&mut self, path: &Path) {
        if let Some(dir) = path.parent() {
            self.files = list_images_in(dir);
            self.index = self.files.iter().position(|p| p == path).unwrap_or(0);
        } else {
            self.files = vec![path.to_path_buf()];
            self.index = 0;
        }
        self.texture = None;
        self.tex_path = PathBuf::new();
        self.zoom = 1.0;
        self.offset = egui::Vec2::ZERO;
        self.pending_100 = false;
        self.load_error = None;
        if is_image_file(path) {
            self.unsupported_notice = None;
        } else {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("?")
                .to_string();
            self.unsupported_notice = Some(name);
        }
    }

    fn reset_view(&mut self) {
        self.zoom = 1.0;
        self.offset = egui::Vec2::ZERO;
        self.pending_100 = false;
    }

    /// 100%（実寸）表示にする。fitはウィンドウに合わせた全体表示の倍率。
    /// 画像を中央に表示するため移動量は0にする。
    fn set_zoom_100(&mut self, fit: f32) {
        if fit > 0.0 {
            self.zoom = (1.0 / fit).clamp(ZOOM_MIN, ZOOM_MAX);
        }
        self.offset = egui::Vec2::ZERO;
    }
}

/// ホイールの量から拡大縮小に使う量（ポイント単位）を取り出す。
/// Windowsでは Shift+ホイールは横スクロール（WM_MOUSEHWHEEL）として届くため、
/// 縦方向の量は0になり、横方向に量が入る（0.1.2では縦方向だけ見ていたため
/// まったく動かなかった）。0.1.3では winit が横方向の符号を反転して渡す
/// （winit#2105）と考えて符号を戻したが、Windows実機での確認では向きが
/// 逆だったため、その修正が逆だった。実機では横方向の量は縦方向と同じ符号
/// （上へ回す＝正）で届くので、Shift時は横方向の量をそのまま使う。
/// どちらの軸にも量がない場合に備え、0のときはもう一方の軸にフォールバックする。
fn wheel_zoom_delta(delta: egui::Vec2, shift: bool) -> f32 {
    if shift {
        let mut v = delta.x;
        if v == 0.0 {
            v = delta.y;
        }
        v
    } else {
        let mut v = delta.y;
        if v == 0.0 {
            v = delta.x;
        }
        v
    }
}

/// ホイール後の倍率に100%への吸着を適用する。
/// 新しい倍率が100%±SNAP_RANGE以内で、古い倍率がその範囲外のときだけ
/// 100%にする。100%から離れるときは吸着させない（100%から動けなくなるため）。
fn snap_zoom(old_zoom: f32, new_zoom: f32, fit: f32) -> f32 {
    if fit <= 0.0 {
        return new_zoom;
    }
    let old_pct = fit * old_zoom * 100.0;
    let new_pct = fit * new_zoom * 100.0;
    if (new_pct - 100.0).abs() <= SNAP_RANGE && (old_pct - 100.0).abs() > SNAP_RANGE {
        (1.0 / fit).clamp(ZOOM_MIN, ZOOM_MAX)
    } else {
        new_zoom
    }
}

impl ViewerApp {
    /// 現在の表示倍率を100%基準の百分率で返す（例：全体表示で35%、実寸で100%）。
    fn zoom_percent(&self) -> f32 {
        self.fit_scale * self.zoom * 100.0
    }

    /// ステータスバーに表示する項目。ファイルがない・読めないときはその旨を返す。
    fn status_parts(&self) -> Vec<String> {
        if let Some(name) = &self.unsupported_notice {
            return vec!["この形式には対応していません".to_string(), name.clone()];
        }
        if self.files.is_empty() {
            return vec!["画像ファイルをExplorerから開いてください。".to_string()];
        }
        if let Some(err) = &self.load_error {
            return vec![err.clone()];
        }
        vec![
            format!("{}×{}", self.img_size.0, self.img_size.1),
            self.file_format.to_string(),
            format_file_size(self.file_size),
            format!("{:.0}%", self.zoom_percent()),
        ]
    }

    fn show_toast(&mut self, message: &str) {
        self.toast = Some((message.to_string(), Instant::now()));
    }

    fn goto(&mut self, index: usize, ctx: &egui::Context) {
        if self.files.is_empty() || index >= self.files.len() {
            return;
        }
        self.index = index;
        self.texture = None;
        self.tex_path = PathBuf::new();
        self.reset_view();
        self.load_error = None;
        self.unsupported_notice = None;
        ctx.request_repaint();
    }

    /// dir: +1 = 次、-1 = 前。端では止まってトーストを出す。
    fn step(&mut self, dir: i32, ctx: &egui::Context) {
        if self.files.is_empty() {
            return;
        }
        let next = self.index as i32 + dir;
        if next < 0 {
            self.show_toast("最初の画像です");
            ctx.request_repaint();
        } else if next as usize >= self.files.len() {
            self.show_toast("最後の画像です");
            ctx.request_repaint();
        } else {
            self.goto(next as usize, ctx);
        }
    }

    fn load_current_texture(&mut self, ctx: &egui::Context) {
        // 非対応ファイルの通知を表示中は、裏の一覧の画像を読み込まない。
        if self.unsupported_notice.is_some() {
            return;
        }
        let Some(path) = self.current_path().map(|p| p.to_path_buf()) else {
            return;
        };
        if self.texture.is_some() && self.tex_path == path {
            return;
        }
        match load_image(&path) {
            Ok(img) => {
                let color = egui::ColorImage::from_rgba_unmultiplied(
                    [img.width as usize, img.height as usize],
                    &img.rgba,
                );
                let tex = ctx.load_texture(
                    path.to_string_lossy().to_string(),
                    color,
                    egui::TextureOptions::LINEAR,
                );
                self.img_size = (img.width, img.height);
                self.file_size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                self.file_format = format_name(&path);
                self.texture = Some(tex);
                self.tex_path = path;
                self.load_error = None;
            }
            Err(e) => {
                self.texture = None;
                self.tex_path = path;
                self.img_size = (0, 0);
                self.file_size = 0;
                self.file_format = "?";
                self.load_error = Some(e);
            }
        }
    }

    fn update_title(&mut self, ctx: &egui::Context) {
        let title = if let Some(name) = &self.unsupported_notice {
            format!("{name} - {APP_TITLE}")
        } else if self.files.is_empty() {
            format!("{APP_TITLE} {VERSION}")
        } else {
            let name = self
                .current_path()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .unwrap_or("?");
            format!(
                "{name} ({}/{}) - {APP_TITLE}",
                self.index + 1,
                self.files.len()
            )
        };
        if title != self.last_title {
            self.last_title = title.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
        }
    }

    fn save_window_rect(&mut self, ctx: &egui::Context) {
        let (outer, inner) = ctx.input(|i| {
            let vp = i.viewport();
            (vp.outer_rect, vp.inner_rect)
        });
        let (Some(outer), Some(inner)) = (outer, inner) else {
            return;
        };
        if self.last_rect == Some(outer) {
            return;
        }
        // 頻繁な書き込みを避けるため、最後の保存から500ms以上たったときだけ保存する。
        if self.last_save.elapsed() < Duration::from_millis(500) {
            return;
        }
        let cfg = WindowConfig {
            x: Some(outer.min.x),
            y: Some(outer.min.y),
            width: inner.width(),
            height: inner.height(),
        };
        save_config(&self.config_path, &cfg);
        self.last_rect = Some(outer);
        self.last_save = Instant::now();
    }
}

impl eframe::App for ViewerApp {
    /// 描画以外の処理：ドロップ、キー操作、画像の読み込み、タイトル、位置の保存。
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // ドラッグ＆ドロップで開く。対応していない形式のファイルでも
        // open_file に渡し、ビューア内で開けない旨を表示する。
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if let Some(path) = dropped.into_iter().find(|p| p.is_file()) {
            self.open_file(&path);
        }

        // キーボード操作
        let (next, prev, home, end) = ctx.input(|i| {
            (
                i.key_pressed(egui::Key::ArrowRight),
                i.key_pressed(egui::Key::ArrowLeft),
                i.key_pressed(egui::Key::Home),
                i.key_pressed(egui::Key::End),
            )
        });
        if next {
            self.step(1, ctx);
        }
        if prev {
            self.step(-1, ctx);
        }
        if home && !self.files.is_empty() {
            if self.index == 0 {
                self.show_toast("最初の画像です");
            } else {
                self.goto(0, ctx);
            }
        }
        if end && !self.files.is_empty() {
            let last = self.files.len() - 1;
            if self.index == last {
                self.show_toast("最後の画像です");
            } else {
                self.goto(last, ctx);
            }
        }

        self.load_current_texture(ctx);
        // 「0」キーで100%（実寸）表示にする。fitの計算はui()で行うため、
        // ここでは要求だけ立てておく。画像が読めていないときは無視する。
        if ctx.input(|i| i.key_pressed(egui::Key::Num0)) && self.texture.is_some() {
            self.pending_100 = true;
        }
        self.update_title(ctx);
        self.save_window_rect(ctx);
    }

    /// 描画：ステータスバー、画像の表示、ホイール拡大縮小、ドラッグ移動、トースト。
    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = root.ctx().clone();

        // 表示倍率（DPI）が変わったら手のひらカーソルを作り直す。
        // カーソル画像は表示倍率に合わせたピクセル数で描く。
        let ppp = ctx.pixels_per_point();
        if (ppp - self.cursor_scale).abs() > 0.01 {
            self.cursor_scale = ppp;
            let (palm, grab) = make_hand_cursors(ppp);
            self.cursor_palm = palm;
            self.cursor_grab = grab;
        }

        // 下部ステータスバー：解像度・形式・ファイルサイズ・倍率を常時表示する。
        // タイトルバーは従来通りファイル名と枚数のまま。
        egui::Panel::bottom("status_bar").show(root, |ui| {
            ui.horizontal(|ui| {
                for (i, part) in self.status_parts().into_iter().enumerate() {
                    if i > 0 {
                        ui.separator();
                    }
                    ui.label(part);
                }
            });
        });

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(root, |ui| {
                let avail = ui.available_size();
                if self.files.is_empty() {
                    if let Some(name) = &self.unsupported_notice {
                        ui.centered_and_justified(|ui| {
                            ui.label(format!(
                                "この形式には対応していません\n{name}"
                            ));
                        });
                    } else {
                        ui.centered_and_justified(|ui| {
                            ui.label(
                                "画像ファイルをExplorerから開いてください。\n画像ファイルをここへドラッグ＆ドロップしても開けます。",
                            );
                        });
                    }
                    return;
                }

                // 画像を表示する領域（画面いっぱい）
                let (rect, response) =
                    ui.allocate_exact_size(avail, egui::Sense::click_and_drag());

                // 対応していない形式のファイルを開こうとしたときの通知。
                // 別ウィンドウは出さず、ビューア内に表示する。
                if let Some(name) = &self.unsupported_notice {
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        format!(
                            "この形式には対応していません\n{name}\n← → キーで他の画像に移動できます。"
                        ),
                        egui::FontId::proportional(15.0),
                        ui.visuals().text_color(),
                    );
                    return;
                }

                if self.load_error.is_some() {
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "このファイルは開けませんでした\n対応していない形式か、壊れたファイルです。\n← → キーで他の画像に移動できます。",
                        egui::FontId::proportional(15.0),
                        ui.visuals().text_color(),
                    );
                    return;
                }
                // TextureHandleはCloneできるので、所有権を持っておく。
                // こうしないと、後で倍率を変更する際にselfを可変借用できない。
                let Some(tex) = self.texture.clone() else {
                    return;
                };
                let (iw, ih) = (self.img_size.0 as f32, self.img_size.1 as f32);
                if iw <= 0.0 || ih <= 0.0 {
                    return;
                }

                // ウィンドウに合わせた全体表示の倍率
                let fit = (avail.x / iw).min(avail.y / ih);
                self.fit_scale = fit;

                // 「0」キーで100%（実寸）表示にする（logic()で受け取った要求を適用）
                if self.pending_100 {
                    self.pending_100 = false;
                    self.set_zoom_100(fit);
                }
                // 画像のダブルクリックで全体表示（フィット）に戻す。
                // 0.1.1では実寸100%にしていたが、ユーザーの意味は全体表示だった。
                // 「0」キーの100%（実寸）はそのまま残す。
                if response.double_clicked() {
                    self.reset_view();
                }

                // ホイールで拡大・縮小する（カーソル位置を中心にする）
                // smooth_scroll_deltaは数フレームに分けて届くため、固定倍率を
                // 毎フレーム掛けると1ノッチで何倍にもなってしまう（0.1.0の不具合）。
                // 届いた量に比例した倍率にする。ふつうは速め（1ノッチ1.2倍）、
                // Shift+ホイールだけ細かくする（1ノッチ1.05倍）。
                // Shift+ホイールは横スクロールとして届くため wheel_zoom_delta で
                // 軸と符号を調整する（0.1.2では縦方向だけ見ていて動かなかった）。
                let shift = ctx.input(|i| i.modifiers.shift);
                let wheel = wheel_zoom_delta(
                    ctx.input(|i| i.smooth_scroll_delta),
                    shift,
                );
                if wheel != 0.0 && response.hovered() {
                    let old_zoom = self.zoom;
                    let base = if shift { WHEEL_BASE_FINE } else { WHEEL_BASE };
                    let factor = base.powf(wheel / WHEEL_POINTS_PER_NOTCH);
                    let factor = factor.clamp(1.0 / 2.0, 2.0);
                    let new_zoom = (old_zoom * factor).clamp(ZOOM_MIN, ZOOM_MAX);
                    // 100%への吸着（snap_zoomを参照）。
                    let new_zoom = snap_zoom(old_zoom, new_zoom, fit);
                    if let Some(pointer) = ctx.input(|i| i.pointer.hover_pos()) {
                        // カーソル位置の画像上の点を保つように移動量を調整する
                        let center = rect.center() + self.offset;
                        let old_scale = fit * old_zoom;
                        let new_scale = fit * new_zoom;
                        let q = (pointer - center) / old_scale;
                        let new_center = pointer - q * new_scale;
                        self.offset = new_center - rect.center();
                    }
                    self.zoom = new_zoom;
                }

                // ここまでの操作で倍率が変わった可能性があるため、表示サイズを改めて求める
                let scale = fit * self.zoom;
                let disp = egui::vec2(iw * scale, ih * scale);

                // はみ出しているときだけドラッグで動かせる
                let overflow_x = disp.x > avail.x + 1.0;
                let overflow_y = disp.y > avail.y + 1.0;
                let overflow = overflow_x || overflow_y;
                if overflow && response.dragged() {
                    self.offset += response.drag_delta();
                }
                // 移動量を、画像が画面から離れすぎない範囲に収める
                if !overflow_x {
                    self.offset.x = 0.0;
                } else {
                    let max = (disp.x - avail.x) / 2.0 + 20.0;
                    self.offset.x = self.offset.x.clamp(-max, max);
                }
                if !overflow_y {
                    self.offset.y = 0.0;
                } else {
                    let max = (disp.y - avail.y) / 2.0 + 20.0;
                    self.offset.y = self.offset.y.clamp(-max, max);
                }

                // ポインタの形：はみ出しているときは手のひらのマークにする。
                // Windowsの標準カーソルには手のひらの形がないため、eguiの
                // ビットマップカーソル（set_cursor_image）で手のひらの画像を
                // OSカーソルとして使う。ドラッグ中はつかんだ手の形にする。
                // ビットマップが使えない環境では指差しの手（PointingHand）が
                // 代替になる。十字矢印には戻さない。
                if overflow && (response.dragged() || response.hovered()) {
                    let img = if response.dragged() {
                        self.cursor_grab.clone()
                    } else {
                        self.cursor_palm.clone()
                    };
                    ctx.set_cursor_image(Some(img));
                    ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                } else {
                    ctx.set_cursor_image(None);
                    ctx.set_cursor_icon(egui::CursorIcon::Default);
                }

                // 画像を描く
                let img_rect = egui::Rect::from_center_size(rect.center() + self.offset, disp);
                ui.painter().image(
                    tex.id(),
                    img_rect,
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    egui::Color32::WHITE,
                );

                // トースト表示（1.5秒で消える）
                if let Some((msg, started)) = &self.toast {
                    if started.elapsed() < Duration::from_millis(1500) {
                        let font = egui::FontId::proportional(15.0);
                        let galley = ui
                            .painter()
                            .layout_no_wrap(msg.clone(), font, egui::Color32::WHITE);
                        let size = galley.size();
                        let pad_x = 16.0;
                        let pad_y = 9.0;
                        let box_size = egui::vec2(size.x + pad_x * 2.0, size.y + pad_y * 2.0);
                        let box_min = egui::pos2(
                            rect.center().x - box_size.x / 2.0,
                            rect.bottom() - box_size.y - 18.0,
                        );
                        let box_rect = egui::Rect::from_min_size(box_min, box_size);
                        ui.painter().rect_filled(
                            box_rect,
                            egui::CornerRadius::same(6),
                            egui::Color32::from_black_alpha(170),
                        );
                        ui.painter().galley(
                            egui::pos2(box_min.x + pad_x, box_min.y + pad_y),
                            galley,
                            egui::Color32::WHITE,
                        );
                        // 消えるまで再描画を続ける
                        ctx.request_repaint_after(Duration::from_millis(100));
                    } else {
                        self.toast = None;
                    }
                }
            });
    }
}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let start_file = args
        .iter()
        .find(|a| !a.starts_with('-'))
        .map(PathBuf::from);

    let cfg = load_config(&config_path());
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(format!("{APP_TITLE} {VERSION}"))
        .with_inner_size([cfg.width, cfg.height])
        .with_min_inner_size([320.0, 240.0]);
    if let (Some(x), Some(y)) = (cfg.x, cfg.y) {
        viewport = viewport.with_position([x, y]);
    }

    let options = eframe::NativeOptions {
        viewport,
        // eframeの既定ではWindowsでシステムの明暗テーマに追従する。
        ..Default::default()
    };

    eframe::run_native(
        APP_TITLE,
        options,
        Box::new(move |cc| Ok(Box::new(ViewerApp::new(cc, start_file)))),
    )
}

#[cfg(test)]
impl ViewerApp {
    /// テスト用に、CreationContext なしで作る。
    fn new_test() -> Self {
        let (cursor_palm, cursor_grab) = make_hand_cursors(1.0);
        Self {
            files: Vec::new(),
            index: 0,
            texture: None,
            tex_path: PathBuf::new(),
            img_size: (0, 0),
            file_size: 0,
            file_format: "?",
            load_error: None,
            unsupported_notice: None,
            zoom: 1.0,
            offset: egui::Vec2::ZERO,
            fit_scale: 1.0,
            pending_100: false,
            cursor_palm,
            cursor_grab,
            cursor_scale: 1.0,
            toast: None,
            last_title: String::new(),
            last_rect: None,
            last_save: Instant::now(),
            config_path: PathBuf::from("test-config.json"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hand_source_has_transparent_exterior() {
        let (rgba, w, h, bbox) = hand_source_rgba();
        // 四隅は透明（外側の白）
        for (x, y) in [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)] {
            let i = ((y * w + x) * 4) as usize;
            assert_eq!(rgba[i + 3], 0, "corner ({x}, {y})");
        }
        // 手の外接矩形は画像の大部分を占める
        assert!(bbox[2] - bbox[0] > 200 && bbox[3] - bbox[1] > 300);
        // 手の内側（手のひら）は白く不透明
        let cx = (bbox[0] + bbox[2]) / 2;
        let cy = bbox[1] + (bbox[3] - bbox[1]) * 2 / 3;
        let i = ((cy * w + cx) * 4) as usize;
        assert!(rgba[i + 3] > 200 && rgba[i] > 200, "palm interior");
    }

    #[test]
    fn wheel_zoom_delta_axes() {
        // ふつうは縦方向
        assert_eq!(wheel_zoom_delta(egui::vec2(0.0, 40.0), false), 40.0);
        // Shift時は横方向（WindowsではShift+ホイールが横スクロールとして届く）。
        // 実機での確認では、上へ回すと横方向は正の値で届く（縦方向と同じ符号）。
        // そのため横方向の量をそのまま使う（0.1.3では符号を戻していたが逆だった）。
        assert_eq!(wheel_zoom_delta(egui::vec2(40.0, 0.0), true), 40.0);
        // 下へ回すと横方向は負の値で届くため、負の量になる（縮小）。
        assert_eq!(wheel_zoom_delta(egui::vec2(-40.0, 0.0), true), -40.0);
        // Shift時、横が0なら縦にフォールバック
        assert_eq!(wheel_zoom_delta(egui::vec2(0.0, 40.0), true), 40.0);
        assert_eq!(wheel_zoom_delta(egui::vec2(0.0, 0.0), false), 0.0);
    }

    #[test]
    fn unsupported_file_shows_notice() {
        let dir = std::env::temp_dir().join("image-viewer-test-0.1.3");
        let _ = fs::create_dir_all(&dir);
        let txt = dir.join("note.txt");
        fs::write(&txt, "hello").unwrap();
        // 1×1のPNGを作って同じフォルダに置く
        let png = dir.join("a.png");
        let img = image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 0, 0, 255]));
        img.save(&png).unwrap();
        let mut app = ViewerApp::new_test();
        app.open_file(&txt);
        assert_eq!(app.unsupported_notice.as_deref(), Some("note.txt"));
        // 一覧には開けるファイルだけが並ぶ
        assert_eq!(app.files, vec![png.clone()]);
        // 画像を開くと通知は消える
        app.open_file(&png);
        assert!(app.unsupported_notice.is_none());
        assert_eq!(app.files.len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn heic_sample_decodes() {
        let Ok(path) = std::env::var("HEIC_TEST_FILE") else {
            eprintln!("HEIC_TEST_FILE が設定されていないため、HEICのテストを省略します");
            return;
        };
        let t = Instant::now();
        let img = load_heic(Path::new(&path)).expect("HEICをデコードできること");
        eprintln!("HEIC decode: {}x{} in {:?}", img.width, img.height, t.elapsed());
        assert!(img.width > 0 && img.height > 0);
        assert_eq!(img.rgba.len(), img.width as usize * img.height as usize * 4);
        // 真っ黒・真っ白のベタ画像でないこと
        let mean: f64 = img
            .rgba
            .chunks_exact(4)
            .map(|p| (p[0] as f64 + p[1] as f64 + p[2] as f64) / 3.0)
            .sum::<f64>()
            / (img.rgba.len() / 4) as f64;
        assert!(mean > 5.0 && mean < 250.0, "mean brightness: {mean}");
    }

    #[test]
    fn hand_cursors_are_valid() {
        let (palm, grab) = make_hand_cursors(1.0);
        for img in [&palm, &grab] {
            assert_eq!(img.size, [32, 32]);
            assert_eq!(img.rgba.len(), 32 * 32 * 4);
            assert!(img.hotspot[0] < 32 && img.hotspot[1] < 32);
            // 不透明なピクセルがそれなりにあり、白い内側があること
            let opaque = img.rgba.chunks_exact(4).filter(|p| p[3] > 200).count();
            assert!(opaque > 100, "opaque pixels: {opaque}");
            let white = img
                .rgba
                .chunks_exact(4)
                .filter(|p| p[3] > 200 && p[0] > 200)
                .count();
            assert!(white > 50, "white pixels: {white}");
        }
        // 目視確認用にPNGを出す（/tmp/hand_palm.png など）
        for (img, name) in [(&palm, "palm"), (&grab, "grab")] {
            let buf = image::RgbaImage::from_raw(
                img.size[0] as u32,
                img.size[1] as u32,
                img.rgba.to_vec(),
            )
            .expect("cursor rgba");
            let big =
                image::imageops::resize(&buf, 128, 128, image::imageops::FilterType::Nearest);
            let _ = big.save(format!("/tmp/hand_{name}.png"));
        }
    }

    #[test]
    fn snap_zoom_behaviour() {
        // fit=0.5 のとき zoom=2.0 が100%。110%から細かく縮小すると100%に吸着する。
        let fit = 0.5;
        let old = 2.2; // 110%
        let new = old / 1.05; // 約104.8%（範囲内）
        assert!((snap_zoom(old, new, fit) * fit - 1.0).abs() < 1e-6);
        // 100%から拡大するときは吸着しない（100%から動けなくなるため）。
        let old = 2.0; // 100%
        let new = old * 1.05; // 105%（範囲内だが離れるときなので吸着しない）
        assert!((snap_zoom(old, new, fit) - new).abs() < 1e-6);
        // 90%から拡大して範囲に入ると吸着する。
        let old = 1.8; // 90%
        let new = old * 1.05; // 94.5%（範囲外）
        assert!((snap_zoom(old, new, fit) - new).abs() < 1e-6);
        let old = 1.8 * 1.05; // 94.5%
        let new = old * 1.05; // 約99.2%（範囲内）
        assert!((snap_zoom(old, new, fit) * fit - 1.0).abs() < 1e-6);
        // 120%のように範囲外はそのまま。
        let old = 2.0;
        let new = old * 1.2;
        assert!((snap_zoom(old, new, fit) - new).abs() < 1e-6);
    }
}
