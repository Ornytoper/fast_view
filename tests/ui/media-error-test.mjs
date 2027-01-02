// Регрессия: ошибка <video> должна логироваться и ограниченно
// перезагружать источник (cache-busting r=N), затем сдаваться без цикла;
// после перехода на другой ролик старые ретраи не продолжаются.
// Проверяем также ветку macOS (WKWebView пересоздаёт <video> через mediaEpoch).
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
function check(label, ok, extra = "") {
  console.log(`${ok ? "OK  " : "FAIL"}  ${label}${extra ? " — " + extra : ""}`);
  if (!ok) process.exitCode = 1;
}

async function openPage(userAgent) {
  const context = await browser.newContext({
    viewport: { width: 1200, height: 780 },
    ...(userAgent ? { userAgent } : {}),
  });
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(String(error)));
  await page.goto(`http://127.0.0.1:${port}/`, { waitUntil: "networkidle" });
  await page.waitForSelector(".row");
  return { context, page, errors };
}

async function installLogs(page) {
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
}

const row = async (page, name) => {
  const rows = page.locator(".row");
  for (let index = 0; index < (await rows.count()); index++) {
    const candidate = rows.nth(index);
    if ((await candidate.locator(".name").innerText()) === name) return candidate;
  }
  throw new Error(`no row ${name}`);
};
const srcAttr = (page) =>
  page.locator(".preview video").evaluate((video) => video.getAttribute("src") ?? "");
const logs = (page) => page.evaluate(() => window.__logs ?? []);
async function waitForSrc(page, pattern, timeout = 1500) {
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
async function waitForPlaying(page, timeout = 2500) {
  return page
    .waitForFunction(
      () => {
        const video = document.querySelector(".preview video");
        return !!video && !video.paused && video.readyState >= 2 && video.currentTime > 0;
      },
      null,
      { timeout },
    )
    .then(() => true)
    .catch(() => false);
}
// Реальный <video>.load() сбрасывает error; мок повторяет это через
// собственный геттер, чтобы следующий ролик на том же элементе мог играть.
async function fireError(page, code = 4) {
  await page.evaluate((code) => {
    const video = document.querySelector(".preview video");
    if (!Object.getOwnPropertyDescriptor(video, "__mockErrorPatched")) {
      Object.defineProperty(video, "__mockErrorPatched", { value: true });
      Object.defineProperty(video, "error", {
        configurable: true,
        get() {
          return this.__mockError ?? null;
        },
      });
      const originalLoad = video.load.bind(video);
      video.load = function () {
        delete this.__mockError;
        return originalLoad();
      };
    }
    video.__mockError = { code, message: "decode" };
    video.dispatchEvent(new Event("error"));
  }, code);
}

const { context: linuxContext, page, errors } = await openPage();
await page.evaluate(() => localStorage.clear());
await page.reload({ waitUntil: "networkidle" });
await page.waitForSelector(".row");
await installLogs(page);
await (await row(page, "formats")).locator("button.folder-toggle").click();
await page.waitForTimeout(400);
await (await row(page, "clip.mp4")).click();
check("до ошибки видео играет", await waitForPlaying(page));

await fireError(page);
check("ошибка видео перезагружает источник с r=1", await waitForSrc(page, "[?&]r=1(?:&|$)"), await srcAttr(page));
await fireError(page);
check("повторная ошибка перезагружает источник с r=2", await waitForSrc(page, "[?&]r=2(?:&|$)"), await srcAttr(page));
await fireError(page);
check("третья ошибка перезагружает источник с r=3", await waitForSrc(page, "[?&]r=3(?:&|$)"), await srcAttr(page));

await fireError(page);
await page.waitForTimeout(500);
const srcAfterGiveUp = await srcAttr(page);
const allLogs = await logs(page);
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

await (await row(page, "clip2.mp4")).click();
const nextClean = await waitForSrc(page, "mock-video2\\.webm\\?cb=\\d+$");
check("переход на другой ролик начинает с чистого источника", nextClean, await srcAttr(page));
check("новый ролик после перехода реально играет", await waitForPlaying(page), await srcAttr(page));
await fireError(page);
check(
  "ошибка нового ролика ретраится с r=1, а не с r=4",
  await waitForSrc(page, "mock-video2\\.webm\\?cb=\\d+&r=1(?:&|$)"),
  await srcAttr(page),
);
check("нет ошибок страницы (Linux-ветка)", errors.length === 0, errors.join("; "));
await linuxContext.close();

// macOS/WKWebView: reloadSource() пересоздаёт <video> (mediaEpoch++), поэтому
// счётчик попыток должен пережить пересоздание элемента.
const mac = await openPage(
  "Mozilla/5.0 (Macintosh; Intel Mac OS X 14_0) AppleWebKit/605.1.15 (KHTML, like Gecko)",
);
await installLogs(mac.page);
await (await row(mac.page, "formats")).locator("button.folder-toggle").click();
await mac.page.waitForTimeout(400);
await (await row(mac.page, "clip.mp4")).click();
await mac.page.waitForFunction(() => {
  const src = document.querySelector(".preview video")?.getAttribute("src") ?? "";
  return src.includes("mock-video");
});
await mac.page.evaluate(() => {
  window.__videoReloads = 0;
  const frame = document.querySelector(".media-frame");
  const observer = new MutationObserver((mutations) => {
    for (const mutation of mutations) {
      for (const node of mutation.addedNodes) {
        if (node instanceof HTMLElement && node.matches("video")) window.__videoReloads += 1;
      }
    }
  });
  observer.observe(frame, { childList: true, subtree: true });
});
for (let attempt = 1; attempt <= 4; attempt += 1) {
  await mac.page.waitForTimeout(600);
  await fireError(mac.page);
  await mac.page.waitForFunction(
    (count) =>
      (window.__logs ?? []).filter((line) => line.startsWith("video error code=")).length >=
      count,
    attempt,
    { timeout: 2000 },
  );
  await mac.page.waitForTimeout(500);
}
const macLogs = await logs(mac.page);
const macReloads = await mac.page.evaluate(() => window.__videoReloads);
const macErrors = macLogs.filter((line) => line.startsWith("video error code=")).length;
check(
  "macOS-ветка тоже ограничивает retry тремя перезагрузками",
  macReloads === 3 && macErrors === 4,
  `reloads=${macReloads} errors=${macErrors}`,
);
check(
  "macOS-ветка после исчерпания попыток пишет giving up",
  macLogs.some((line) => line.includes("giving up")),
  JSON.stringify(macLogs.filter((line) => line.includes("giving up"))),
);
await mac.page.waitForTimeout(800);
const macErrorsAfterWait = (await logs(mac.page)).filter((line) =>
  line.startsWith("video error code="),
).length;
check(
  "macOS-ветка не перезагружает элемент после giving up",
  macErrorsAfterWait === 4 && (await mac.page.evaluate(() => window.__videoReloads)) === 3,
  `errors=${macErrorsAfterWait}`,
);
check("нет ошибок страницы (macOS-ветка)", mac.errors.length === 0, mac.errors.join("; "));
await mac.context.close();

await browser.close();
server.close();
