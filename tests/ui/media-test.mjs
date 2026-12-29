// UI-проверки приложения в Chromium с подменённым Tauri API.
// Запуск: node tests/ui/media-test.mjs (после tests/ui/make-preview.mjs).
// Браузер: CHROME_PATH (по умолчанию Playwright Chromium).
import http from "node:http";
import fs from "node:fs";
import path from "node:path";
import url from "node:url";
import { chromium } from "playwright-core";

const here = path.dirname(url.fileURLToPath(import.meta.url));
const site = path.join(here, ".site");
const types = {".html":"text/html; charset=utf-8",".js":"text/javascript",".css":"text/css",".png":"image/png",".jpg":"image/jpeg",".svg":"image/svg+xml",".json":"application/json",".ttf":"font/ttf",".webm":"video/webm",".pdf":"application/pdf"};
const server = http.createServer((req, res) => {
  let file = path.join(site, decodeURIComponent(req.url.split("?")[0]));
  if (!file.startsWith(site)) { res.writeHead(403).end(); return; }
  if (!fs.existsSync(file) || fs.statSync(file).isDirectory()) file = path.join(site, "index.html");
  res.writeHead(200, { "content-type": types[path.extname(file)] ?? "application/octet-stream" });
  fs.createReadStream(file).pipe(res);
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const port = server.address().port;

const repo = path.resolve(here, "..", "..");
const root = path.join(repo, "fixtures");
// Браузер: CHROME_PATH (по умолчанию — Chromium из кэша playwright-core;
// на другой машине укажите CHROME_PATH).
const chromePath =
  process.env.CHROME_PATH ??
  (chromium.executablePath() ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome");
const browser = await chromium.launch({ executablePath: chromePath, headless: true });
const page = await browser.newPage({ viewport: { width: 1200, height: 780 } });
const errors = [];
page.on("pageerror", (e) => errors.push(String(e)));
function check(label, ok, extra = "") {
  console.log(`${ok ? "OK  " : "FAIL"}  ${label}${extra ? " — " + extra : ""}`);
  if (!ok) process.exitCode = 1;
}

async function row(name) {
  const rows = page.locator(".row");
  for (let i = 0; i < (await rows.count()); i++) {
    const c = rows.nth(i);
    if ((await c.locator(".name").innerText()) === name) return c;
  }
  throw new Error("no row " + name);
}
const pane = () => page.locator(".preview").isVisible();
const title = () => page.locator(".preview > header .name").innerText();
const vid = () => page.locator(".preview video");
const state = () => vid().evaluate((v) => ({ t: v.currentTime, paused: v.paused, ready: v.readyState, muted: v.muted, src: (v.currentSrc || "").split("/").pop() }));
async function hoverVideo(name, wait = 1300) { await (await row(name)).hover(); await page.waitForTimeout(wait); }
async function away() { await page.mouse.move(300, 770); await page.waitForTimeout(500); }
const backBtn = () => page.locator(".nav-btn").first();

await page.goto(`http://127.0.0.1:${port}/`, { waitUntil: "networkidle" });
await page.evaluate(() => localStorage.clear());
await page.reload({ waitUntil: "networkidle" });
await page.waitForSelector(".row");
const headerBox = () => page.locator(".list-header").boundingBox();
const headerBefore = await headerBox();

// возврат вверх ставит курсор на покинутую папку
await (await row("images")).locator("button.folder-toggle").click();
await page.waitForTimeout(400);
await page.keyboard.press("Backspace");
await page.waitForTimeout(500);
const backName = await page.locator(".row.selected .name").innerText();
check("возврат вверх ставит курсор на покинутую папку", backName === "images", backName);

await (await row("formats")).locator("button.folder-toggle").click();
await page.waitForTimeout(400);

// клик + стрелка не должны оставлять вторую рамку фокуса
await (await row("doc.docx")).click();
await page.keyboard.press("ArrowDown");
const focusedTag = await page.evaluate(() => document.activeElement?.tagName ?? "none");
const cursorRows = await page.locator(".row.cursor").count();
check(
  "фокус не остаётся на строке после стрелок",
  focusedTag === "BODY" && cursorRows === 1,
  `active=${focusedTag}, cursor=${cursorRows}`,
);
await page.keyboard.press("ArrowUp");
await page.waitForTimeout(600);

// последняя папка запоминается в настройках
const saved = await page.evaluate(() => {
  try {
    return JSON.parse(localStorage.getItem("fvSettings") ?? "{}");
  } catch {
    return {};
  }
});
check(
  "последняя папка сохраняется",
  (saved.lastDir ?? "").endsWith("/formats"),
  saved.lastDir,
);

// наведение больше не открывает превью
await (await row("clip.mp4")).hover();
await page.waitForTimeout(900);
check("наведение не открывает панель", !(await pane()));

// Пассивно записываем все присвоения video.loop, чтобы поймать стартовый
// loop=true, не блокируя тайминг проверок (waitForFunction сдвигал проверку
// постера за окно, где подложка ещё видна).
await page.evaluate(() => {
  window.__loopTrace = [];
  window.__srcLoopTrace = [];
  const proto = HTMLMediaElement.prototype;
  const desc = Object.getOwnPropertyDescriptor(proto, "loop");
  Object.defineProperty(proto, "loop", {
    get() {
      return desc.get.call(this);
    },
    set(value) {
      window.__loopTrace.push(value);
      desc.set.call(this, value);
    },
  });
  const srcDesc = Object.getOwnPropertyDescriptor(proto, "src");
  Object.defineProperty(proto, "src", {
    configurable: true,
    get() {
      return srcDesc.get.call(this);
    },
    set(value) {
      window.__srcLoopTrace.push({ src: String(value), loop: this.loop });
      srcDesc.set.call(this, value);
    },
  });
});

// клик по видео открывает панель и запускает его
await (await row("clip.mp4")).click();
await page.waitForTimeout(420);
const posterNow = await page.locator(".preview .media-poster").count();
const spinnerNow = await page.locator(".preview .media-loading").count();
const posterImg = await page
  .locator(".preview .media-poster")
  .evaluate((img) => ({ w: img.naturalWidth, h: img.naturalHeight, fit: getComputedStyle(img).objectFit }))
  .catch(() => ({ w: 0, h: 0, fit: "?" }));
check(
  "клик: постер-подложка при старте",
  posterNow === 1 && posterImg.w > 0 && posterImg.fit === "cover",
  `poster=${posterNow} spinner=${spinnerNow} img=${posterImg.w}x${posterImg.h}/${posterImg.fit}`,
);
await page.waitForTimeout(1600);
const headerAfter = await headerBox();
// На Linux/WebKitGTK первое присвоение loop обязано быть true (старт в
// обход сломанного on-disk buffering), иначе видео уходит в паузу
// буферизации на старте; настоящая политика применяется после старта.
const userAgent = await page.evaluate(() => navigator.userAgent);
const macAutoplay = /Macintosh/.test(userAgent);
if (/Linux/.test(userAgent) && !macAutoplay) {
  const loopTrace = await page.evaluate(() => window.__loopTrace || []);
  check(
    "на Linux плеер стартует с loop=true",
    loopTrace.length > 0 && loopTrace[0] === true,
    JSON.stringify(loopTrace.slice(0, 6)),
  );
}
check(
  "тулбар не сдвигается при открытии панели",
  Math.abs(headerBefore.x - headerAfter.x) < 0.5 &&
    Math.abs(headerBefore.width - headerAfter.width) < 0.5,
  `до ${headerBefore.x}/${headerBefore.width}, после ${headerAfter.x}/${headerAfter.width}`,
);
await page.screenshot({ path: path.join(here, "layout-preview.png") });
let s = await state();
// На macOS (и в Chrome на Mac) автоплей запускается со звуком —
// см. fix "play videos with sound on macOS and Windows".
check(
  "клик: первое видео играет",
  s.t > 0.1 && s.ready >= 2 && s.muted === !macAutoplay,
  JSON.stringify(s),
);

// клик по другому видео переключает и запускает
await (await row("clip2.mp4")).click();
await page.waitForTimeout(1500);
s = await state();
check(
  "клик по второму видео: играет",
  (await title()) === "clip2.mp4" && s.t > 0.1 && s.src.includes("mock-video2"),
  JSON.stringify(s),
);

// стрелки при открытой панели переключают и запускают
await page.keyboard.press("ArrowUp");
await page.waitForTimeout(1500);
s = await state();
check("стрелка ↑ — первое играет", (await title()) === "clip.mp4" && s.t > 0.1, JSON.stringify(s));
await page.keyboard.press("ArrowDown");
await page.waitForTimeout(1500);
s = await state();
check("стрелка ↓ — второе играет", (await title()) === "clip2.mp4" && s.t > 0.1, JSON.stringify(s));

// быстрое переключение кликами
for (const name of ["clip.mp4", "clip2.mp4", "clip.mp4"]) {
  await (await row(name)).click();
  await page.waitForTimeout(300);
}
await (await row("clip2.mp4")).click();
await page.waitForTimeout(2500);
s = await state();
check(
  "после быстрых кликов финальное играет",
  s.t > 0.1 && s.src.includes("mock-video2"),
  JSON.stringify(s),
);

// Space закрывает панель; повторный Space открывает текущий файл и играет
await page.keyboard.press("Space");
await page.waitForTimeout(400);
check("Space закрывает панель", !(await pane()));
await page.keyboard.press("Space");
await page.waitForTimeout(500);
check("Space открывает панель", await pane());
await page.waitForTimeout(1400);
check("после Space видео играет", (await state()).t > 0.1, JSON.stringify(await state()));

// автоплей выключен: стрелки не переключают видео, клик запускает
await page.locator(".toggle", { hasText: /Автоплей|Autoplay/ }).click();
await page.waitForTimeout(400);
const beforeToggle = await title();
await page.keyboard.press("ArrowUp");
await page.waitForTimeout(1200);
check(
  "без автоплея стрелки не переключают видео",
  (await title()) === beforeToggle,
  `${beforeToggle} -> ${await title()}`,
);
await (await row("clip2.mp4")).click();
await page.waitForTimeout(1600);
check(
  "без автоплея клик запускает видео",
  (await title()) === "clip2.mp4" && (await state()).t > 0.1,
  `${await title()} ${JSON.stringify(await state())}`,
);
await page.locator(".toggle", { hasText: /Автоплей|Autoplay/ }).click();
await page.waitForTimeout(300);

// одиночный диалог удаления: имя в заголовке, без «будет перемещён»
await (await row("table.csv")).click();
await page.keyboard.press("Delete");
await page.waitForTimeout(250);
let delTitle = await page.locator(".modal h3").innerText();
let delBody = await page.locator(".modal p").first().innerText();
check(
  "диалог удаления без ошибки согласования",
  delTitle.includes("table.csv") && !delTitle.includes("—") && delBody.length > 0,
  `${delTitle} | ${delBody}`,
);
await page.keyboard.press("Escape");
await page.waitForTimeout(200);

// мультивыбор: Shift — диапазон, Ctrl (Cmd на macOS) — добавить, Ctrl+A — всё
const modKey = process.platform === "darwin" ? "Meta" : "Control";
await (await row("doc.docx")).click();
await (await row("sample.zip")).click({ modifiers: ["Shift"] });
let selectedRows = await page.locator(".row.selected").count();
check("Shift+клик выбирает диапазон", selectedRows === 6, `выбрано ${selectedRows}`);
check(
  "статус показывает число выбранных",
  (await page.locator(".statusbar").innerText()).includes("Выбрано: 6"),
);

await (await row("tone.mp3")).click({ modifiers: [modKey] });
selectedRows = await page.locator(".row.selected").count();
check("Ctrl+клик добавляет строку", selectedRows === 7, `выбрано ${selectedRows}`);

await (await row("tone.mp3")).click({ modifiers: [modKey] });
selectedRows = await page.locator(".row.selected").count();
check("Ctrl+клик убирает строку", selectedRows === 6, `выбрано ${selectedRows}`);

await (await row("font.ttf")).click();
await page.keyboard.press("Shift+ArrowDown");
await page.keyboard.press("Shift+ArrowDown");
selectedRows = await page.locator(".row.selected").count();
check("Shift+стрелки расширяют выбор", selectedRows === 3, `выбрано ${selectedRows}`);

await page.keyboard.press("Escape");
selectedRows = await page.locator(".row.selected").count();
check("Escape сбрасывает групповой выбор", selectedRows === 1, `выбрано ${selectedRows}`);

await page.keyboard.press("Control+a");
selectedRows = await page.locator(".row.selected").count();
check("Ctrl+A выбирает всё", selectedRows === 12, `выбрано ${selectedRows}`);

await page.keyboard.press("Control+c");
await page.waitForTimeout(250);
const copyNotice = await page.locator(".notice").innerText();
check("копируется вся группа", copyNotice.includes("12"), copyNotice);

await page.keyboard.press("Control+v");
await page.waitForTimeout(400);
const pasteNotice = await page.locator(".notice").innerText();
check("вставляется вся группа", pasteNotice.includes("12"), pasteNotice);

await page.keyboard.press("Delete");
await page.waitForTimeout(250);
delTitle = await page.locator(".modal h3").innerText();
delBody = await page.locator(".modal p").first().innerText();
check(
  "диалог удаления для группы",
  delTitle.includes("выбранное") && delBody.includes("12"),
  `${delTitle} | ${delBody}`,
);
await page.locator(".modal button.danger").click();
await page.waitForTimeout(500);
const trashed = await page.evaluate(() => window.__trashed ?? []);
check("в корзину ушли все выбранные", trashed.length === 12, `путей: ${trashed.length}`);

// вырезание доходит до бэкенда: жест фиксируется, перенос из другой папки
// (вырезать здесь — вставить в подпапке) разрешён
await (await row("tone.mp3")).click();
await page.keyboard.press("Control+x");
await page.waitForTimeout(250);
const cutPaths = await page.evaluate(() => window.__cut ?? []);
check(
  "Ctrl+X фиксирует вырезание в бэкенде",
  cutPaths.length === 1 && cutPaths[0].includes("tone.mp3"),
  JSON.stringify(cutPaths),
);

// клип длиннее 1,5 с не зацикливается и доигрывает до конца
await (await row("short.webm")).click();
await page.waitForTimeout(3600);
const shortEnd = await vid().evaluate((v) => ({ loop: v.loop, ended: v.ended }));
check(
  "клип длиннее 1,5 с не зацикливается",
  shortEnd.loop === false && shortEnd.ended === true,
  JSON.stringify(shortEnd),
);

// явный loop=true от бэкенда всё равно зацикливает
await (await row("clip2.mp4")).click();
await page.waitForTimeout(2200);
s = await state();
const isLoop = await vid().evaluate((v) => v.loop);
check(
  "клип с loop=true зациклен и играет",
  isLoop === true && !s.paused && s.t > 0.05,
  `loop=${isLoop} ${JSON.stringify(s)}`,
);

// На Linux/WebKitGTK loop=true обязан стоять ДО присвоения src и load():
// иначе при переключении с не-зацикленного ролика (loop уже false) WebKit
// создаёт пайплайн со сломанным on-disk buffering и ролик зависает на
// readyState=2 / currentTime≈0 (gstreamer #3129).
if (/Linux/.test(userAgent) && !macAutoplay) {
  const srcLoop = await page.evaluate(
    () => (window.__srcLoopTrace || []).at(-1) ?? null,
  );
  check(
    "на Linux loop=true выставлен до src/load",
    srcLoop?.loop === true && srcLoop.src.includes("mock-video2"),
    JSON.stringify(srcLoop),
  );
}

// Буферизация на старте (WebKit держит пайплайн «на паузе буферизации»,
// не ставя паузу самому элементу) не должна выглядеть как зависание:
// currentTime не двигается с самого начала, и плеер не перезагружает src
// (перезагрузка дописывает `&r=N` к адресу). Регрессия: «3 перезапуска
// при открытии webm».
await (await row("clip.mp4")).click();
await vid().evaluate((v) =>
  Object.defineProperty(v, "currentTime", { configurable: true, get: () => 0 }),
);
await page.waitForTimeout(3000);
const frozenResult = await vid().evaluate((v) => {
  const src = v.currentSrc || "";
  const paused = v.paused;
  delete v.currentTime;
  return { src, paused };
});
check(
  "замороженный с самого начала currentTime не перезагружает src",
  frozenResult.paused === false && !/[?&]r=/.test(frozenResult.src),
  `${frozenResult.paused ? "paused" : "playing"}: ${frozenResult.src}`,
);

// Пауза буферизации WebKit больше не лечится паузой→пуском (шторм на
// границах цикла) — старт защищён стартовым loop=true до первого play().

// WebKitGTK иногда не отдаёт ended (его спуриос-EOS guard затирает EOS,
// когда позиция чуть меньше длительности): время упирается в конец и
// стоит. Не-зацикленный ролик должен получить паузу на последнем кадре,
// а не перезагрузку с начала.
const nearEndFreeze = await vid().evaluate((v) => {
  const target = Math.max(0, v.duration - 0.1);
  Object.defineProperty(v, "currentTime", { configurable: true, get: () => target });
  return { duration: v.duration, src: v.currentSrc || "" };
});
await page.waitForTimeout(2200);
const nearEndResult = await vid().evaluate((v) => {
  const src = v.currentSrc || "";
  const paused = v.paused;
  delete v.currentTime;
  return { src, paused };
});
check(
  "замороженный у конца ставит паузу без перезагрузки",
  Number.isFinite(nearEndFreeze.duration) &&
    nearEndResult.paused === true &&
    nearEndResult.src === nearEndFreeze.src,
  `d=${nearEndFreeze.duration} ${nearEndResult.paused ? "paused" : "playing"}: ${nearEndFreeze.src} -> ${nearEndResult.src}`,
);

// Затяжной столл стартового пайплайна (WebKitGTK: readyState=2,
// currentTime=0, paused=false несколько секунд) нельзя считать обычной
// буферизацией: плеер должен сам перезагрузить источник с `?r=N`,
// иначе файл остаётся мёртвым до ручного переключения.
await (await row("clip2.mp4")).click();
await vid().evaluate((v) => {
  Object.defineProperty(v, "currentTime", { configurable: true, get: () => 0 });
  Object.defineProperty(v, "readyState", { configurable: true, get: () => 2 });
});
await page.waitForTimeout(5200);
const stalledStart = await vid().evaluate((v) => {
  const src = v.currentSrc || "";
  const paused = v.paused;
  delete v.currentTime;
  delete v.readyState;
  return { src, paused };
});
check(
  "зависший на старте пайплайн перезагружается через ?r=",
  stalledStart.paused === false && /[?&]r=\d+/.test(stalledStart.src),
  `${stalledStart.paused ? "paused" : "playing"}: ${stalledStart.src}`,
);

// прогресс распаковки архива
await (await row("game.rpa")).click();
await (await row("game.rpa")).click({ button: "right" });
await page.waitForTimeout(250);
await page.locator(".context-menu button", { hasText: "Распаковать" }).click();
await page.waitForTimeout(250);
await page.locator(".modal .actions button.primary").click();
await page.waitForTimeout(120);
const barWidth = await page.locator(".modal .progress-fill").evaluate((el) => el.style.width);
const barLabel = await page.locator(".modal .progress-label").innerText();
check("прогресс распаковки виден", barWidth === "40%", `ширина=${barWidth}, текст=${barLabel}`);
check("прогресс показывает файлы", barLabel.includes("1 из 4"), barLabel);
await page.waitForTimeout(700);
const resultText = await page.locator(".modal").innerText();
check("после распаковки показан результат", resultText.includes("Извлечено файлов: 4"), resultText.split("\n").slice(0, 3).join(" / "));
await page.locator(".modal button", { hasText: "Закрыть" }).click();
await page.waitForTimeout(200);

// поиск с дебаунсом: список и превью следуют за запросом
await (await row("doc.docx")).click();
await page.waitForTimeout(400);
await page.keyboard.press("/");
await page.keyboard.type("sample");
await page.waitForTimeout(400);
const searchNames = await page.locator(".row .name").allInnerTexts();
check(
  "поиск фильтрует список после дебаунса",
  searchNames.length === 1 && searchNames[0] === "sample.zip",
  searchNames.join(","),
);
check("превью следует за поиском", (await title()) === "sample.zip", await title());
await page.keyboard.press("Escape");
await page.waitForTimeout(400);

// AVIF: пока идёт перекодирование — спиннер «Декодирование…»
await page.keyboard.press("Backspace");
await page.waitForTimeout(500);
await (await row("images")).locator("button.folder-toggle").click();
await page.waitForTimeout(400);
await (await row("art.avif")).click();
await page.keyboard.press("Space");
await page.waitForTimeout(260);
const decodeText = await page.locator(".decode-wait").innerText().catch(() => "");
check(
  "AVIF показывает индикатор декодирования",
  (await page.locator(".decode-wait .spinner").count()) === 1,
  decodeText.replace(/\n/g, " / "),
);
await page.waitForTimeout(800);
check(
  "AVIF после декодирования показывает картинку",
  (await page.locator(".preview img").count()) >= 1,
);

// зашифрованный zip: диалог пароля и повторная распаковка
await (await row("secret.zip")).click();
await page.waitForTimeout(800);
await page.locator(".preview .extract-row button").click();
await page.waitForTimeout(300);
await page.locator(".modal .actions button.primary").click();
await page.waitForTimeout(400);
const pwdInput = page.locator('.modal input[type="password"]');
check("зашифрованный архив просит пароль", (await pwdInput.count()) === 1);

await pwdInput.fill("wrong");
await page.locator(".modal .actions button.primary").click();
await page.waitForTimeout(400);
check(
  "неверный пароль показывает ошибку",
  (await page.locator(".modal").innerText()).includes("Неверный пароль"),
);

await pwdInput.fill("s3cret");
await page.locator(".modal .actions button.primary").click();
await page.waitForTimeout(900);
check(
  "с паролем архив распакован",
  (await page.locator(".modal").innerText()).includes("Извлечено файлов"),
);
// результат распаковки закрывается сам: клик «Закрыть» не требуется
await page.waitForFunction(
  () => document.querySelector(".modal") === null,
  undefined,
  { timeout: 4000 },
);

// исполняемый файл: подтверждение запуска показывает бэкенд нативным
// диалогом, вебвью диалога не создаёт
await (await row("run.sh")).click();
await page.keyboard.press("Enter");
await page.waitForTimeout(400);
check(
  "открытие исполняемого файла не создаёт диалог вебвью",
  (await page.locator(".modal").count()) === 0,
);
const opened = await page.evaluate(() => window.__opened ?? "");
const nativeConfirm = await page.evaluate(() => window.__nativeConfirm ?? "");
check(
  "исполняемый файл открыт после подтверждения",
  opened.endsWith("run.sh") && nativeConfirm.endsWith("run.sh"),
  opened,
);


// «Назад» идёт по истории, а дойдя до её начала — поднимается выше
// (пока есть родитель), и на корне («/», диск) отключается.
await backBtn().click();
await page.waitForTimeout(500);
const prevNames = await page.locator(".row .name").allInnerTexts();
check(
  "первый «Назад» возвращает в предыдущую папку",
  prevNames.includes("fixtures") || prevNames.includes("images"),
  prevNames.slice(0, 4).join(","),
);

let backDisabled = false;
for (let i = 0; i < 12; i++) {
  backDisabled = await backBtn().isDisabled();
  if (backDisabled) break;
  await backBtn().click();
  await page.waitForTimeout(350);
}
check("на корне «Назад» отключается", backDisabled);
check(
  "после подъёма список корня",
  (await page.locator(".row .name").allInnerTexts()).includes("home"),
);

// вернуться в formats (как открытие из файлового менеджера)
await page.evaluate((target) => {
  window.__emit("open-request", { path: `${target}`, openPreview: false, isDir: true });
}, root + "/formats");
await page.waitForTimeout(600);

// сеть: «Доступно в текущей сети» в диалоге подключения
await page.locator("button.connect").click();
await page.waitForTimeout(350);
const networkNames = await page.locator(".network-list .share-name").allInnerTexts();
check(
  "диалог показывает «Доступно в текущей сети»",
  networkNames.includes("Demo NAS"),
  networkNames.join(","),
);
await page.locator(".network-list .share-row").first().click();
await page.waitForTimeout(350);
const shareNames = await page.locator(".modal .shares-list .share-name").allInnerTexts();
check(
  "клик по компьютеру показывает его шары",
  shareNames.includes("public"),
  shareNames.join(","),
);
await page.keyboard.press("Escape");
await page.waitForTimeout(200);

// PgUp/PgDn при закрытом превью двигают курсор по списку
const cursorIndex = () =>
  page.evaluate(() =>
    [...document.querySelectorAll(".row")].findIndex((row) =>
      row.classList.contains("cursor"),
    ),
  );
const pageRows = await page.locator(".row").count();
const pageStep = await page.evaluate(() => {
  const list = document.querySelector(".file-list");
  const row = document.querySelector(".row");
  return Math.max(
    1,
    Math.floor(list.clientHeight / row.getBoundingClientRect().height) - 1,
  );
});
const pageBefore = await cursorIndex();
await page.keyboard.press("PageDown");
await page.waitForTimeout(250);
const pageDownIndex = await cursorIndex();
check(
  "PgDown двигает курсор по списку",
  pageDownIndex === Math.min(pageRows - 1, pageBefore + pageStep),
  `${pageBefore} -> ${pageDownIndex} (шаг ${pageStep})`,
);
await page.keyboard.press("PageUp");
await page.waitForTimeout(250);
const pageUpIndex = await cursorIndex();
check(
  "PgUp возвращает курсор",
  pageUpIndex === Math.max(0, pageDownIndex - pageStep),
  `${pageDownIndex} -> ${pageUpIndex}`,
);

// копирование из другой папки: Ctrl+C фиксируется в бэкенде, а вставка
// после перехода в другую папку передаёт исходный путь и новую папку
await (await row("tone.mp3")).click();
await page.keyboard.press("Control+c");
await page.waitForTimeout(250);
const copiedPaths = await page.evaluate(() => window.__copy ?? []);
check(
  "Ctrl+C фиксирует копирование в бэкенде",
  copiedPaths.length === 1 && copiedPaths[0].includes("tone.mp3"),
  JSON.stringify(copiedPaths),
);
await page.keyboard.press("Backspace");
await page.waitForTimeout(500);
await (await row("images")).locator("button.folder-toggle").click();
await page.waitForTimeout(500);
await page.keyboard.press("Control+v");
await page.waitForTimeout(400);
const pastedCopy = await page.evaluate(() => window.__pasted ?? null);
check(
  "скопированный файл вставляется после перехода в другую папку",
  pastedCopy !== null &&
    pastedCopy.cut === false &&
    pastedCopy.paths.length === 1 &&
    pastedCopy.paths[0].includes("tone.mp3") &&
    pastedCopy.destDir.includes("images"),
  JSON.stringify(pastedCopy),
);
check(
  "после вставки показано уведомление",
  (await page.locator(".notice").innerText()).includes("1"),
  await page.locator(".notice").innerText(),
);

console.log("page errors:", errors.length ? errors : "none");
await browser.close();
server.close();
