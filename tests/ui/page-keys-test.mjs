// PgUp/PgDn должны работать из любого фокуса, кроме текстовых полей:
// нативные медиа-контролы WebKit, HTML-iframe и поиск не должны «съедать»
// клавиши. Стенд — Chromium с моком Tauri API.
// Запуск: node tests/ui/make-preview.mjs && node tests/ui/page-keys-test.mjs
import http from "node:http";
import fs from "node:fs";
import path from "node:path";
import url from "node:url";
import { chromium } from "playwright-core";

const here = path.dirname(url.fileURLToPath(import.meta.url));
const site = path.join(here, ".site");
const types = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript",
  ".css": "text/css",
  ".png": "image/png",
  ".jpg": "image/jpeg",
  ".svg": "image/svg+xml",
  ".json": "application/json",
  ".ttf": "font/ttf",
  ".webm": "video/webm",
  ".pdf": "application/pdf",
};
const server = http.createServer((req, res) => {
  let file = path.join(site, decodeURIComponent(req.url.split("?")[0]));
  if (!file.startsWith(site)) {
    res.writeHead(403).end();
    return;
  }
  if (!fs.existsSync(file) || fs.statSync(file).isDirectory()) {
    file = path.join(site, "index.html");
  }
  res.writeHead(200, {
    "content-type": types[path.extname(file)] ?? "application/octet-stream",
  });
  fs.createReadStream(file).pipe(res);
});
await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
const port = server.address().port;

const chromePath =
  process.env.CHROME_PATH ??
  (chromium.executablePath() ??
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome");
const browser = await chromium.launch({ executablePath: chromePath, headless: true });
const page = await browser.newPage({ viewport: { width: 1200, height: 780 } });
const errors = [];
page.on("pageerror", (error) => errors.push(String(error)));

let failed = false;
function check(label, ok, extra = "") {
  console.log(`${ok ? "OK  " : "FAIL"} ${label}${extra ? ` — ${extra}` : ""}`);
  if (!ok) failed = true;
}

async function row(name) {
  const rows = page.locator(".row");
  for (let index = 0; index < (await rows.count()); index++) {
    const candidate = rows.nth(index);
    if ((await candidate.locator(".name").innerText()) === name) return candidate;
  }
  throw new Error(`no row ${name}`);
}
const cursorIndex = () =>
  page.evaluate(() =>
    [...document.querySelectorAll(".row")].findIndex((row) =>
      row.classList.contains("cursor"),
    ),
  );
const activeTag = () =>
  page.evaluate(() => document.activeElement?.tagName ?? "NONE");

await page.goto(`http://127.0.0.1:${port}/`, { waitUntil: "networkidle" });
await page.evaluate(() => localStorage.clear());
await page.reload({ waitUntil: "networkidle" });
await page.waitForSelector(".row");
await (await row("formats")).locator("button.folder-toggle").click();
await page.waitForTimeout(400);

// 1. Поиск: PgDown забирает фокус у input и листает список.
const search = page.locator("input.search");
await search.click();
await search.fill("clip");
await page.waitForTimeout(350);
const beforeSearch = await cursorIndex();
await page.keyboard.press("PageDown");
await page.waitForTimeout(250);
const afterSearch = await cursorIndex();
check("PgDown из поиска листает список", afterSearch > beforeSearch, `${beforeSearch} -> ${afterSearch}`);
check("PgDown снимает фокус с поиска", (await activeTag()) !== "INPUT", await activeTag());
await search.click();
await search.press("Escape");
await page.waitForTimeout(250);

// 2. Нативные контролы video: keydown перехватывается в capture-фазе.
await (await row("clip.mp4")).click();
await page.waitForTimeout(500);
await page.evaluate(() => document.querySelector(".preview video")?.focus());
check("фокус на video", (await activeTag()) === "VIDEO", await activeTag());
const beforeVideo = await cursorIndex();
await page.keyboard.press("PageDown");
await page.waitForTimeout(350);
const afterVideo = await cursorIndex();
check(
  "PgDown при фокусе на video листает список",
  afterVideo !== beforeVideo,
  `${beforeVideo} -> ${afterVideo}`,
);

// 3. HTML-iframe: клик внутри не должен отбирать клавиатуру у окна.
await (await row("page.html")).click();
await page.waitForSelector(".html-frame");
await page.waitForTimeout(300);
await page.frameLocator(".html-frame").locator("body").click();
await page.waitForTimeout(250);
check("клик по HTML-iframe не оставляет фокус в iframe", (await activeTag()) !== "IFRAME", await activeTag());
const beforeIframe = await cursorIndex();
await page.keyboard.press("PageDown");
await page.waitForTimeout(350);
const afterIframe = await cursorIndex();
check(
  "PgDown после HTML-iframe листает список",
  afterIframe !== beforeIframe,
  `${beforeIframe} -> ${afterIframe}`,
);
check("нет ошибок страницы", errors.length === 0, errors.join(" | "));

await browser.close();
server.close();
if (failed) process.exitCode = 1;
