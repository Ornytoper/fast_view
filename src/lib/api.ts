import { invoke } from "@tauri-apps/api/core";
import type {
  Bootstrap,
  Entry,
  ExtractResult,
  OpenRequest,
  PreviewPayload,
  Settings,
} from "./types";

export const bootstrap = () => invoke<Bootstrap>("bootstrap");
export const listDir = (path: string) => invoke<Entry[]>("list_dir", { path });
export const preview = (path: string) =>
  invoke<PreviewPayload>("preview", { path });
export const prefetch = (paths: string[]) =>
  invoke<void>("prefetch", { paths });
export const hexPreview = (path: string) =>
  invoke<PreviewPayload>("hex_preview", { path });
export const openExternal = (path: string) =>
  invoke<void>("open_external", { path });
export const getSettings = () => invoke<Settings>("get_settings");
export const setSettings = (settings: Settings) =>
  invoke<void>("set_settings", { settings });
export const resolvePath = (path: string) =>
  invoke<OpenRequest>("resolve_path", { path });
export const extractArchive = (path: string) =>
  invoke<ExtractResult>("extract_archive", { path });
