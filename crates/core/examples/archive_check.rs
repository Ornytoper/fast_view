use std::path::Path;

fn main() {
    let archive = std::env::args()
        .nth(1)
        .expect("usage: archive_check <archive> <out>");
    let out = std::env::args().nth(2).expect("out dir");
    let count = fastview_core::archive_extract::extract(Path::new(&archive), Path::new(&out))
        .expect("extract");
    println!("extracted {count} files to {out}");
}
