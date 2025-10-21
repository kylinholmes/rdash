#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]

use eframe::{egui, NativeOptions};
use egui::RichText;
use egui_extras::{Column, TableBuilder};
use parking_lot::RwLock;
use polars::prelude::*;
use std::{sync::Arc, fs, path::PathBuf, time::{Duration, SystemTime}};
use std::io::Read;
use std::thread;
use serde::Deserialize;
use std::ffi::OsStr;

#[derive(Clone)]
struct Shared {
    df: Arc<RwLock<Option<DataFrame>>>,
    cols: Arc<RwLock<Vec<String>>>,
    last_loaded_at: Arc<RwLock<Option<SystemTime>>>,
    reload_now: Arc<RwLock<bool>>, // 手动触发一次强制重载
    encoding: Arc<RwLock<EncodingChoice>>, // 解码选项
    current_path: Arc<RwLock<Option<PathBuf>>>, // 当前选中的文件路径，可为空
    loading: Arc<RwLock<bool>>, // 是否在加载中
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            df: Arc::new(RwLock::new(None)),
            cols: Arc::new(RwLock::new(vec![])),
            last_loaded_at: Arc::new(RwLock::new(None)),
            reload_now: Arc::new(RwLock::new(false)),
            encoding: Arc::new(RwLock::new(EncodingChoice::Auto)),
            current_path: Arc::new(RwLock::new(None)),
            loading: Arc::new(RwLock::new(false)),
        }
    }
}

struct App {
    shared: Shared,
    row_height: f32,
    info_text: String,
    fonts_inited: bool,
    palettes: Vec<Palette>,
    palette_names: Vec<String>,
    selected_palette: usize,
    active_colors: Vec<egui::Color32>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EncodingChoice {
    Auto,
    Utf8,
    Gbk,
    Gb18030,
    Big5,
    ShiftJis,
}

impl EncodingChoice {
    fn label(self) -> &'static str {
        match self {
            EncodingChoice::Auto => "Auto",
            EncodingChoice::Utf8 => "UTF-8",
            EncodingChoice::Gbk => "GBK",
            EncodingChoice::Gb18030 => "GB18030",
            EncodingChoice::Big5 => "Big5",
            EncodingChoice::ShiftJis => "Shift-JIS",
        }
    }
}

