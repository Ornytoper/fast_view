import { invoke } from "@tauri-apps/api/core";
import type { Bootstrap, Entry, PreviewPayload } from "./types";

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
