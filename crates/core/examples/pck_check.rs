use std::path::Path;

fn main() {
    let path = std::env::args()
        .nth(1)
        .expect("usage: pck_check <file.pck>");
    let listing = fastview_core::pck::list(Path::new(&path)).expect("list pck");
    println!("{}: {} files", listing.format, listing.total);
    for entry in listing.entries.iter().take(20) {
        println!("{:>10}  {}", entry.size, entry.name);
    }
}
