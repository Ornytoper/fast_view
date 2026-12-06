// Гонка «watcher во время навигации»: пока loadDir новой папки читается,
// событие dir-changed запускает refresh() по СТАРОМУ dir — он не должен
// ни применить старый список, ни отменить загрузку новой папки.
// Запуск: node tests/ui/stale-test.mjs (после tests/ui/make-preview.mjs).
import http from "node:http";
import fs from "node:fs";
import path from "node:path";
import url from "node:url";
import { chromium } from "playwright-core";

const here = path.dirname(url.fileURLToPath(import.meta.url));
const site = path.join(here, ".site");
const types = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".png": "image/png", ".jpg": "image/jpeg", ".webm": "video/webm" };
const server = http.createServer((req, res) => {
  let file = path.join(site, decodeURIComponent(req.url.split("?")[0]));
  if (!file.startsWith(site)) { res.writeHead(403).end(); return; }
  if (!fs.existsSync(file) || fs.statSync(file).isDirectory()) file = path.join(site, "index.html");
  res.writeHead(200, { "content-type": types[path.extname(file)] ?? "application/octet-stream" });
  fs.createReadStream(file).pipe(res);
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const port = server.address().port;

const entry = (dir, name) => ({
  name,
  path: `${dir}/${name}`,
  isDir: false,
  size: 10,
  modifiedMs: 1700000000000,
  ext: name.split(".").pop(),
  hasSubdirs: false,
});
const A = "/mock/A";
const B = "/mock/B";
const listingA = [entry(A, "old-file-1.txt"), entry(A, "old-file-2.txt"), entry(A, "old-file-3.txt")];
const listingB = [entry(B, "new-file-1.txt"), entry(B, "new-file-2.txt"), entry(B, "new-file-3.txt")];

const mock = `
  const callbacks = {};
  const listeners = {};
  const listings = { "/mock/A": ${JSON.stringify(listingA)}, "/mock/B": ${JSON.stringify(listingB)} };
  window.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: "main" }, currentWebview: { label: "main" } },
    transformCallback(cb, once) { const id = Math.floor(Math.random() * 1e9); callbacks[id] = once ? (...a) => { delete callbacks[id]; cb(...a); } : cb; return id; },
    unregisterCallback(id) { delete callbacks[id]; },
    convertFileSrc(p) { return p; },
    async invoke(cmd, args = {}) {
      if (cmd === "bootstrap") return { dir: "/mock/A", file: null, openPreview: false, networkUrl: null };
      if (cmd === "list_dir") {
        // Медленный листинг: окно гонки 400 мс.
        await new Promise((r) => setTimeout(r, 400));
        const l = listings[args.path];
        if (!l) throw "no dir " + args.path;
        return l;
      }
      if (cmd === "get_settings") return { sortKey: "name", sortDesc: false, showHidden: false, locale: "", iconSize: 20, lastExtractDir: "", hoverAutoplay: true };
      if (cmd === "set_settings") return null;
      if (cmd === "network_list_mounts") return [];
      if (cmd === "debug_log") return null;
      if (cmd === "plugin:event|listen") { listeners[args.event] = args.handler; return 1; }
      if (cmd === "plugin:event|unlisten") return null;
      throw new Error("unknown " + cmd);
    },
  };
  window.__emit = (event, payload) => { const h = callbacks[listeners[event]]; if (h) h({ event, id: 1, payload }); };
`;

const indexPath = path.join(site, "index.html");
let html = fs.readFileSync(indexPath, "utf8");
const marker = "/*stale-mock*/";
// Мок добавляем один раз: повторный запуск теста не должен накапливать
// копии скрипта в index.html (второй `const callbacks` даёт SyntaxError).
if (!html.includes(marker)) {
  html = html.replace("</head>", `<script>${marker}${mock}</script></head>`);
  fs.writeFileSync(indexPath, html);
}

const browser = await chromium.launch({
  // Браузер: CHROME_PATH (по умолчанию — Chromium из кэша playwright-core;
  // на другой машине укажите CHROME_PATH), как в остальных UI-тестах.
  executablePath:
    process.env.CHROME_PATH ?? chromium.executablePath() ?? undefined,
  headless: true,
});
const page = await browser.newPage({ viewport: { width: 1200, height: 780 } });
const errors = [];
page.on("pageerror", (e) => errors.push(String(e)));
function check(label, ok, extra = "") {
  console.log(`${ok ? "OK  " : "FAIL"}  ${label}${extra ? " — " + extra : ""}`);
  if (!ok) process.exitCode = 1;
}

await page.goto(`http://127.0.0.1:${port}/`);
await page.waitForTimeout(1200);

// Стартовый список — файлы папки A.
const initialTexts = (await page.locator(".row .name").allInnerTexts()).join(",");
check("стартовая папка A", initialTexts.includes("old-file-1") && !initialTexts.includes("new-file"), initialTexts);

// Навигация в B и сразу — событие watcher'а в окне загрузки.
await page.evaluate(() => {
  window.__emit("open-request", { path: "/mock/B", openPreview: false, isDir: true });
});
await page.waitForTimeout(120); // внутри 400-мс окна list_dir
await page.evaluate(() => {
  window.__emit("dir-changed", null);
});
await page.waitForTimeout(1200);

const names = await page.locator(".row .name").allInnerTexts();
const stale = names.filter((name) => name.includes("old-file"));
const fresh = names.filter((name) => name.includes("new-file"));
check("после навигации показана папка B целиком", fresh.length === 3, names.join(","));
check("файлов из старой папки нет", stale.length === 0, stale.join(","));
check("нет ошибок страницы", errors.length === 0, errors.join("; "));

await browser.close();
server.close();
