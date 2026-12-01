use std::path::Path;

fn main() {
    let source = std::env::args()
        .nth(1)
        .expect("usage: rpgmvp_check <image.rpgmvp> [out.png]");
    let data = fastview_core::rpgmvp::decode(Path::new(&source), None).expect("decode");
    println!("decoded {} bytes", data.len());
    if let Some(out) = std::env::args().nth(2) {
        std::fs::write(out, data).expect("write");
    }
}