impl App {
    fn column_color(&self, idx: usize) -> egui::Color32 {
        if !self.active_colors.is_empty() {
            return self.active_colors[idx % self.active_colors.len()];
        }
        if self.palettes.is_empty() {
            // fallback 10 色
            const PALETTE: [(u8, u8, u8); 10] = [
                (244,  67,  54), (255, 152,   0), (255, 235,  59), ( 76, 175,  80), (  0, 150, 136),
                ( 33, 150, 243), (103,  58, 183), (156,  39, 176), (233,  30,  99), (121,  85,  72),
            ];
            let (r, g, b) = PALETTE[idx % PALETTE.len()];
            return egui::Color32::from_rgb(r, g, b);
        }
        let pal = &self.palettes[self.selected_palette];
        pal.color32(idx)
    }
    fn new(shared: Shared, csv_path: Option<PathBuf>) -> Self {
        let s2 = shared.clone();
        if let Some(p) = csv_path.clone() { *s2.current_path.write() = Some(p); }
        // spawn a lightweight thread that polls the CSV file every ~1s and reloads if modified.
        thread::spawn(move || {
            let mut last_mtime: Option<SystemTime> = None;
            let mut last_seen_path: Option<PathBuf> = None;
            loop {
                let opt_path = s2.current_path.read().clone();
                if opt_path != last_seen_path {
                    last_mtime = None; // 路径变化时强制重载
                    last_seen_path = opt_path.clone();
                }
                let meta = opt_path.as_ref().and_then(|p| fs::metadata(p).ok());
                let mtime = meta.and_then(|m| m.modified().ok());
                let force = { *s2.reload_now.read() };
                let should_reload = force || match (mtime, last_mtime) {
                    (Some(m), Some(l)) => m > l,
                    (Some(_), None) => true,
                    _ => false,
                };
                if should_reload {
                    // 标记为加载中
                    *s2.loading.write() = true;
                    if let Some(ref path) = opt_path {
                        let enc = *s2.encoding.read();
                        if let Ok(df) = read_csv_to_df(path, enc) {
                            let names = df.get_column_names();
                            let cols: Vec<String> = names.iter().map(|s| s.to_string()).collect();
                            *s2.df.write() = Some(df);
                            *s2.cols.write() = cols;
                            *s2.last_loaded_at.write() = Some(std::time::SystemTime::now());
                        }
                    }
                    // 清除强制标志（即使没有路径也清除，避免忙等）
                    *s2.reload_now.write() = false;
                    // 结束加载状态
                    *s2.loading.write() = false;
                    last_mtime = mtime;
                }
                thread::sleep(Duration::from_millis(1000));
            }
        });

        let (mut palettes, mut palette_names) = load_palettes();
        // 若未发现外部调色板，则内置一个 Tokyo Night 作为默认
        if palettes.is_empty() {
            let tokyo_hex = [
                "#7AA2F7", // blue
                "#F7768E", // red
                "#9ECE6A", // green
                "#E0AF68", // yellow/orange
                "#BB9AF7", // purple
                "#7DCFFF", // cyan
                "#FF9E64", // peach
                "#2AC3DE", // aqua
                "#73DACA", // teal
                "#C0CAF5", // light fg
            ];
            let colors: Vec<egui::Color32> = tokyo_hex.iter().filter_map(|h| parse_hex_color(h)).collect();
            if !colors.is_empty() {
                palettes.push(Palette { colors });
                palette_names.push("Tokyo Night".to_string());
            }
        }
        // 默认选中 Tokyo Night（如果存在），否则第一个
        let mut selected_idx = 0usize;
        for (i, name) in palette_names.iter().enumerate() {
            if name.eq_ignore_ascii_case("tokyo night") || name.eq_ignore_ascii_case("tokyo-night") {
                selected_idx = i;
                break;
            }
        }
        let active_colors = if let Some(p) = palettes.get(selected_idx) {
            reorder_high_contrast(&p.colors)
        } else { vec![] };
        let info_text = match &csv_path {
            Some(p) => format!("{}", p.display()),
            None => String::from("(no file loaded)"),
        };
        Self {
            shared,
            row_height: 28.0,
            info_text,
            fonts_inited: false,
            palettes,
            palette_names,
            selected_palette: selected_idx,
            active_colors,
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // 首次设置中文字体以支持 CJK 显示
        if !self.fonts_inited {
            configure_cjk_fonts(ctx);
            self.fonts_inited = true;
        }
        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            let loaded = self.shared.last_loaded_at.read().clone();
            egui::Frame::none()
                .inner_margin(egui::Margin::symmetric(8.0, 8.0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if *self.shared.loading.read() {
                            ui.add(egui::Spinner::new());
                            ui.label("Loading…");
                            ui.separator();
                        }
                        ui.label(&self.info_text);
                        ui.separator();
                        if ui.button("Open…").clicked() {
                            if let Some(path) = rfd::FileDialog::new().add_filter("CSV", &["csv"]).pick_file() {
                                *self.shared.current_path.write() = Some(path.clone());
                                self.info_text = format!("{}", path.display());
                                *self.shared.reload_now.write() = true;
                            }
                        }
                        if let Some(t) = loaded {
                            ui.separator();
                            let ago = format_since(t);
                            ui.label(format!("{} ({})", format_time_hms(t), ago));
                        }
                        ui.separator();
                // 配色方案选择
                if !self.palette_names.is_empty() {
                    let mut idx = self.selected_palette;
                    egui::ComboBox::from_label("Palette")
                        .selected_text(self.palette_names[idx].as_str())
                        .show_ui(ui, |ui| {
                            for (i, name) in self.palette_names.iter().enumerate() {
                                ui.selectable_value(&mut idx, i, name);
                            }
                        });
                    if idx != self.selected_palette {
                        self.selected_palette = idx;
                        if let Some(p) = self.palettes.get(self.selected_palette) {
                            self.active_colors = reorder_high_contrast(&p.colors);
                        }
                    }
                    ui.separator();
                }
                // 编码选择下拉
                let mut enc_sel = *self.shared.encoding.read();
                egui::ComboBox::from_label("Encoding")
                    .selected_text(enc_sel.label())
                    .show_ui(ui, |ui| {
                        for choice in [
                            EncodingChoice::Auto,
                            EncodingChoice::Utf8,
                            EncodingChoice::Gbk,
                            EncodingChoice::Gb18030,
                            EncodingChoice::Big5,
                            EncodingChoice::ShiftJis,
                        ] {
                            ui.selectable_value(&mut enc_sel, choice, choice.label());
                        }
                    });
                if enc_sel != *self.shared.encoding.read() {
                    *self.shared.encoding.write() = enc_sel;
                    *self.shared.reload_now.write() = true;
                    *self.shared.loading.write() = true;
                }
                if ui.button("Force reload").clicked() {
                    *self.shared.loading.write() = true;
                    *self.shared.reload_now.write() = true;
                }
                    });
                });
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            egui::Frame::none()
                .inner_margin(egui::Margin::symmetric(8.0, 8.0))
                .show(ui, |ui| {
            // 外围边框包裹表格区域（显式描边，增强可见性）
            let border_color = if ui.visuals().dark_mode { egui::Color32::from_gray(84) } else { egui::Color32::from_gray(140) };
            egui::Frame::none()
                .stroke(egui::Stroke::new(1.5, border_color))
                .fill(egui::Color32::TRANSPARENT)
                .inner_margin(egui::Margin::same(0.0))
                .outer_margin(egui::Margin::symmetric(4.0, 4.0))
                .rounding(egui::Rounding::same(2.0))
                .show(ui, |ui| {
            egui::ScrollArea::horizontal()
                .id_salt("table_scroll")
                .show(ui, |ui| {
            // Shift + 鼠标滚轮 -> 横向滚动
            let delta = ui.input(|i| if i.modifiers.shift { i.smooth_scroll_delta } else { egui::vec2(0.0, 0.0) });
            if delta.y.abs() > 0.0 {
                ui.scroll_with_delta(egui::vec2(delta.y, 0.0));
            }
            let guard = self.shared.df.read();
            if guard.is_none() {
                let loading = *self.shared.loading.read();
                if loading {
                    ui.vertical_centered(|ui| {
                        ui.add(egui::Spinner::new());
                        ui.label("Loading…");
                    });
                } else {
                    ui.horizontal(|ui| {
                        ui.label("No data.");
                        if ui.button("Open CSV…").clicked() {
                            if let Some(path) = rfd::FileDialog::new().add_filter("CSV", &["csv"]).pick_file() {
                                *self.shared.current_path.write() = Some(path.clone());
                                self.info_text = format!("{}", path.display());
                                *self.shared.loading.write() = true;
                                *self.shared.reload_now.write() = true;
                            }
                        }
                    });
                }
                return;
            }
            let df = guard.as_ref().unwrap();
            let cols = self.shared.cols.read().clone();
            // 预取各列的 Series，避免每个单元格重复查找
            let series_vec: Vec<Series> = cols
                .iter()
                .map(|name| df.column(name).unwrap().clone())
                .collect();
            let row_count = df.height();

            // Build columns（额外增加首列行号列）
            let mut table = TableBuilder::new(ui)
                .striped(true)
                .sense(egui::Sense::click())
                // 表头居中：在 header 内使用居中布局；单元格垂直居中、水平左到右
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .min_scrolled_height(0.0);

            // 首列：行号（自动宽度，且不可调整）
            table = table.column(Column::auto().resizable(false));
            // 后续数据列：可调整
            for _ in 0..cols.len() {
                table = table.column(Column::auto().resizable(true));
            }

            table
                .header(self.row_height, |mut header| {
                    // 行号列表头：空
                    header.col(|_ui| {});
                    for (i, name) in cols.iter().enumerate() {
                        let fg = self.column_color(i);
                        header.col(|ui| {
                            ui.with_layout(egui::Layout::centered_and_justified(egui::Direction::LeftToRight), |ui| {
                                ui.label(RichText::new(name).strong().color(fg));
                            });
                        });
                    }
                })
                .body(|body| {
                    body.rows(self.row_height, row_count, |mut row| {
                        let row_index = row.index();
                        // 行号列（1-based）
                        row.col(|ui| {
                            ui.add_space(6.0);
                            ui.label(RichText::new(format!("{}", row_index + 1)).color(egui::Color32::LIGHT_GRAY));
                        });
                        // 数据列
                        for (i, series) in series_vec.iter().enumerate() {
                            let any = series.get(row_index);
                            let cell_text = match any {
                                Ok(v) => format_cell_value(v),
                                Err(_) => String::from("<err>"),
                            };
                            let fg = self.column_color(i);
                            row.col(|ui| {
                                ui.label(RichText::new(cell_text).color(fg));
                            });
                        }
                    });
                });
            });
            });
            });
        });

        // 提高刷新频率以让转圈动画更顺滑
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
}

