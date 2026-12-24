// Собирает сайт приложения с подменой Tauri API (мок) в tests/ui/.site.
// Запуск: node tests/ui/make-preview.mjs
import fs from "node:fs";
import path from "node:path";
import url from "node:url";

const here = path.dirname(url.fileURLToPath(import.meta.url));
const repo = path.resolve(here, "..", "..");
const src = path.join(repo, "build");
const out = path.join(here, ".site");
fs.rmSync(out, { recursive: true, force: true });
fs.cpSync(src, out, { recursive: true });
fs.copyFileSync(path.join(here, "fixtures/test_vp8.webm"), path.join(out, "mock-video.webm"));
fs.copyFileSync(path.join(here, "fixtures/test_vp8.webm"), path.join(out, "mock-video2.webm"));
fs.copyFileSync(path.join(here, "fixtures/short.webm"), path.join(out, "short.webm"));
fs.copyFileSync(path.join(repo, "fixtures/images/pixel.jpg"), path.join(out, "mock-poster.jpg"));

// Минимальный валидный PDF для превью.
const pdf = Buffer.from(
  `%PDF-1.4
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj
4 0 obj << /Length 44 >> stream
BT /F1 18 Tf 20 60 Td (mock pdf page) Tj ET
endstream
endobj
5 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> endobj
trailer << /Size 6 /Root 1 0 R >>
startxref
0
%%EOF
`,
  "utf8",
);
fs.writeFileSync(path.join(out, "mock.pdf"), pdf);

const root = path.join(repo, "fixtures");
const dir = (name, hasSubdirs = false) => ({ name, path: `${root}/${name}`, isDir: true, size: 0, modifiedMs: 1732000000000, ext: null, hasSubdirs });
const file = (name, size, ext) => ({ name, path: `${root}/formats/${name}`, isDir: false, size, modifiedMs: 1732000000000 + size, ext, hasSubdirs: false });

const entries = {
  [root]: [dir("edge", true), dir("formats"), dir("images"), dir("text"), dir("unity"),
    { name: "data.json", path: `${root}/data.json`, isDir: false, size: 52, modifiedMs: 1732000000000, ext: "json", hasSubdirs: false }],
  [`${root}/formats`]: [
    file("archive.7z", 480000, "7z"), file("clip.mp4", 1048576, "mp4"), file("clip2.mp4", 2048576, "mp4"),
    file("doc.docx", 5630, "docx"), file("font.ttf", 757000, "ttf"), file("game.rpa", 6101312, "rpa"),
    file("game2.rpa", 4200000, "rpa"), file("page.html", 120, "html"), file("sample.zip", 400, "zip"),
    file("short.webm", 300000, "webm"), file("table.csv", 52, "csv"), file("tone.mp3", 262144, "mp3"),
  ],
  [`${root}/images`]: [
    { name: "gradient.svg", path: `${root}/images/gradient.svg`, isDir: false, size: 520, modifiedMs: 1732000000000, ext: "svg", hasSubdirs: false },
    { name: "art.avif", path: `${root}/images/art.avif`, isDir: false, size: 900000, modifiedMs: 1732000000000, ext: "avif", hasSubdirs: false },
    { name: "secret.zip", path: `${root}/images/secret.zip`, isDir: false, size: 5000, modifiedMs: 1732000000000, ext: "zip", hasSubdirs: false },
    { name: "run.sh", path: `${root}/images/run.sh`, isDir: false, size: 120, modifiedMs: 1732000000000, ext: "sh", hasSubdirs: false },
  ],
  [`${root}/edge`]: [], [`${root}/text`]: [],
  [`${root}/unity`]: [
    {
      name: "Corruption Quest_Data", path: `${root}/unity/Corruption Quest_Data`, isDir: true,
      size: 0, modifiedMs: 1732000000000, ext: null, hasSubdirs: true,
    },
    { name: "data.unity3d", path: `${root}/unity/data.unity3d`, isDir: false, size: 690000000, modifiedMs: 1732000000000, ext: "unity3d", hasSubdirs: false },
    { name: "bundle.unity3d", path: `${root}/unity/bundle.unity3d`, isDir: false, size: 12000000, modifiedMs: 1732000000000, ext: "unity3d", hasSubdirs: false },
  ],
  [`${root}/unity/Corruption Quest_Data`]: [],
};

