#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT="$ROOT/fixtures"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

rm -rf "$OUT"
mkdir -p "$OUT"/{text,code,images,office,media,archives,binary,edge,big}

say() { printf '  %s\n' "$*"; }

# ---------- text ----------
printf 'Привет, fast_view!\nЭто UTF-8 текст.\n' > "$OUT/text/hello-utf8.txt"
printf 'CP1251: Привет, мир!\n' | iconv -f UTF-8 -t CP1251 > "$OUT/text/hello-cp1251.txt"
{ printf '\xFF\xFE'; printf 'UTF-16LE: привет\n' | iconv -f UTF-8 -t UTF-16LE; } \
  > "$OUT/text/hello-utf16le.txt"
printf 'no newline at end' > "$OUT/text/no-newline.txt"
: > "$OUT/text/empty.txt"
say "text"

# ---------- code ----------
cat > "$OUT/code/greeter.rs" <<'EOF'
fn main() {
    println!("hello from fixture");
}
EOF
cat > "$OUT/code/app.ts" <<'EOF'
export function add(a: number, b: number): number {
  return a + b;
}
EOF
cat > "$OUT/code/data.json" <<'EOF'
{ "name": "fast_view", "ok": true, "items": [1, 2, 3] }
EOF
cat > "$OUT/code/table.csv" <<'EOF'
name,qty,price
apple,3,1.20
pear,10,0.80
EOF
cat > "$OUT/code/readme.md" <<'EOF'
# fast_view

Быстрый просмотр файлов по **Space**.
EOF
cat > "$OUT/code/page.html" <<'EOF'
<!doctype html><html><body><h1>fixture</h1><script>alert(1)</script></body></html>
EOF
say "code"

# ---------- images ----------
printf '%s' 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==' \
  | base64 -d > "$OUT/images/pixel.png"
printf '%s' '/9j/4AAQSkZJRgABAQEAYABgAAD/2wBDAAgGBgcGBQgHBwcJCQgKDBQNDAsLDBkSEw8UHRofHh0aHBwgJC4nICIsIxwcKDcpLDAxNDQ0Hyc5PTgyPC4zNDL/wAALCAABAAEBAREA/8QAFAABAAAAAAAAAAAAAAAAAAAACf/EABQQAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQEAAD8AVN//2Q==' \
  | base64 -d > "$OUT/images/pixel.jpg"
printf '%s' 'R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7' \
  | base64 -d > "$OUT/images/pixel.gif"
printf '%s' 'UklGRiIAAABXRUJQVlA4IBYAAAAwAQCdASoBAAEADsD+JaQAA3AAAAAA' \
  | base64 -d > "$OUT/images/pixel.webp"
cat > "$OUT/images/gradient.svg" <<'EOF'
<svg xmlns="http://www.w3.org/2000/svg" width="1920" height="1080" viewBox="0 0 1920 1080">
  <defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1">
    <stop offset="0" stop-color="#1e3a8a"/><stop offset="1" stop-color="#f59e0b"/>
  </linearGradient></defs>
  <rect width="1920" height="1080" fill="url(#g)"/>
  <text x="960" y="560" font-size="120" text-anchor="middle" fill="#fff">fast_view</text>
</svg>
EOF
say "images"

# ---------- pdf + office ----------
if command -v soffice >/dev/null; then
  cat > "$TMP/doc.html" <<'EOF'
<html><body><h1>fast_view fixture</h1><p>Документ для проверки превью.</p>
<table border="1"><tr><td>a</td><td>1</td></tr><tr><td>b</td><td>2</td></tr></table></body></html>
EOF
  soffice --headless --convert-to pdf --outdir "$OUT/office" "$TMP/doc.html" >/dev/null 2>&1 || true
  mv "$OUT/office/doc.pdf" "$OUT/office/sample.pdf" 2>/dev/null || true
  soffice --headless --convert-to 'docx:MS Word 2007 XML' --outdir "$OUT/office" \
    "$TMP/doc.html" >/dev/null 2>&1 || true
  soffice --headless --convert-to 'odt:writer8' --outdir "$OUT/office" \
    "$TMP/doc.html" >/dev/null 2>&1 || true

  printf 'name,qty\napple,3\npear,10\n' > "$TMP/table.csv"
  if dpkg -s libreoffice-calc >/dev/null 2>&1; then
    soffice --headless --convert-to xlsx --outdir "$OUT/office" "$TMP/table.csv" >/dev/null 2>&1 || true
    soffice --headless --convert-to ods --outdir "$OUT/office" "$TMP/table.csv" >/dev/null 2>&1 || true
  fi
  say "office"

  if python3 -c "import pptx" >/dev/null 2>&1; then
    python3 - "$OUT/office/slides.pptx" <<'PY'
import sys

from pptx import Presentation

prs = Presentation()
slide = prs.slides.add_slide(prs.slide_layouts[0])
slide.shapes.title.text = "fast_view fixture"
slide.placeholders[1].text = "Проверка офисного превью: pptx"
prs.save(sys.argv[1])
PY
    say "pptx"
  fi
fi

# ---------- media (нужен ffmpeg) ----------
if command -v ffmpeg >/dev/null; then
  ffmpeg -loglevel error -f lavfi -i testsrc=duration=3:size=640x360:rate=30 \
    -pix_fmt yuv420p -y "$OUT/media/clip.mp4"
  ffmpeg -loglevel error -f lavfi -i sine=frequency=440:duration=3 \
    -y "$OUT/media/tone.mp3"
  say "media"
fi

# ---------- archives ----------
mkdir -p "$TMP/archive/sub"
printf 'inside archive\n' > "$TMP/archive/sub/note.txt"
printf '{"a":1}\n' > "$TMP/archive/data.json"
(cd "$TMP/archive" && zip -qr "$OUT/archives/sample.zip" .)
tar -czf "$OUT/archives/sample.tar.gz" -C "$TMP/archive" .
if command -v 7z >/dev/null; then
  (cd "$TMP/archive" && 7z a -bso0 -bsp0 "$OUT/archives/sample.7z" . >/dev/null)
fi
say "archives"

# ---------- binary ----------
cp /bin/true "$OUT/binary/true.elf"
cp "$(readlink -f /lib/x86_64-linux-gnu/libm.so.6)" "$OUT/binary/libm.so" 2>/dev/null || true
head -c 4096 /dev/urandom > "$OUT/binary/random.bin"
say "binary"

# ---------- edge ----------
ln -s /nonexistent-fastview-target "$OUT/edge/broken-link"
printf 'no read permission\n' > "$OUT/edge/no-read.txt"
chmod 000 "$OUT/edge/no-read.txt"
printf 'just a file\n' > "$OUT/edge/space in name.txt"
mkdir -p "$OUT/edge/many-files"
for i in $(seq -w 1 20000); do : > "$OUT/edge/many-files/file-$i.txt"; done
say "edge"

# ---------- big ----------
head -c 52428800 /dev/zero | tr '\0' 'a' > "$OUT/big/huge-50mb.txt"
say "big"

find "$OUT" -type f | wc -l
du -sh "$OUT"