// 将 Polars 的 AnyValue 转为显示用字符串：
// - Null -> ""
// - 其他类型用 to_string 再做一次包裹引号剥离（避免 "..." 的额外引号）
fn format_cell_value(v: AnyValue) -> String {
    if let AnyValue::Null = v {
        return String::new();
    }
    let mut s = v.to_string();
    // 剥离最外层成对引号（双引号或单引号）
    if s.len() >= 2 {
        let bytes = s.as_bytes();
        if (bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\'')
        {
            s = s[1..s.len() - 1].to_string();
        }
    }
    // 将 CSV 转义的重复双引号替换回单个双引号
    if s.contains("\"\"") {
        s = s.replace("\"\"", "\"");
    }
    s
}

// --------------------- 配色方案 ---------------------
#[derive(Debug, Deserialize, Clone)]
struct PaletteFile {
    name: Option<String>,
    colors: Vec<String>, // 例如 ["#F44336", "#FF9800", ...]
}

#[derive(Debug, Clone)]
struct Palette {
    colors: Vec<egui::Color32>,
}

impl Palette {
    fn color32(&self, idx: usize) -> egui::Color32 {
        if self.colors.is_empty() {
            egui::Color32::WHITE
        } else {
            self.colors[idx % self.colors.len()]
        }
    }
}