// Каталоги-предки корня fixtures: чтобы «Назад» мог подниматься по цепочке.
const extraDirs = {};
let walk = root;
for (let i = 0; i < 8; i++) {
  const parent = path.dirname(walk);
  if (parent === walk) break;
  const listing = fs.readdirSync(parent, { withFileTypes: true }).slice(0, 80).map((d) => {
    const full = path.join(parent, d.name);
    let size = 0;
    try { size = d.isDirectory() ? 0 : fs.statSync(full).size; } catch {}
    return {
      name: d.name,
      path: full,
      isDir: d.isDirectory(),
      size,
      modifiedMs: 1732000000000,
      ext: d.isDirectory() ? null : path.extname(d.name).slice(1) || null,
      hasSubdirs: d.isDirectory(),
    };
  });
  extraDirs[parent] = listing;
  walk = parent;
}
Object.assign(entries, extraDirs);

const media = (url, size, loop = false) => ({ kind: "media", url, mime: "video/mp4", size, video: true, loop });
const previews = {
  [`${root}/formats/short.webm`]: media("/short.webm", 300000, false),
  [`${root}/formats/clip.mp4`]: media("/mock-video.webm", 1048576),
  [`${root}/formats/clip2.mp4`]: media("/mock-video2.webm", 2048576, true),
  [`${root}/images/art.avif`]: { kind: "image", url: "/mock-poster.jpg", mime: "image/avif", size: 900000 },
  [`${root}/images/secret.zip`]: { kind: "archive", format: "zip", entries: [{ name: "a.txt", size: 5, isDir: false }], truncated: false, total: 1, mime: "application/zip", size: 5000 },
  [`${root}/formats/table.csv`]: { kind: "table", columns: ["a", "b"], rows: [["1", "2"]], truncated: false, sheet: null, mime: "text/csv", size: 52 },
  [`${root}/formats/archive.7z`]: { kind: "archive", format: "7z", entries: [{ name: "a", size: 1, isDir: false }], truncated: false, total: 1, mime: "application/x-7z-compressed", size: 480000 },
  [`${root}/formats/game.rpa`]: { kind: "archive", format: "RPA-3.0", entries: [{ name: "a.rpy", size: 1, isDir: false }], truncated: false, total: 1, mime: "application/octet-stream", size: 6101312 },
  [`${root}/formats/game2.rpa`]: { kind: "archive", format: "RPA-3.0", entries: [{ name: "b.rpy", size: 1, isDir: false }], truncated: false, total: 1, mime: "application/octet-stream", size: 4200000 },
  [`${root}/formats/sample.zip`]: { kind: "archive", format: "zip", entries: [{ name: "x", size: 1, isDir: false }], truncated: false, total: 1, mime: "application/zip", size: 400 },
  [`${root}/unity/data.unity3d`]: {
    kind: "archive", format: "Unity3D · UnityFS · Unity 6000.6.2f1", mime: "application/x-unity3d", size: 690000000,
    entries: [
      { name: "globalgamemanagers", size: 214548, isDir: false },
      { name: "resources.assets", size: 90377212, isDir: false },
      { name: "resources.assets.resS", size: 2029838256, isDir: false },
    ],
    truncated: true, total: 9,
  },
  [`${root}/formats/page.html`]: { kind: "html", url: "/mock.html", mime: "text/html", size: 120 },
  [`${root}/formats/font.ttf`]: { kind: "font", url: "/mock-video.webm", mime: "font/ttf", size: 757000 },
  [`${root}/formats/doc.docx`]: { kind: "pdf", url: "/mock.pdf", mime: "application/pdf", size: 5630 },
};

