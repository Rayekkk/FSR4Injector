// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// Copyright (c) 2026 Rayek

// The backend's methods, typed, and Steam's launch options. Every call goes through settle(): it never rejects, a
// dead backend is { ok: false, error } like any refusal (DeckyKit D2).
import { callable } from "@decky/api";
import { UpdateChannel, UpdateCheck, UpdateDownload } from "@rayek/deckykit/frontend/about";
import { Result, settle } from "@rayek/deckykit/frontend/result";

export interface Game {
  appid: number;
  name: string;
  target_dir: string;
  anticheat: boolean;
  ffx_by_amd?: boolean; // false: its FidelityFX DLL names another signer, which AMD's library refuses
  enabled: boolean;
  verdict: "ok" | "changed" | "unused" | "failed" | "unknown";
  reason: string;
  managed_options?: boolean; // the plugin set this game's launch options
  watermark?: boolean; // the plugin put AMD's watermark in them and it is still there
  missing?: boolean; // on, but the last scan did not find it; its name is "App <appid>"
}

interface Gpu {
  device: number;
  family: number;
  rev: number;
  arch: string;
  model: string | null;
  model_name: string;
  verified: boolean;
}

export interface Download { state: "idle" | "running" | "done" | "error"; done: number; total: number; error: string }

export interface State {
  version: string;
  home: string;
  dll_ready: boolean;
  shim_ready: boolean;
  gpu: Gpu | null;
  recipe: { driver: string; fsr: string; dll_size: number };
  eula_url: string;
  download: Download;
  settings: { auto_launch_options: boolean; watermark: boolean; session_toast: boolean };
  copy_options: { plain: string; watermark: string };
  scanned: boolean;
  error: string; // the manifest cannot be trusted: no game can be changed
  games: Game[];
}

export type StateResult = Result<State>;
export type ToggleResult = StateResult & { launch_options?: string; kept?: string[]; stuck?: string[] };

const rpc = <A extends unknown[], R extends Result<unknown>>(name: string) => {
  const call = callable<A, R>(name);
  return (...args: A) => settle(call(...args));
};

export const getState = rpc<[], StateResult>("get_state");
export const scanGames = rpc<[], StateResult>("scan_games");
export const downloadDll = rpc<[], StateResult>("download_dll");
export const downloadProgress = rpc<[], Result<never> & { download?: Download; dll_ready?: boolean }>("download_progress");
export const cancelDownload = rpc<[], StateResult>("cancel_download");
export const enableGame = rpc<[number, string], ToggleResult>("enable_game");
export const disableGame = rpc<[number, string], ToggleResult>("disable_game");
const launchOptionsSaved = rpc<[number, string], StateResult>("launch_options_saved");
export const sessionStarted = rpc<[number], Result<never> & { managed?: boolean; watch?: boolean }>("session_started");
export const sessionCheck = rpc<[number], Result<never> & { running?: string | null }>("session_check");
export const sessionEnded = rpc<[number, string | null], Result<never> & { managed?: boolean; verdict?: string; reason?: string }>("session_ended");
export const startupNotice = rpc<[], Result<never>>("startup_notice");
export const setSetting = rpc<[string, boolean], StateResult>("set_setting");
export const verifyLibrary = rpc<[], StateResult>("verify_library");
export const applyWatermark = rpc<[number, string], Result<never> & { launch_options?: string }>("apply_watermark");
export const checkForUpdates = rpc<[channel?: UpdateChannel], UpdateCheck>("check_for_updates");
export const performUpdate = rpc<[version: string, channel?: UpdateChannel], UpdateDownload>("perform_update");

const off = (u: SteamUnregister | undefined) => (typeof u === "function" ? u() : u?.unregister());

// Current launch options straight from Steam. Rejects instead of guessing, so the user's own options are never lost.
// Right after a write a non-Steam shortcut first reports its old options and the new ones a moment later, so a
// read-back that expects a value waits up to a second for it, then takes what Steam said last.
export const readLaunchOptions = (appid: number, expected?: string) =>
  new Promise<string>((resolve, reject) => {
    let done = false, last: string | undefined;
    const finish = () => {
      if (done) return;
      done = true;
      clearTimeout(timer);
      setTimeout(() => off(reg), 0);
      if (last === undefined) reject(new Error("Steam did not return the launch options"));
      else resolve(last);
    };
    const timer = setTimeout(finish, 3000);
    const reg = SteamClient.Apps.RegisterForAppDetails(appid, details => {
      if (done) return;
      last = details?.strLaunchOptions ?? "";
      if (expected === undefined || last === expected) finish();
      else setTimeout(finish, 1000);
    });
  });

// Writes launch options to Steam, reads back what Steam kept and tells the backend, so turning FSR4 off later
// restores the user's own options exactly (and a write Steam did not keep is reported, not assumed).
export const saveLaunchOptions = async (appid: number, options: string) => {
  SteamClient.Apps.SetAppLaunchOptions(appid, options);
  const kept = await readLaunchOptions(appid, options);
  const r = await launchOptionsSaved(appid, kept);
  // The backend compares only while the game is on; after a turn-off it has nothing left to compare with.
  return r.ok && kept.trim() !== options.trim()
    ? { ...r, ok: false, error: "Steam did not keep the restored launch options. Check them in the game's properties." }
    : r;
};
