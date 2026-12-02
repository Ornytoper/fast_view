use std::path::Path;

fn main() {
    let source = std::env::args()
        .nth(1)
        .expect("usage: rpgmvp_check <image.rpgmvp> [out.png] [key-hex]");
    // Ключ MV: из окружения или третьим аргументом (32 hex-символа).
    let key = std::env::var("FASTVIEW_RPGMVP_KEY")
        .ok()
        .or_else(|| std::env::args().nth(3));
    if let Some(hex) = key
        && let Some(key) = hex16(&hex)
    {
        fastview_core::keys::set_rpgmvp(Some(key));
    }

    let data = fastview_core::rpgmvp::decode(Path::new(&source), None).expect("decode");
    println!("decoded {} bytes", data.len());
    if let Some(out) = std::env::args().nth(2) {
        std::fs::write(out, data).expect("write");
    }
}

fn hex16(value: &str) -> Option<[u8; 16]> {
    let value = value.trim();
    if value.len() != 32 {
        return None;
    }
    let mut key = [0u8; 16];
    for (index, chunk) in value.as_bytes().as_chunks::<2>().0.iter().enumerate() {
        key[index] = u8::from_str_radix(std::str::from_utf8(chunk).ok()?, 16).ok()?;
    }
    Some(key)
}
