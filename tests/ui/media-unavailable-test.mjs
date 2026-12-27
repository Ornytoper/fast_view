// Регрессия: если видео нельзя подготовить для встроенного плеера,
// пользователь видит объяснение и «Открыть в системе», а старый ролик
// и его подложка не остаются на экране.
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

const chromePath = process.env.CHROME_PATH ?? chromium.executablePath();
const browser = await chromium.launch({ executablePath: chromePath, headless: true });
const page = await browser.newPage({ viewport: { width: 1200, height: 780 } });
const errors = [];
page.on("pageerror", (error) => errors.push(String(error)));
function check(label, ok, extra = "") {
  console.log(`${ok ? "OK  " : "FAIL"}  ${label}${extra ? " — " + extra : ""}`);
  if (!ok) process.exitCode = 1;
}

await page.goto(`http://127.0.0.1:${port}/`, { waitUntil: "networkidle" });
await page.evaluate(() => localStorage.clear());
await page.reload({ waitUntil: "networkidle" });
await page.waitForSelector(".row");

const row = async (name) => {
  const rows = page.locator(".row");
  for (let index = 0; index < (await rows.count()); index++) {
    const candidate = rows.nth(index);
    if ((await candidate.locator(".name").innerText()) === name) return candidate;
  }
  throw new Error(`no row ${name}`);
};

await (await row("formats")).locator("button.folder-toggle").click();
await page.waitForTimeout(400);
await (await row("clip.mp4")).click();
await page.waitForTimeout(1600);
const before = await page
  .locator(".preview video")
  .evaluate((video) => ({ t: video.currentTime, paused: video.paused }));
check("до ошибки видео играет", before.t > 0.1 && !before.paused, JSON.stringify(before));

await page.evaluate(() => {
  const original = window.__TAURI_INTERNALS__.invoke;
  window.__TAURI_INTERNALS__.invoke = async (command, args = {}) => {
    if (command === "preview" && args.path.endsWith("short.webm")) {
      return {
        kind: "mediaUnavailable",
        mime: "video/x-matroska",
        size: 300000,
        reason: "ffmpeg_missing",
      };
    }
    return original(command, args);
  };
});

await (await row("short.webm")).click();
await page.waitForSelector(".preview .unavailable");
await page.waitForTimeout(650);
const title = await page.locator(".preview > header .name").innerText();
const message = await page.locator(".preview .unavailable").innerText();
const holderHidden = await page
  .locator(".preview .media-holder")
  .evaluate((element) => element.classList.contains("hidden"));
const stale = await page
  .locator(".preview video")
  .evaluate((video) => ({ paused: video.paused, muted: video.muted }));
const posterCount = await page.locator(".preview .media-poster").count();
check(
  "недоступный MKV показывает объяснение и кнопку",
  title === "short.webm" &&
    message.includes("ffmpeg") &&
    message.includes(
      (await page.evaluate(() => navigator.language)).toLowerCase().startsWith("ru")
        ? "Открыть в системе"
        : "Open externally",
    ),
  `${title} · ${message}`,
);
check(
  "старый ролик и подложка скрыты в состоянии недоступности",
  holderHidden && stale.paused && stale.muted && posterCount === 0,
  `hidden=${holderHidden} video=${JSON.stringify(stale)} posters=${posterCount}`,
);

await page.locator(".preview .unavailable button").click();
await page.waitForTimeout(400);
const opened = await page.evaluate(() => window.__opened ?? null);
const paneVisible = await page.locator(".preview").isVisible();
check(
  "кнопка открывает файл системным приложением и закрывает превью",
  typeof opened === "string" && opened.endsWith("short.webm") && !paneVisible,
  `opened=${opened} pane=${paneVisible}`,
);
check("нет ошибок страницы", errors.length === 0, errors.join("; "));

await browser.close();
server.close();
