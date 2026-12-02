use std::path::Path;

fn main() {
    let path = std::env::args()
        .nth(1)
        .expect("usage: pck_check <file.pck> [hcpk-key-hex]");
    // Ключ HCPK: из окружения или вторым аргументом (64 hex-символа).
    let key = std::env::var("FASTVIEW_HCPK_KEY")
        .ok()
        .or_else(|| std::env::args().nth(2));
    if let Some(hex) = key
        && let Some(key) = hex32(&hex)
    {
        fastview_core::keys::set_hcpk(Some(key));
    }

    let listing = fastview_core::pck::list(Path::new(&path)).expect("list pck");
    println!("{}: {} files", listing.format, listing.total);
    for entry in listing.entries.iter().take(20) {
        println!("{:>10}  {}", entry.size, entry.name);
    }
}

fn hex32(value: &str) -> Option<[u8; 32]> {
    let value = value.trim();
    if value.len() != 64 {
        return None;
    }
    let mut key = [0u8; 32];
    for (index, chunk) in value.as_bytes().as_chunks::<2>().0.iter().enumerate() {
        key[index] = u8::from_str_radix(std::str::from_utf8(chunk).ok()?, 16).ok()?;
    }
    Some(key)
}
