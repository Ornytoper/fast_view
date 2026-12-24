import { invoke } from "@tauri-apps/api/core";
import type {
  Bootstrap,
  DiscoveredService,
  DriveInfo,
  Entry,
  ExtractResult,
  MountHandle,
  MountOptions,
  NetworkCredentials,
  NetworkFavorite,
  NetworkShare,
  OpenRequest,
  PreviewPayload,
  Settings,
} from "./types";

export const bootstrap = () => invoke<Bootstrap>("bootstrap");
export const listDrives = () => invoke<DriveInfo[]>("list_drives");

/// На Windows WebView2 не умеет кастомные схемы в подресурсах (img, iframe,
/// pdf.js): wry перехватывает только http://<scheme>.localhost
/// (см. custom_protocol_workaround в wry). WebKitGTK и WKWebView понимают
/// fastview:// напрямую.
const IS_WINDOWS = /Windows/.test(navigator.userAgent);

/** URL файла через кастомный протокол fastview. */
export function protocolUrl(path: string, query = ""): string {
  const base = IS_WINDOWS ? "http://fastview.localhost/" : "fastview://localhost/";
  return `${base}?p=${encodeURIComponent(path)}${query}`;
}
export const listDir = (path: string) => invoke<Entry[]>("list_dir", { path });
export const preview = (path: string) =>
  invoke<PreviewPayload>("preview", { path });
export const prefetch = (paths: string[]) =>
  invoke<void>("prefetch", { paths });
export const debugLog = (message: string) =>
  invoke<void>("debug_log", { message }).catch(() => {});
export const videoPoster = (path: string) =>
  invoke<string | null>("video_poster", { path });
export const hexPreview = (path: string) =>
  invoke<PreviewPayload>("hex_preview", { path });
export const openExternal = (path: string) =>
  invoke<void>("open_external", { path });
export const getSettings = () => invoke<Settings>("get_settings");
export const setSettings = (settings: Settings) =>
  invoke<void>("set_settings", { settings });
export const resolvePath = (path: string) =>
  invoke<OpenRequest>("resolve_path", { path });
export const extractArchive = (path: string, dest?: string, password?: string) =>
  invoke<ExtractResult>("extract_archive", { path, dest, password });
export const allowDialogDir = (path: string) =>
  invoke<string>("allow_dialog_dir", { path });
export const createDir = (parent: string, name: string) =>
  invoke<string>("create_dir", { parent, name });
export const renamePath = (path: string, newName: string) =>
  invoke<string>("rename_path", { path, newName });
export const trashPaths = (paths: string[]) =>
  invoke<void>("trash_paths", { paths });
/// Жест вырезания бэкенд запоминает сам: папку вырезания он проверит при
/// вставке переноса, даже если пользователь уже перешёл в другую папку.
export const cutPaths = (paths: string[]) =>
  invoke<void>("cut_paths", { paths });
/// Жест копирования бэкенд запоминает сам: папку копирования он проверит
/// при вставке, даже если пользователь уже перешёл в другую папку.
export const copyPaths = (paths: string[]) =>
  invoke<void>("copy_paths", { paths });
export const pastePaths = (paths: string[], destDir: string, cut: boolean) =>
  invoke<string[]>("paste_paths", { paths, destDir, cut });
/// Буфер обмена через бэкенд: клик по нативному меню macOS — не жест
/// webview, поэтому navigator.clipboard из его обработчика ненадёжен.
export const clipboardRead = () => invoke<string>("clipboard_read");
export const clipboardWrite = (text: string) =>
  invoke<void>("clipboard_write", { text });

export const networkSupportedSchemes = () =>
  invoke<string[]>("network_supported_schemes");
export const networkMount = (
  url: string,
  creds: NetworkCredentials = {},
  options: MountOptions = { readOnly: false, insecure: false },
) => invoke<MountHandle>("network_mount", { url, ...creds, options });
export const networkUnmount = (id: string) =>
  invoke<void>("network_unmount", { id });
export const networkListShares = (
  url: string,
  creds: NetworkCredentials = {},
) => invoke<NetworkShare[]>("network_list_shares", { url, ...creds });
export const networkDiscover = () =>
  invoke<DiscoveredService[]>("network_discover");
export const networkListMounts = () => invoke<MountHandle[]>("network_list_mounts");
