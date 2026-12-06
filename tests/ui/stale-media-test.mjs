// Регресс: после открытого видео превью нестандартного (бинарного) файла
// не должно показывать «залипший» кадр <video> из статуса confirm.
// Раньше рамка .media-holder скрывалась только для статуса open,
// поэтому кадр и звук старого видео оставались поверх confirm.
// Запуск: node tests/ui/stale-media-test.mjs (после tests/ui/make-preview.mjs).
import { chromium } from "playwright-core";
import http from "node:http";
import fs from "node:fs";
import path from "node:path";
import url from "node:url";

const here = path.dirname(url.fileURLToPath(import.meta.url));
const site = path.join(here, ".site");
const types = { ".html": "text/html; charset=utf-8", ".js": "text/javascript", ".css": "text/css", ".png": "image/png", ".jpg": "image/jpeg", ".svg": "image/svg+xml", ".json": "application/json", ".ttf": "font/ttf", ".webm": "video/webm", ".pdf": "application/pdf" };
const server = http.createServer((req, res) => {
  let file = path.join(site, decodeURIComponent(req.url.split("?")[0]));
  if (!file.startsWith(site)) { res.writeHead(403).end(); return; }
  if (!fs.existsSync(file) || fs.statSync(file).isDirectory()) file = path.join(site, "index.html");
  res.writeHead(200, { "content-type": types[path.extname(file)] ?? "application/octet-stream" });
  fs.createReadStream(file).pipe(res);
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const port = server.address().port;

const chromePath = process.env.CHROME_PATH ?? chromium.executablePath();
const browser = await chromium.launch({ executablePath: chromePath, headless: true });
const page = await browser.newPage({ viewport: { width: 1200, height: 780 } });
const errors = [];
page.on("pageerror", (e) => errors.push(String(e)));
function check(label, ok, extra = "") {
  console.log(`${ok ? "OK  " : "FAIL"}  ${label}${extra ? " — " + extra : ""}`);
  if (!ok) process.exitCode = 1;
}

await page.goto(`http://127.0.0.1:${port}/`, { waitUntil: "networkidle" });
await page.evaluate(() => localStorage.clear());
await page.reload({ waitUntil: "networkidle" });
await page.waitForSelector(".row");

// Патчим мок: tone.mp3 отдаёт unsupported + binary (нестандартный файл),
// preview отвечает мгновенно, чтобы гонки не мешали.
await page.evaluate(() => {
  const orig = window.__TAURI_INTERNALS__.invoke;
  window.__TAURI_INTERNALS__.invoke = async (cmd, args = {}) => {
    if (cmd === "preview" && args.path.endsWith("tone.mp3")) {
      return { kind: "unsupported", mime: "application/octet-stream", binary: true, size: 262144, reason: "binary" };
    }
    if (cmd === "preview") await new Promise((r) => setTimeout(r, 30));
    return orig(cmd, args);
  };
});

const row = async (name) => {
  const rows = page.locator(".row");
  for (let i = 0; i < (await rows.count()); i++) {
    const c = rows.nth(i);
    if ((await c.locator(".name").innerText()) === name) return c;
  }
  throw new Error("no row " + name);
};
const holderHidden = () =>
  page.locator(".preview .media-holder").evaluate((el) => el.classList.contains("hidden"));
const vidState = () =>
  page.locator(".preview video").evaluate((v) => ({ paused: v.paused, muted: v.muted }));

// Входим в formats, открываем видео и ждём, пока играет.
await (await row("formats")).locator("button.folder-toggle").click();
await page.waitForTimeout(400);
await (await row("clip.mp4")).click();
await page.waitForTimeout(1800);
const st0 = await vidState();
check("видео играет перед сценарием", !st0.paused, JSON.stringify(st0));
check("рамка медиа видна при видео", !(await holderHidden()));

// Стрелкой уходим на нестандартный файл (tone.mp3 → unsupported+binary).
await page.keyboard.press("End");
await page.waitForTimeout(600);
const nameNow = await page.locator(".preview > header .name").innerText();
check("курсор на бинарном файле, статус confirm", nameNow === "tone.mp3" && (await page.locator(".preview .confirm").count()) === 1, nameNow);
check("рамка медиа скрыта в confirm", await holderHidden());
const st1 = await vidState();
check("старое видео остановлено", st1.paused && st1.muted, JSON.stringify(st1));

// Сценарий пользователя: выход из папки при играющем видео, затем
// открытие нестандартного файла в родительской папке.
await page.keyboard.press("Space"); // закрыть превью
await page.waitForTimeout(300);
await page.keyboard.press("Backspace"); // вверх, из formats
await page.waitForTimeout(500);
await (await row("formats")).locator("button.folder-toggle").click();
await page.waitForTimeout(400);
await (await row("clip2.mp4")).click();
await page.waitForTimeout(1800);
const st2 = await vidState();
check("второе видео играет после возврата", !st2.paused, JSON.stringify(st2));
await page.keyboard.press("End");
await page.waitForTimeout(600);
const name2 = await page.locator(".preview > header .name").innerText();
check("возврат на бинарный файл, статус confirm", name2 === "tone.mp3" && (await page.locator(".preview .confirm").count()) === 1, name2);
check("рамка медиа скрыта повторно", await holderHidden());
const st3 = await vidState();
check("второе видео остановлено", st3.paused && st3.muted, JSON.stringify(st3));

check("нет ошибок страницы", errors.length === 0, errors.join("; "));
await browser.close();
server.close();
