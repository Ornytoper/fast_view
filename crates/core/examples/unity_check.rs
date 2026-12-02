//! Проверка обзора и распаковки сборки Unity на живом файле.
//!
//!     cargo run -p fastview-core --example unity_check -- \
//!         "/path/Game_Data" [/tmp/unpacked]
//!
//! Обзор идёт тем же путём, что и превью в приложении: `classify` →
//! `render_preview` → список содержимого.

use std::path::Path;
use std::time::Instant;

use fastview_core::classify::classify;
use fastview_core::preview::read_head;
use fastview_core::render::{RenderContext, RenderedPreview, render_preview};
use fastview_core::unity;

fn main() {
    let mut args = std::env::args().skip(1);
    let input = args.next().expect("путь к сборке Unity");
    let output = args.next();
    let path = Path::new(&input);

    let head = read_head(path, 4096).unwrap_or_default();
    let class = classify(path, &head, path.is_dir());
    println!("классификация: {:?} · {}", class.kind, class.mime);

    let started = Instant::now();
    match render_preview(path, &RenderContext::default()) {
        Ok(RenderedPreview::Archive { data, .. }) => {
            println!(
                "{} · {} элементов, всего {}, {:.3} с",
                data.format,
                data.entries.len(),
                data.total,
                started.elapsed().as_secs_f32()
            );
            for entry in data.entries.iter().take(15) {
                println!("  {:<48} {:>12}", entry.name, entry.size);
            }
        }
        Ok(other) => println!("неожиданное превью: {other:?}"),
        Err(error) => println!("ошибка превью: {error}"),
    }

    if let Some(output) = output {
        let started = Instant::now();
        let files = unity::extract(path, Path::new(&output), 20 << 30, &mut |progress| {
            println!(
                "  прогресс: {}/{} файлов",
                progress.done_files, progress.total_files
            );
        })
        .expect("распаковка");
        println!(
            "записано файлов: {files}, {:.1} с",
            started.elapsed().as_secs_f32()
        );
    }
}
