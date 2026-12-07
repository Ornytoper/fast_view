// Копирует ресурсы pdf.js (cmaps, wasm-декодеры, стандартные шрифты)
// из node_modules в static/pdfjs для раздачи из бандла.
// static/pdfjs не хранится в git (см. .gitignore).
import { cpSync, existsSync, mkdirSync, rmSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const source = join(root, "node_modules", "pdfjs-dist");
const target = join(root, "static", "pdfjs");

if (!existsSync(source)) {
  console.error("pdfjs-dist не установлен (npm install)");
  process.exit(1);
}

mkdirSync(target, { recursive: true });
for (const dir of ["cmaps", "standard_fonts", "wasm"]) {
  cpSync(join(source, dir), join(target, dir), { recursive: true });
}
// quickjs-eval нужен только sandbox-варианту pdf.js (pdf.sandbox.mjs),
// а приложение использует основной билд: файлы мёртвы в бандле и только
// увеличивают поверхность раздачи из static/.
for (const dead of ["quickjs-eval.js", "quickjs-eval.wasm"]) {
  rmSync(join(target, "wasm", dead), { force: true });
}
console.log("pdf.js assets → static/pdfjs");
