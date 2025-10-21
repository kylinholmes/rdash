use eframe::{egui, NativeOptions};
use egui_extras::{Column, TableBuilder};
use parking_lot::RwLock;
use polars::prelude::*;
use std::{sync::Arc, fs, path::PathBuf, time::{Duration, SystemTime}};
use std::thread;

#[derive(Clone)]
struct Shared {
    df: Arc<RwLock<Option<DataFrame>>>,
    cols: Arc<RwLock<Vec<String>>>,
    last_loaded_at: Arc<RwLock<Option<SystemTime>>>,
    reload_now: Arc<RwLock<bool>>, // 手动触发一次强制重载
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            df: Arc::new(RwLock::new(None)),
            cols: Arc::new(RwLock::new(vec![])),
            last_loaded_at: Arc::new(RwLock::new(None)),
            reload_now: Arc::new(RwLock::new(false)),
        }
    }
}

struct App {
    shared: Shared,
    row_height: f32,
    info_text: String,
}

impl App {
    fn new(shared: Shared, csv_path: PathBuf) -> Self {
        let s2 = shared.clone();
            let csv_path_for_thread = csv_path.clone();
        // spawn a lightweight thread that polls the CSV file every ~1s and reloads if modified.
        thread::spawn(move || {
            let mut last_mtime: Option<SystemTime> = None;
            loop {
                let meta = fs::metadata(&csv_path_for_thread).ok();
                let mtime = meta.and_then(|m| m.modified().ok());
                let force = { *s2.reload_now.read() };
                let should_reload = force || match (mtime, last_mtime) {
                    (Some(m), Some(l)) => m > l,
                    (Some(_), None) => true,
                    _ => false,
                };
                if should_reload {
                        if let Ok(df) = read_csv_to_df(&csv_path_for_thread) {
                            let names = df.get_column_names();
                            let cols: Vec<String> = names.iter().map(|s| s.to_string()).collect();
                        *s2.df.write() = Some(df);
                        *s2.cols.write() = cols;
                        *s2.last_loaded_at.write() = mtime;
                        // 清除强制标志
                        *s2.reload_now.write() = false;
                    }
                    last_mtime = mtime;
                }
                thread::sleep(Duration::from_millis(1000));
            }
        });

        Self {
            shared,
            row_height: 24.0,
            info_text: format!("Watching: {}", csv_path.display()),
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            let loaded = self.shared.last_loaded_at.read().clone();
            ui.horizontal(|ui| {
                ui.label(&self.info_text);
                if let Some(t) = loaded {
                    ui.separator();
                    ui.label(format!("Last reload: {:?}", t));
                }
                if ui.button("Force reload").clicked() {
                    *self.shared.reload_now.write() = true;
                }
            });
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            let guard = self.shared.df.read();
            if guard.is_none() {
                ui.label("Loading CSV… (make sure the file exists and has a header row)");
                return;
            }
            let df = guard.as_ref().unwrap();
            let cols = self.shared.cols.read().clone();
            let row_count = df.height();

            // Build columns
            let mut table = TableBuilder::new(ui)
                .striped(true)
                .sense(egui::Sense::click())
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .min_scrolled_height(0.0);

            for _ in 0..cols.len() {
                table = table.column(Column::remainder().resizable(true));
            }

            table
                .header(self.row_height, |mut header| {
                    for name in &cols {
                        header.col(|ui| {
                            ui.strong(name);
                        });
                    }
                })
                .body(|body| {
                    body.rows(self.row_height, row_count, |mut row| {
                        let row_index = row.index();
                        for name in &cols {
                            let series = df.column(name).unwrap();
                            let any = series.get(row_index);
                            let cell_text = match any {
                                Ok(v) => match v {
                                    AnyValue::Null => String::new(),
                                    _ => v.to_string(),
                                },
                                Err(_) => String::from("<err>"),
                            };
                            row.col(|ui| {
                                ui.label(cell_text);
                            });
                        }
                    });
                });
        });

        // Tick ~4fps to stay reactive without burning CPU
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
}

fn read_csv_to_df(path: &PathBuf) -> anyhow::Result<DataFrame> {
    // Use Polars CsvReader with has_header(true) and ignore errors per line (simple demo)
    let file = std::fs::File::open(path)?;
    let df = CsvReader::new(file)
        .finish()?; // 采用默认选项（包含表头推断）
    Ok(df)
}

fn main() -> eframe::Result<()> {
    // CSV path: first arg or default to ./sample.csv
    let csv_path = std::env::args().nth(1).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("sample.csv"));

    let shared = Shared::default();
    let app = App::new(shared, csv_path);

    let native = NativeOptions::default();
    eframe::run_native("rdash — CSV Live Board", native, Box::new(|_cc| Ok(Box::new(app)))) // 修正：wrap in Ok()
}