// Каталоги-предки корня fixtures: чтобы «Назад» мог подниматься по цепочке.
const stub = `
(() => {
  const root = ${JSON.stringify(root)};
  const dirs = ${JSON.stringify(entries)};
  const previews = ${JSON.stringify(previews)};
  const callbacks = {};
  const listeners = {};
  window.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: "main" }, currentWebview: { label: "main", windowLabel: "main" } },
    transformCallback(cb, once) { const id = Math.floor(Math.random() * 1e9); callbacks[id] = once ? (...a) => { delete callbacks[id]; cb(...a); } : cb; return id; },
    unregisterCallback(id) { delete callbacks[id]; },
    convertFileSrc(p) { return p; },
    async invoke(cmd, args = {}) {
      if (cmd === "bootstrap") return { dir: root, file: null, openPreview: false };
      if (cmd === "list_dir") { const l = dirs[args.path]; if (!l) throw "no dir " + args.path; return l; }
      if (cmd === "preview") {
        await new Promise(r => setTimeout(r, 500));
        const p = previews[args.path];
        if (!p) throw "no preview " + args.path;
        return p.kind === "media" ? { ...p, url: p.url + "?cb=" + Date.now() } : p;
      }
      if (cmd === "video_poster") { await new Promise(r => setTimeout(r, 120)); return args.path.endsWith(".mp4") ? "/mock-poster.jpg" : null; }
      if (cmd === "get_settings") { const s = localStorage.getItem("fvSettings"); return s ? JSON.parse(s) : { sortKey: "name", sortDesc: false, showHidden: false, locale: "", iconSize: 20, lastExtractDir: "", hoverAutoplay: true }; }
      if (cmd === "set_settings") { localStorage.setItem("fvSettings", JSON.stringify(args.settings)); return null; }
      if (cmd === "open_external") {
        // Подтверждение запуска исполняемых файлов показывает бэкенд
        // нативным диалогом — вебвью его не видит; заглушка имитирует
        // согласие пользователя.
        if (args.path.endsWith(".sh")) window.__nativeConfirm = args.path;
        window.__opened = args.path;
        return null;
      }
      if (cmd === "prefetch") return null;
      if (cmd === "hex_preview") return { kind: "hex", lines: "00000000  00\\n", truncated: false, size: 1, bytesRead: 1, mime: "x", binary: true };
      if (cmd === "resolve_path") return { path: args.path, openPreview: true, isDir: false };
      if (cmd === "extract_archive") {
        window.__extractDest = args.dest;
        if (args.path.endsWith("secret.zip")) {
          if (!args.password) throw "archive-password-required";
          if (args.password !== "s3cret") throw "archive-password-wrong";
        }
        window.__emit("extract-progress", { done_bytes: 40, total_bytes: 100, done_files: 1, total_files: 4 });
        await new Promise(r => setTimeout(r, 300));
        window.__emit("extract-progress", { done_bytes: 100, total_bytes: 100, done_files: 4, total_files: 4 });
        return { dest: args.dest || root + "/out", files: 4 };
      }
      if (cmd === "allow_dialog_dir") { window.__allowed = args.path; return args.path; }
      if (cmd === "create_dir") return args.parent + "/" + args.name;
      if (cmd === "rename_path") return args.path.replace(/[^/]+$/, args.newName);
      if (cmd === "trash_paths") { window.__trashed = args.paths; return null; }
      if (cmd === "cut_paths") { window.__cut = args.paths; return null; }
      if (cmd === "copy_paths") { window.__copy = args.paths; return null; }
      if (cmd === "paste_paths") { window.__pasted = args; return args.paths; }
      if (cmd === "network_supported_schemes") return ["smb"];
      if (cmd === "network_discover") return [
        { name: "Demo NAS", scheme: "smb", url: "smb://demo.local/" },
      ];
      if (cmd === "network_list_shares") return [
        { name: "public", url: "smb://demo.local/public" },
      ];
      if (cmd === "network_mount") return { id: "net-1", url: args.url, mountPoint: root, backend: "gvfs" };
      if (cmd === "network_list_mounts") return [];
      if (cmd === "network_unmount") return null;
      if (cmd === "debug_log") return null;
      if (cmd === "plugin:dialog|open") return root + "/chosen";
      if (cmd === "plugin:event|listen") { listeners[args.event] = args.handler; return 1; }
      if (cmd === "plugin:event|unlisten") return null;
      throw new Error("unknown " + cmd);
    },
  };
  window.__emit = (event, payload) => { const h = callbacks[listeners[event]]; if (h) h({ event, id: 1, payload }); };
})();
`;

const indexPath = path.join(out, "index.html");
let html = fs.readFileSync(indexPath, "utf8");
html = html.replace("<head>", `<head>\n<script>${stub}</script>`);
fs.writeFileSync(indexPath, html);
fs.writeFileSync(path.join(out, "mock.html"), "<html><body><h1>fixture</h1></body></html>");
console.log("ready:", out);