fn parse_hex_color(s: &str) -> Option<egui::Color32> {
    let t = s.trim();
    let t = t.strip_prefix('#').unwrap_or(t);
    // 支持 RGB 或 RRGGBB 或 AARRGGBB
    match t.len() {
        3 => {
            let r = u8::from_str_radix(&t[0..1].repeat(2), 16).ok()?;
            let g = u8::from_str_radix(&t[1..2].repeat(2), 16).ok()?;
            let b = u8::from_str_radix(&t[2..3].repeat(2), 16).ok()?;
            Some(egui::Color32::from_rgb(r, g, b))
        }
        6 => {
            let r = u8::from_str_radix(&t[0..2], 16).ok()?;
            let g = u8::from_str_radix(&t[2..4], 16).ok()?;
            let b = u8::from_str_radix(&t[4..6], 16).ok()?;
            Some(egui::Color32::from_rgb(r, g, b))
        }
        8 => {
            let a = u8::from_str_radix(&t[0..2], 16).ok()?;
            let r = u8::from_str_radix(&t[2..4], 16).ok()?;
            let g = u8::from_str_radix(&t[4..6], 16).ok()?;
            let b = u8::from_str_radix(&t[6..8], 16).ok()?;
            Some(egui::Color32::from_rgba_unmultiplied(r, g, b, a))
        }
        _ => None,
    }
}

fn load_palettes() -> (Vec<Palette>, Vec<String>) {
    let mut res = Vec::new();
    let mut names = Vec::new();
    let dir = PathBuf::from("palettes");
    if let Ok(entries) = fs::read_dir(&dir) {
        for e in entries.flatten() {
            let path = e.path();
            if path.extension() == Some(OsStr::new("json")) {
                if let Ok(bytes) = fs::read(&path) {
                    if let Ok(pf) = serde_json::from_slice::<PaletteFile>(&bytes) {
                        let colors: Vec<egui::Color32> = pf
                            .colors
                            .iter()
                            .filter_map(|c| parse_hex_color(c))
                            .collect();
                        if !colors.is_empty() {
                            let name = pf.name.unwrap_or_else(|| path.file_stem().unwrap().to_string_lossy().to_string());
                            names.push(name);
                            res.push(Palette { colors });
                        }
                    }
                }
            }
        }
    }
    (res, names)
}

// 将颜色按色相排序后，两端交错取值，构造相邻高对比的序列
fn reorder_high_contrast(colors: &[egui::Color32]) -> Vec<egui::Color32> {
    if colors.len() <= 2 {
        return colors.to_vec();
    }
    let mut items: Vec<(f32, egui::Color32)> = colors
        .iter()
        .map(|c| (rgb_to_hsv(c).0, *c))
        .collect();
    items.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

    let mut res = Vec::with_capacity(colors.len());
    let mut i = 0usize;
    let mut j = items.len().saturating_sub(1);
    let mut take_high = true;
    while i <= j {
        if take_high {
            res.push(items[j].1);
            if j == 0 { break; }
            j -= 1;
        } else {
            res.push(items[i].1);
            i += 1;
        }
        take_high = !take_high;
    }
    res
}

fn rgb_to_hsv(c: &egui::Color32) -> (f32, f32, f32) {
    let r = c.r() as f32 / 255.0;
    let g = c.g() as f32 / 255.0;
    let b = c.b() as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;

    let h = if delta == 0.0 {
        0.0
    } else if max == r {
        60.0 * (((g - b) / delta) % 6.0)
    } else if max == g {
        60.0 * (((b - r) / delta) + 2.0)
    } else {
        60.0 * (((r - g) / delta) + 4.0)
    };
    let h = if h < 0.0 { h + 360.0 } else { h };
    let s = if max == 0.0 { 0.0 } else { delta / max };
    let v = max;
    (h, s, v)
}

