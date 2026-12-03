// UI-проверки ресурсов Unity3D: иконки архивов, пункт меню, двойной клик и
// кнопка в панели превью.
// Запуск: node tests/ui/make-preview.mjs && node tests/ui/unity-test.mjs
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

let failed = 0;
function check(label, ok, extra = "") {
  if (!ok) failed += 1;
  console.log(`${ok ? "OK  " : "FAIL"}  ${label}${extra ? ` — ${extra}` : ""}`);
}

async function row(name) {
  const rows = page.locator(".row");
  for (let i = 0; i < (await rows.count()); i += 1) {
    const candidate = rows.nth(i);
    if ((await candidate.locator(".name").innerText()) === name) return candidate;
  }
  throw new Error(`нет строки ${name}`);
}

async function openFolder(name) {
  await (await row(name)).locator("button.folder-toggle").click();
  await page.waitForTimeout(400);
}

async function iconKind(name) {
  return (await row(name))
    .locator(".icon-archive svg")
    .getAttribute("data-kind")
    .catch(() => null);
}

await page.goto(`http://127.0.0.1:${port}/`, { waitUntil: "networkidle" });
await page.evaluate(() => localStorage.clear());
await page.reload({ waitUntil: "networkidle" });
await page.waitForSelector(".row");

// 1. Иконки архивов: у каждого типа своя форма и цвет
await openFolder("formats");
for (const [name, expected] of Object.entries({
  "sample.zip": "zip",
  "game.rpa": "rpa",
  "archive.7z": "7z",
})) {
  const actual = await iconKind(name);
  check(`иконка архива: ${name}`, actual === expected, `data-kind=${actual}`);
}
const docIcon = await iconKind("doc.docx");
check("у документа нет иконки архива", docIcon === null, `data-kind=${docIcon}`);
await page.screenshot({ path: path.join(here, "archive-icons.png") });

// 2. Двойной клик по .rpa не сломан
await (await row("game.rpa")).dblclick();
await page.waitForTimeout(400);
check(
  "двойной клик по .rpa открывает распаковку архива",
  (await page.locator(".modal h3").innerText()) === "Распаковка архива",
  await page.locator(".modal h3").innerText(),
);
await page.keyboard.press("Escape");
await page.waitForTimeout(200);

// 3. Unity: иконка, меню, диалог, распаковка
await page.keyboard.press("Backspace");
await page.waitForTimeout(500);
await openFolder("unity");

const unityIcon = await iconKind("data.unity3d");
check("у data.unity3d иконка Unity", unityIcon === "unity", `data-kind=${unityIcon}`);
await page.screenshot({ path: path.join(here, "archive-icons-unity.png") });

await (await row("data.unity3d")).click({ button: "right" });
await page.waitForTimeout(250);
const menuItems = await page.locator(".context-menu button").allInnerTexts();
check(
  "правый клик по data.unity3d: есть пункт Unity",
  menuItems.some((item) => item.includes("Распаковать ресурсы Unity3D")),
  menuItems.join(" | "),
);

await page.locator(".context-menu button", { hasText: "Распаковать ресурсы Unity3D" }).click();
await page.waitForTimeout(300);
check(
  "диалог озаглавлен как распаковка Unity",
  (await page.locator(".modal h3").innerText()) === "Распаковка ресурсов Unity3D",
  await page.locator(".modal h3").innerText(),
);
const dialogPath = await page.locator(".modal .field input").inputValue();
check("папка назначения — <Игра>-assets", dialogPath.endsWith("/unity/data-assets"), dialogPath);

await page.locator(".modal .actions button.primary").click();
await page.waitForTimeout(700);
const extractDest = await page.evaluate(() => window.__extractDest ?? "");
const resultText = await page.locator(".modal").innerText();
check(
  "распаковка получила папку назначения",
  extractDest.endsWith("/unity/data-assets"),
  extractDest,
);
check(
  "после распаковки показан результат",
  resultText.includes("Извлечено файлов: 4"),
  resultText.split("\n")[1] ?? "",
);
await page.locator(".modal button", { hasText: "Закрыть" }).click();
await page.waitForTimeout(200);

// 4. Превью бандла (Space): содержимое и кнопка Unity
await (await row("data.unity3d")).click();
await page.keyboard.press("Space");
// Мок отдаёт превью через 500 мс: ждём строку формата, а не имя файла.
await page
  .waitForFunction(
    () => (document.querySelector(".preview")?.textContent ?? "").includes("UnityFS"),
    undefined,
    { timeout: 5000 },
  )
  .catch(() => {});
const paneText = await page.locator(".preview").innerText();
check(
  "превью показывает версию Unity",
  paneText.includes("Unity3D · UnityFS · Unity 6000.6.2f1"),
  paneText.split("\n").slice(0, 3).join(" / "),
);
check("превью показывает элементы бандла", paneText.includes("resources.assets.resS"));
const previewButton = page.locator(".preview .extract-row button");
check(
  "в превью есть кнопка распаковки Unity",
  (await previewButton.count()) === 1 &&
    (await previewButton.innerText()).includes("Распаковать ресурсы Unity3D"),
  (await previewButton.count()) ? await previewButton.innerText() : "нет кнопки",
);

// 5. Двойной клик по data.unity3d открывает диалог (как у .rpa)
await (await row("data.unity3d")).dblclick();
await page.waitForTimeout(400);
await page.screenshot({ path: path.join(here, "unity-dialog.png") });
check(
  "двойной клик по data.unity3d открывает распаковку",
  (await page.locator(".modal h3").count()) === 1 &&
    (await page.locator(".modal h3").innerText()) === "Распаковка ресурсов Unity3D",
  (await page.locator(".modal h3").count())
    ? await page.locator(".modal h3").innerText()
    : "диалога нет",
);
await page.keyboard.press("Escape");
await page.waitForTimeout(200);

// 6. Папка *_Data: пункт меню есть, двойной клик — навигация
await (await row("Corruption Quest_Data")).click({ button: "right" });
await page.waitForTimeout(250);
const dirMenu = await page.locator(".context-menu button").allInnerTexts();
check(
  "правый клик по папке *_Data: есть пункт Unity",
  dirMenu.some((item) => item.includes("Распаковать ресурсы Unity3D")),
  dirMenu.join(" | "),
);
await page.keyboard.press("Escape");
await page.waitForTimeout(200);
await (await row("Corruption Quest_Data")).dblclick();
await page.waitForTimeout(500);
check(
  "двойной клик по папке *_Data — это переход внутрь",
  (await page.locator(".modal").count()) === 0 &&
    (await page.locator(".list-header").innerText()).includes("Corruption Quest_Data"),
  (await page.locator(".list-header").innerText()).replace(/\n/g, " ").slice(0, 90),
);

check("нет ошибок в консоли", errors.length === 0, errors.join(" | "));
await page.screenshot({ path: path.join(here, "unity-unpack.png") });
await browser.close();
server.close();
console.log(failed === 0 ? "все проверки пройдены" : `провалено: ${failed}`);
process.exit(failed === 0 ? 0 : 1);
