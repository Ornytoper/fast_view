// Регрессия: ошибка <video> должна логироваться и ограниченно
// перезагружать источник (cache-busting r=N), затем сдаваться без цикла;
// после перехода на другой ролик старые ретраи не продолжаются.
// Запуск: node tests/ui/media-error-test.mjs (после make-preview.mjs и build).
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

await page.evaluate(() => {
  const original = window.__TAURI_INTERNALS__.invoke;
  window.__logs = [];
  window.__TAURI_INTERNALS__.invoke = async (command, args = {}) => {
    if (command === "debug_log") {
      window.__logs.push(String(args.message));
      return null;
    }
    return original(command, args);
  };
});

const row = async (name) => {
  const rows = page.locator(".row");
  for (let index = 0; index < (await rows.count()); index++) {
    const candidate = rows.nth(index);
    if ((await candidate.locator(".name").innerText()) === name) return candidate;
  }
  throw new Error(`no row ${name}`);
};
const srcAttr = () =>
  page.locator(".preview video").evaluate((video) => video.getAttribute("src") ?? "");
const logs = () => page.evaluate(() => window.__logs ?? []);
async function waitForSrc(pattern, timeout = 1200) {
  return page
    .waitForFunction(
      (source) => {
        const src = document.querySelector(".preview video")?.getAttribute("src") ?? "";
        return new RegExp(source).test(src);
      },
      pattern,
      { timeout },
    )
    .then(() => true)
    .catch(() => false);
}
async function fireError(code = 4) {
  await page.evaluate((code) => {
    const video = document.querySelector(".preview video");
    Object.defineProperty(video, "error", {
      configurable: true,
      value: { code, message: "decode" },
    });
    video.dispatchEvent(new Event("error"));
  }, code);
}

await (await row("formats")).locator("button.folder-toggle").click();
await page.waitForTimeout(400);
await (await row("clip.mp4")).click();
await page.waitForTimeout(1600);
const playing = await page
  .locator(".preview video")
  .evaluate((video) => ({ paused: video.paused, ready: video.readyState }));
check(
  "до ошибки видео играет",
  playing.paused === false && playing.ready >= 2,
  JSON.stringify(playing),
);

await fireError(4);
const r1 = await waitForSrc("[?&]r=1(?:&|$)");
check("ошибка видео перезагружает источник с r=1", r1, await srcAttr());

await fireError(4);
const r2 = await waitForSrc("[?&]r=2(?:&|$)");
check("повторная ошибка перезагружает источник с r=2", r2, await srcAttr());

await fireError(4);
const r3 = await waitForSrc("[?&]r=3(?:&|$)");
check("третья ошибка перезагружает источник с r=3", r3, await srcAttr());

await fireError(4);
await page.waitForTimeout(500);
const srcAfterGiveUp = await srcAttr();
const allLogs = await logs();
check(
  "после третьего ретрая ошибка не зацикливает перезагрузку",
  /[?&]r=3(?:&|$)/.test(srcAfterGiveUp) && !/[?&]r=4(?:&|$)/.test(srcAfterGiveUp),
  srcAfterGiveUp,
);
check(
  "ошибка и отказ логируются в debug_log",
  allLogs.some((line) => line.startsWith("video error code=4 message=decode")),
  JSON.stringify(allLogs.filter((line) => line.includes("video error"))),
);
check(
  "после исчерпания попыток пишется giving up",
  allLogs.some((line) => line.includes("giving up")),
  JSON.stringify(allLogs.filter((line) => line.includes("giving up"))),
);

await (await row("clip2.mp4")).click();
await page.waitForTimeout(1200);
const nextSrc = await srcAttr();
check(
  "переход на другой ролик начинает с чистого источника",
  nextSrc.includes("mock-video2") && !/[?&]r=/.test(nextSrc),
  nextSrc,
);
check("нет ошибок страницы", errors.length === 0, errors.join("; "));

await browser.close();
server.close();
