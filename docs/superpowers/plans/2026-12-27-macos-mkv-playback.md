# macOS MKV Playback Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make fastview recover predictably when an MKV cannot be played on macOS, including when ffmpeg is installed outside the GUI process PATH.

**Architecture:** Resolve ffmpeg and ffprobe through one cached media-tools module. Return a typed unavailable result from video preparation instead of silently giving the webview an unsupported container. Render that result as a dedicated preview state with an "Open in system" action.

**Tech Stack:** Rust/Tauri 2, SvelteKit 5, TypeScript, ffmpeg/ffprobe.

**Spec:** The implementation plan approved in the conversation on 2026-12-27. Constraint from investigation: a native WKWebView on the reporter's Mac played a VP9/Opus MKV, while the control MP4 produced no frames. The fix must therefore cover both resolution differences and a clear failure path, not assume every MKV is unsupported by WebKit.

## Global Constraints

- Files larger than 256 MiB and MP4 sources keep their existing direct-play policy.
- A failed preparation for a non-MP4 source must not be returned as a successful media payload pointing at the original MKV.
- Cancellation must still return `"cancelled"` and must not be shown as a playback failure.
- Do not weaken path whitelist or loopback media-server security.
- Do not claim verification on Linux or Windows without running the real webview there.

## Review Focus

- A stale cache hit or partial proxy must not count as success.
- ffmpeg and ffprobe can be installed in different directories; both must resolve independently or as a pair.
- The unavailable state must preserve "Open in system" and must not leave a stale poster or video visible.
- MP4 without ffmpeg must continue to play directly.
- A missing ffprobe must not prevent ffmpeg transcoding, only the optional duration hint.

---

### Task 1: Resolve media tool paths

**Files:**
- Create: `src-tauri/src/media_tools.rs`
- Modify: `src-tauri/src/lib.rs`
- Modify: `src-tauri/src/video_proxy.rs`
- Modify: `src-tauri/src/protocol.rs`

**Interfaces:**
- Produces: `media_tools::MediaTools { ffmpeg: Option<PathBuf>, ffprobe: Option<PathBuf> }`, `media_tools::discover(&[PathBuf])`, `media_tools::tools() -> &'static MediaTools`.
- `video_proxy::ffmpeg_available() -> bool` stays public for protocol thumbnail code.
- `video_proxy` and protocol use the resolved executable paths for production subprocess calls.

- [ ] Add failing tests for PATH lookup, standard macOS fallbacks, pairs split across directories, and missing tools.
- [ ] Implement the module with cached discovery and platform executable names.
- [ ] Replace production `Command::new("ffmpeg")` / `Command::new("ffprobe")` calls with resolved paths.
- [ ] Run the focused tests, then `cargo test --workspace`.
- [ ] Commit.

### Task 2: Return a typed unavailable video result

**Files:**
- Modify: `src-tauri/src/video_proxy.rs`
- Modify: `src-tauri/src/commands.rs`
- Modify: `src/lib/types.ts`
- Modify: `src/lib/PreviewPane.svelte`
- Modify: `src/lib/i18n.ts`
- Modify: `src/routes/+page.svelte`

**Interfaces:**
- Produces: `ProxyOutcome::Ready(ProxyMedia)` and `ProxyOutcome::Unavailable(ProxyUnavailableReason)`.
- Produces: `PreviewPayload::MediaUnavailable { mime, size, reason }` and a matching Svelte `unavailable` preview state.

- [ ] Add failing Rust tests for MP4 direct play without ffmpeg, missing ffmpeg for MKV, and oversized non-MP4 sources.
- [ ] Implement the typed outcome and `finish_media` mapping; cancellation remains an error.
- [ ] Add the frontend state, localized messages, metric line, and "Open in system" button.
- [ ] Add a UI regression that opens an unavailable video, verifies the message and button, and checks no stale video remains.
- [ ] Run Rust and frontend tests, then commit.

### Task 3: Document the failure modes and verify the branch

**Files:**
- Modify: `README.md`
- Modify: `docs/adr/0001-tauri-2.md` if it still states only the original Linux limitation.
- Test: existing suites plus the new focused tests.

- [ ] Update documentation: ffmpeg is still optional, macOS GUI PATH is supplemented with standard Homebrew locations, and a non-MP4 file that cannot be prepared shows an explanation with "Open in system" instead of a stalled player.
- [ ] Run `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `npm run check`, `npm run build`, and the relevant UI tests.
- [ ] Review the complete diff and report unverified platforms.
- [ ] Commit.
