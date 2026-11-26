use std::time::Instant;

fn main() {
    let dir = std::env::args().nth(1).expect("usage: bench_list <dir>");
    let path = std::path::Path::new(&dir);
    for run in 1..=3 {
        let start = Instant::now();
        let entries = fastview_core::listing::list_dir(path).unwrap();
        println!(
            "run {run}: {} entries in {:?}",
            entries.len(),
            start.elapsed()
        );
    }
}
