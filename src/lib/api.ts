import { invoke } from "@tauri-apps/api/core";
import type { Entry, PreviewPayload } from "./types";

export const initialDir = () => invoke<string>("initial_dir");
export const listDir = (path: string) => invoke<Entry[]>("list_dir", { path });
export const preview = (path: string) =>
  invoke<PreviewPayload>("preview", { path });
export const openExternal = (path: string) =>
  invoke<void>("open_external", { path });
