# rdash — ultra-light CSV live board (egui + polars)

## Quick start
```bash
cd rdash
cargo run --release -- sample.csv
```

- The app polls `sample.csv` every ~1s and reloads when it sees the file modified time change.
- It renders a read-only, virtualized table with sticky header.
- Replace `sample.csv` with your own CSV with a header row.
- Keep appending to the CSV from another process — the UI updates automatically.

## Notes
- Minimal dependencies: `eframe/egui_extras` for UI, `polars` for fast CSV reading.
- This is a bare-bones demo to keep it simple and "开箱即用".
- Next steps: add filter/sort/group (via Polars expressions) and a tiny query bar.