// 从系统字体加载常见中文字体，插入到 egui 字体族最前，保障中文字符显示
fn configure_cjk_fonts(ctx: &egui::Context) {
    let candidates = [
        r"C:\\Windows\\Fonts\\msyh.ttc",    // Microsoft YaHei
        r"C:\\Windows\\Fonts\\msyh.ttf",
        r"C:\\Windows\\Fonts\\simhei.ttf",  // SimHei
        r"C:\\Windows\\Fonts\\simsun.ttc",  // SimSun
        r"C:\\Windows\\Fonts\\Deng.ttf",    // DengXian
    ];

    for p in candidates.iter() {
        if let Ok(bytes) = std::fs::read(p) {
            let mut fonts = egui::FontDefinitions::default();
            fonts.font_data.insert("cjk".to_string(), egui::FontData::from_owned(bytes));
            // 将自定义字体置于 Proportional 与 Monospace 的最前面，作为首选/回退
            fonts
                .families
                .get_mut(&egui::FontFamily::Proportional)
                .unwrap()
                .insert(0, "cjk".to_string());
            fonts
                .families
                .get_mut(&egui::FontFamily::Monospace)
                .unwrap()
                .insert(0, "cjk".to_string());
            ctx.set_fonts(fonts);
            break;
        }
    }
}

fn read_csv_to_df(path: &std::path::Path, choice: EncodingChoice) -> anyhow::Result<DataFrame> {
    // 读取全部字节，自动检测编码，必要时转 UTF-8 后再交给 Polars
    let mut f = std::fs::File::open(path)?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf)?;


    // 根据选择进行解码
    let utf8_bytes: Vec<u8> = match choice {
        EncodingChoice::Utf8 => String::from_utf8_lossy(&buf).into_owned().into_bytes(),
        EncodingChoice::Gbk => {
            let (cow, _, _) = encoding_rs::GBK.decode(&buf);
            cow.into_owned().into_bytes()
        }
        EncodingChoice::Gb18030 => {
            let (cow, _, _) = encoding_rs::GB18030.decode(&buf);
            cow.into_owned().into_bytes()
        }
        EncodingChoice::Big5 => {
            let (cow, _, _) = encoding_rs::BIG5.decode(&buf);
            cow.into_owned().into_bytes()
        }
        EncodingChoice::ShiftJis => {
            let (cow, _, _) = encoding_rs::SHIFT_JIS.decode(&buf);
            cow.into_owned().into_bytes()
        }
        EncodingChoice::Auto => {
            // 先尝试 UTF-8
            if let Ok(s) = std::str::from_utf8(&buf) {
                s.as_bytes().to_vec()
            } else {
                // chardetng 猜测编码
                let mut detector = chardetng::EncodingDetector::new();
                detector.feed(&buf, true);
                let enc = detector.guess(None, true);
                let (cow, _, _) = enc.decode(&buf);
                cow.into_owned().into_bytes()
            }
        }
    };

    let cursor = std::io::Cursor::new(utf8_bytes);
    let df = CsvReader::new(cursor).finish()?;
    Ok(df)
}

fn main() -> eframe::Result<()> {
    // CSV path: first arg, otherwise None (启动为空态)
    let csv_path_opt = std::env::args().nth(1).map(PathBuf::from);

    let shared = Shared::default();
    let app = App::new(shared, csv_path_opt);

    let mut native = NativeOptions::default();
    native.viewport = egui::ViewportBuilder::default()
        // 初始窗口尽量轻量：略高于顶部工具栏（含一点余量），宽度保持适中
        .with_inner_size(egui::vec2(960.0, 600.0))
        .with_min_inner_size(egui::vec2(800.0, 500.0));
    eframe::run_native("rdash — CSV Live Board", native, Box::new(|_cc| Ok(Box::new(app)))) // 修正：wrap in Ok()
}

fn format_time_hms(t: std::time::SystemTime) -> String {
    let dt: chrono::DateTime<chrono::Local> = t.into();
    dt.format("%H:%M:%S").to_string()
}

fn format_since(t: std::time::SystemTime) -> String {
    let now = std::time::SystemTime::now();
    let secs = now.duration_since(t).map(|d| d.as_secs()).unwrap_or(0);
    if secs == 0 { "now".to_string() } else { format!("{}s ago", secs) }
}
