use std::path::Path;

fn main() {
    let archive = std::env::args()
        .nth(1)
        .expect("usage: rpa_check <file.rpa> [out]");
    let path = Path::new(&archive);
    let rpa = fastview_core::rpa::RpaArchive::open(path).expect("open");
    println!("version: {} entries: {}", rpa.version, rpa.entries.len());
    let mut total = 0u64;
    for (name, entry) in rpa.entries.iter().take(5) {
        println!(
            "  {name} ({} bytes, {} parts)",
            entry.size,
            entry.parts.len()
        );
        total += entry.size;
    }
    println!("first 5 size: {total}");
    if let Some(out) = std::env::args().nth(2) {
        let dest = Path::new(&out);
        let files = rpa.extract(path, dest).expect("extract");
        println!("extracted {files} files to {}", dest.display());
    }
}
