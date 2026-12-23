// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// Copyright (c) 2026 Rayek

// The Quick Access panel: AMD's library, the games, launch options and the About page with updates.
import { useQuickAccessVisible } from "@decky/api";
import { Field, Focusable, PanelSection, PanelSectionRow, ToggleField, ToggleFieldProps } from "@decky/ui";
import { FC, ReactNode, useCallback, useEffect, useState } from "react";
import { AboutPage, INSTALL_HINT, UpdateController, UpdateSection, UpdateBanner } from "@rayek/deckykit/frontend/about";
import {
  applyWatermark, cancelDownload, checkForUpdates, disableGame, downloadDll, downloadProgress, enableGame, Game,
  getState, performUpdate, readLaunchOptions, saveLaunchOptions, scanGames, setSetting, State, StateResult, verifyLibrary,
} from "./api";
import {
  ANTICHEAT_WARNING, copyText, hasLaunchOptionsPlugin, isNonSteam, MB, offerToLaunchOptionsPlugin, onlineStatus,
  SIGNER_WARNING, steamName, turnedOnByAll, VERDICT_LABEL,
} from "./shared";
import { errorText } from "@rayek/deckykit/frontend/result";
import { ActionButton, colors, infoRow, notify, PageHeader, SectionLink, statusPlaceholder } from "@rayek/deckykit/frontend/ui";

const NAME = "FSR4 Injector";

// The QAM remounts the panel on every open, also while a change of many games runs. What the panel shows of the backend
// and of that change is kept here: a panel opened again renders the last state at once and follows the change.
interface Shared {
  state: State | null;
  busy: number | null;  // the app id of the game being changed, -1 for all of them
  bulk: { kind: "on" | "off" | "repair"; text: string } | null;
  failed: Record<string, string>;
}
let shared: Shared = { state: null, busy: null, bulk: null, failed: {} };
let show: ((s: Shared) => void) | null = null;  // the open panel's
const share = (change: Partial<Shared>) => {
  shared = { ...shared, ...change };
  show?.(shared);
};
const setState = (state: State) => share({ state });
const setBusy = (busy: Shared["busy"]) => share({ busy });
const setBulk = (bulk: Shared["bulk"]) => share({ bulk });
const mark = (at: string | number, text = "") => share({ failed: { ...shared.failed, [at]: text } });

// Opening the panel scans the library again, so new games show up without a button. Never sooner than this after the
// last scan ended: a walk of every game folder is disk work, also on an SD card and during a game. The backend scans
// when the plugin loads, so the time counts from there.
const SCAN_AGAIN = 60_000;
let lastScan = performance.now();  // not the clock, which can jump back at boot
let scan: Promise<StateResult> | null = null;  // running now; a panel opened meanwhile waits for the same one
const scanLibrary = () => (scan ??= scanGames().finally(() => { scan = null; lastScan = performance.now(); }));

// One updater per plugin load: a check or download keeps running while the QAM is closed or the page changes.
let updates: UpdateController | null = null;
const updater = () => (updates ??= new UpdateController({ check: checkForUpdates, download: performUpdate, channels: true }, "fsr4injector"));
export const watchUpdates = () => updater().watch();
export const closeUpdates = () => { updates?.dispose(); updates = null; };

// A failed change, under the control it belongs to, until that control's next outcome (UI.md §5) or the panel closes.
const failure = (text?: string): ReactNode => text ? <div style={{ color: colors.error }}>{text}</div> : null;

// Steam's ToggleField moves by itself when pressed and follows `checked` only when that changes, so a change that failed
// would leave it in the wrong place: it is told the new place while the change runs, then the true one again.
const Switch: FC<ToggleFieldProps & { onChange: (on: boolean) => Promise<unknown> }> = ({ checked, onChange, ...props }) => {
  const [asked, setAsked] = useState<boolean | null>(null);
  return <ToggleField {...props} checked={asked ?? checked} onChange={async on => {
    setAsked(on);
    try { await onChange(on); } finally { setAsked(null); }
  }} />;
};

export const Content: FC = () => {
  const visible = useQuickAccessVisible();
  const [{ state, busy, bulk, failed }, setShown] = useState(shared);
  const [scanning, setScanning] = useState(false);
  const [scanResult, setScanResult] = useState("");
  const [error, setError] = useState("");
  const [page, setPage] = useState<"about" | null>(null);
  const [left, setLeft] = useState(false);  // About was just closed: its row takes the focus again.

  useEffect(() => {
    show = setShown;
    setShown(shared);  // what changed since this render
    return () => {
      if (show !== setShown) return;
      show = null;
      // Shown until now, and it may not be true at the next opening. While a change runs its failures stay for that one.
      if (shared.busy === null) share({ failed: {} });
    };
  }, []);
  // An answer's state replaces the panel's; a failed call keeps the last state and says why: a toast titled `title`
  // and, with `at`, a line under that control. Any state that arrives is current, so it ends a failed refresh's message.
  const take = useCallback(<R extends StateResult>(r: R, title?: string, at?: string | number): R => {
    if (r.state) {
      for (const g of r.state.games) g.name = steamName(g);
      setState(r.state);
      setError("");
    }
    if (!r.ok && title) notify(title, r.error ?? "Failed");
    if (at !== undefined) mark(at, r.ok ? "" : r.error ?? "Failed");
    return r;
  }, []);

  const refresh = useCallback(async () => {
    const r = take(await getState());
    if (!r.ok) setError(r.error ?? "Failed");
    return r;
  }, [take]);

  // quiet: nobody asked for this scan and the games found before stay on screen, so a failure is only in the log
  const rescan = useCallback(async (manual: boolean, quiet = false) => {
    setScanning(true);
    if (manual) setScanResult("");
    const r = take(await scanLibrary(), quiet ? undefined : NAME, manual ? "rescan" : undefined);
    if (manual && r.state) {
      const found = r.state.games.filter(g => !g.missing).length;
      setScanResult(`Found ${found} compatible game${found === 1 ? "" : "s"}.`);
    }
    setScanning(false);
  }, [take]);

  // getState is instant and the list it brings is shown while the library is scanned.
  const load = useCallback(async () => {
    const r = await refresh();
    if (!r.ok) return;
    if (!r.state?.scanned) rescan(false);
    else if (scan || performance.now() - lastScan >= SCAN_AGAIN) rescan(false, true);
  }, [refresh, rescan]);
  useEffect(() => { load(); }, [load]);

  // Poll the download's progress while it runs (the RPC itself only returns when it is finished); reads no files.
  useEffect(() => {
    if (state?.download.state !== "running") return;
    // Each tick decides from its own answer: the download_dll call may belong to a panel the QAM has since remounted.
    const t = setInterval(async () => {
      const r = await downloadProgress();
      if (!r.ok || !r.download || !shared.state) return;
      if (r.download.state === "running") setState({ ...shared.state, download: r.download, dll_ready: !!r.dll_ready });
      else refresh();
    }, 500);
    return () => clearInterval(t);
  }, [state?.download.state, refresh]);

  const startDownload = async () => {
    if (state) setState({ ...state, download: { ...state.download, state: "running", done: 0 } });
    const r = take(await downloadDll(), "FSR4 download failed");
    // No state in the answer (the backend is gone): end the "running" set above, on whatever state is the last by now.
    if (!r.state && shared.state?.download.state === "running")
      setState({ ...shared.state, download: { ...shared.state.download, state: "error", error: r.error ?? "Failed" } });
  };

  // Returns whether the game ended up in the requested state; errors are shown per game.
  const apply = async (game: Game, on: boolean) => {
    try {
      const current = await readLaunchOptions(game.appid);
      const res = take(await (on ? enableGame : disableGame)(game.appid, current), game.name, game.appid);
      // a failed turn-on can still hand back options (a game that was on lost its files): saved, then false
      let done = res.ok;
      if (res.launch_options !== undefined && res.launch_options !== current)
        done = take(await saveLaunchOptions(game.appid, res.launch_options), game.name, game.appid).ok && done;
      if (!res.ok) mark(game.appid, res.error ?? "Failed");  // the options saved must not clear why the change failed
      if (res.kept?.length) notify(game.name, `Left files you changed in place: ${res.kept.join(", ")}`);
      if (res.stuck?.length) {
        notify(game.name, `Could not delete ${res.stuck.join(", ")}; the plugin tries again the next time it starts`);
        return false;
      }
      return done;
    } catch (e) {
      notify(game.name, errorText(e));
      mark(game.appid, errorText(e));
      return false;
    }
  };

  const toggle = async (game: Game, on: boolean) => {
    setBusy(game.appid);
    await apply(game, on);
    setBusy(null);
  };

  // One game at a time, so each keeps its own launch options and errors. Restoring all is also the cleanup before a
  // real uninstall: plugin updates keep games configured (Decky runs uninstall on update).
  const applyAll = async (on: boolean) => {
    const all = state?.games ?? [];
    const targets = all.filter(on ? turnedOnByAll : g => g.enabled);
    const online = (g: Game) => !g.enabled && !g.anticheat && g.ffx_by_amd !== false && onlineStatus(g.appid) !== "offline";
    const skipped = on ? all.filter(online).length : 0;
    let ok = 0;
    setBusy(-1);
    for (const [i, g] of targets.entries()) {
      setBulk({ kind: on ? "on" : "off", text: `${i + 1}/${targets.length}` });
      if (await apply(g, on)) ok++;
    }
    setBulk(null);
    setBusy(null);
    const failedGames = targets.length - ok;
    const games = (n: number) => `${n} game${n === 1 ? "" : "s"}`;
    notify(NAME, (on ? `FSR4 turned on in ${games(ok)}.` : `${games(ok)} restored to how they were.`) +
      (failedGames ? ` ${games(failedGames)} could not be changed; see the messages above.` : "") +
      (skipped ? ` Skipped as possibly online: ${games(skipped)}; turn ${skipped === 1 ? "it" : "them"} on by hand if you want.` : ""));
  };

  // Repair: AMD's library must still pass its checksum, then every game that has FSR4 on is set up again.
  const repairAll = async () => {
    setBusy(-1);
    try {
      const next = take(await verifyLibrary(), NAME, "repair").state;
      if (!next) return;
      if (!next.dll_ready) {
        const damaged = "AMD's FSR4 library is missing or damaged. Download it again above, then repair.";
        notify(NAME, damaged);
        mark("repair", damaged);
        return;
      }
      const on = next.games.filter(g => g.enabled);
      const targets = on.filter(g => !g.missing);
      const missing = on.length - targets.length;
      let ok = 0;
      for (const [i, g] of targets.entries()) {
        setBulk({ kind: "repair", text: `${i + 1}/${targets.length}` });
        if (await apply(g, true)) ok++;
      }
      notify(NAME, `Repaired ${ok} of ${targets.length} game${targets.length === 1 ? "" : "s"}.` +
        (missing ? ` Skipped as not found: ${missing} game${missing === 1 ? "" : "s"}.` : ""));
    } finally {
      setBulk(null);
      setBusy(null);
    }
  };

  // The new setting applies at once to every game whose launch options the plugin manages.
  const setWatermark = async (on: boolean) => {
    setBusy(-1);
    try {
      const saved = take(await setSetting("watermark", on), NAME, "watermark");
      // A failed save answers with the old setting: nothing to apply to the games.
      const games = saved.ok ? saved.state?.games ?? [] : [];
      for (const g of games.filter(g => g.enabled && g.managed_options)) {
        try {  // one game Steam does not answer for must not leave the rest with the old setting
          const current = await readLaunchOptions(g.appid);
          const res = take(await applyWatermark(g.appid, current), g.name, g.appid);
          if (res.ok && res.launch_options !== undefined && res.launch_options !== current)
            take(await saveLaunchOptions(g.appid, res.launch_options), g.name, g.appid);
        } catch (e) {
          notify(g.name, errorText(e));
          mark(g.appid, errorText(e));
        }
      }
    } catch (e) {
      notify(NAME, errorText(e));
      mark("watermark", errorText(e));
    }
    setBusy(null);
    await refresh();  // only this state says which games still have the watermark
  };

  const copy = async (text: string) =>
    notify(NAME, (await copyText(text)) ? `Copied: ${text}` : "Copying is not available here.");

  const navigate = (next: "about" | null) => {
    setLeft(page === "about");
    setPage(next);
  };

  if (!state) return <>
    {statusPlaceholder({ title: NAME, label: `${NAME} unavailable`, error, onRetry: () => { setError(""); load(); } })}
    {/* A plugin that cannot start can still be updated. */}
    {error && <UpdateSection controller={updater()} version={__PLUGIN_VERSION__} />}
  </>;

  if (page === "about") return <Focusable onCancelActionDescription="Back" onCancelButton={e => {
    e.preventDefault();
    e.stopPropagation();  // B goes back to the main page instead of closing the menu.
    navigate(null);
  }}>
    <PageHeader title="About" back={NAME} onBack={() => navigate(null)} focus={visible} />
    <AboutPage name={NAME} version={state.version} license="GPL-3.0-or-later" source="github.com/Rayekkk/FSR4Injector"
      description="AMD's official FSR 4 upscaler, with the Lite model made for handhelds, in FSR 3.1 games under Proton."
      notes="The amdxc64 shim is LGPL-2.1+; its source is included in the plugin package."
      updates={updater()} home={state.home} install={`${INSTALL_HINT} Your games stay set up.`} />
  </Focusable>;

  const settings = state.settings;
  const dl = state.download;
  const gpu = state.gpu;
  const canEnable = state.dll_ready && state.shim_ready && !!gpu?.model && !state.error;
  // A game that still has the watermark counts, whatever the settings say: it can be taken out (again). Not one that is
  // not found: Steam may not know it any more, and the switch would be stuck.
  const watermark = (settings.auto_launch_options && settings.watermark) ||
    state.games.some(g => g.enabled && !g.missing && g.watermark);
  const pci = gpu ? `1002:${gpu.device.toString(16).padStart(4, "0")}` : "";
  // Steam and non-Steam games: the same section, one under the other.
  const gameList = (title: string, games: Game[], hint: string) => (
    <PanelSection title={title}>
      {games.length === 0 && (!state.scanned || scanning ? infoRow("Scanning your library…")
        : infoRow(`No compatible ${title.replace("Non-", "non-")} found`, hint))}
      {games.map(g => (
        <PanelSectionRow key={g.appid}>
          <Switch
            label={g.name}
            description={<>
              {g.missing ? g.reason : g.enabled ? `${VERDICT_LABEL[g.verdict]}. ${g.reason}`
                : !g.anticheat && onlineStatus(g.appid) === "online"
                  ? "Online multiplayer: skipped by Turn on FSR4 in all games. Turning it on is at your own risk." : null}
              {g.ffx_by_amd === false && !(g.enabled && g.verdict === "ok") &&
                <div style={{ color: colors.warning }}>{SIGNER_WARNING}</div>}
              {g.anticheat && <div style={{ color: colors.error }}>{ANTICHEAT_WARNING}</div>}
              {failure(failed[g.appid])}
            </>}
            checked={g.enabled}
            disabled={busy !== null || (!g.enabled && !canEnable)}
            onChange={on => toggle(g, on)}
          />
        </PanelSectionRow>
      ))}
    </PanelSection>
  );
  return (
    <>
      <UpdateBanner controller={updater()} onOpen={() => navigate("about")} />
      <PanelSection title={`AMD FSR ${state.recipe.fsr}`}>
        {error && infoRow("Could not refresh", <>Showing what was last read.{failure(error)}</>)}
        {state.error && infoRow("Games cannot be changed", failure(state.error))}
        {gpu?.model && !gpu.verified && infoRow("Beta", "FSR 4 is not tested on this GPU yet. Report problems on GitHub.")}
        <PanelSectionRow>
          {!gpu ? (
            <Field label="No AMD GPU found" description="FSR4 Injector needs an AMD Radeon GPU." />
          ) : gpu.model ? (
            <Field label={`${gpu.arch} GPU`}
              description={`PCI ${pci}. AMD's FSR ${state.recipe.fsr} picks its ${gpu.model_name} model here.`} />
          ) : (
            <Field label="GPU not supported"
              description={`AMD's FSR 4 has no model for this GPU (${gpu.arch}, PCI ${pci}), so games stay on FSR 3.`} />
          )}
        </PanelSectionRow>
        {state.dll_ready ? (
          <PanelSectionRow><Field label="AMD FSR4 DLL" description={state.recipe.driver}>Ready</Field></PanelSectionRow>
        ) : dl.state === "running" ? (
          <>
            <PanelSectionRow>
              <Field label="Downloading from AMD…">{MB(dl.done)} / {MB(dl.total)}</Field>
            </PanelSectionRow>
            <PanelSectionRow><ActionButton onClick={async () => take(await cancelDownload())}>Cancel</ActionButton></PanelSectionRow>
          </>
        ) : gpu?.model && (
          <>
            <PanelSectionRow>
              <Field
                label="AMD FSR4 DLL needed"
                description={`Fetches the FSR4 library from AMD's official ${state.recipe.driver} package (about 43 MB, nothing else is kept). By downloading you accept the AMD Software EULA: ${state.eula_url}`}
              />
            </PanelSectionRow>
            {dl.state === "error" && infoRow("Last attempt failed", dl.error)}
            <PanelSectionRow><ActionButton onClick={startDownload}>Accept and download</ActionButton></PanelSectionRow>
          </>
        )}
        {!state.shim_ready && infoRow("Plugin files incomplete", "bin/amdxc64.dll is missing. Reinstall the plugin.")}
      </PanelSection>

      {gameList("Steam games", state.games.filter(g => !isNonSteam(g)),
        "Install a game with FSR 3.1 or newer, then rescan your library.")}
      {gameList("Non-Steam games", state.games.filter(isNonSteam),
        "Add a Windows game with FSR 3.1 or newer to Steam with Add a Non-Steam Game, then rescan your library.")}

      <PanelSection title="All games">
        <PanelSectionRow>
          <ActionButton disabled={busy !== null || scanning} onClick={() => rescan(true)}
            description={scanning ? undefined : failure(failed.rescan) || scanResult || undefined}>
            {scanning ? "Scanning…" : "Rescan library"}
          </ActionButton>
        </PanelSectionRow>
        {(bulk?.kind === "on" || (canEnable && state.games.some(turnedOnByAll))) && (
          <PanelSectionRow>
            <ActionButton disabled={busy !== null} onClick={() => applyAll(true)}
              description={"Sets up every compatible offline Steam game. Online games, games with anti-cheat, non-Steam games " +
                "and games FSR4 probably won't work in are skipped; turn those on one by one."}>
              {bulk?.kind === "on" ? `Turning on… ${bulk.text}` : "Turn on FSR4 in all games"}
            </ActionButton>
          </PanelSectionRow>
        )}
        {state.games.some(g => g.enabled) && (
          <PanelSectionRow>
            <ActionButton disabled={busy !== null} onClick={() => applyAll(false)}
              description="Removes the plugin's files and launch option from every game, leaving them as they were. Do this before uninstalling.">
              {bulk?.kind === "off" ? `Restoring… ${bulk.text}` : "Turn off FSR4 and restore all games"}
            </ActionButton>
          </PanelSectionRow>
        )}
        {state.games.some(g => g.enabled) && (
          <PanelSectionRow>
            <ActionButton disabled={busy !== null} onClick={repairAll}
              description={<>Checks AMD's library and puts the plugin's files back in every game that has FSR4 on, for
                example after a game update or Steam's file check. With Add launch option automatically on, also the
                launch option.{failure(failed.repair)}</>}>
              {bulk?.kind === "repair" ? `Repairing… ${bulk.text}` : "Repair FSR4 in all games"}
            </ActionButton>
          </PanelSectionRow>
        )}
        <PanelSectionRow>
          <Switch
            label="Tell me when FSR4 runs"
            description={<>A short notification during the game once AMD's library runs FSR 4, with its model. None yet:
              the game has not used FSR so far; the result also shows here after the game.{failure(failed.session_toast)}</>}
            checked={settings.session_toast}
            disabled={busy !== null}
            onChange={async on => take(await setSetting("session_toast", on), NAME, "session_toast")}
          />
        </PanelSectionRow>
      </PanelSection>

      <PanelSection title="Launch options">
        <PanelSectionRow>
          <Switch
            label="Add launch option automatically"
            description={<>{`Turning FSR4 on for a game adds ${state.copy_options.plain} to its launch options. ` +
              "Off: add it yourself to the games you turn on; the plugin then leaves their launch options alone."}{failure(failed.auto_launch_options)}</>}
            checked={settings.auto_launch_options}
            disabled={busy !== null}
            onChange={async on => take(await setSetting("auto_launch_options", on), NAME, "auto_launch_options")}
          />
        </PanelSectionRow>
        <PanelSectionRow>
          <Switch
            label="Show AMD's FSR4 watermark"
            description={<>Also adds FSR_WATERMARK=1, so AMD's library shows which FSR 4 model runs. Applies at once to
              the games whose launch options the plugin set.{failure(failed.watermark)}</>}
            checked={watermark}
            disabled={busy !== null || (!settings.auto_launch_options && !watermark)}
            onChange={setWatermark}
          />
        </PanelSectionRow>
        <PanelSectionRow>
          <ActionButton onClick={() => copy(state.copy_options.plain)} description={state.copy_options.plain}>
            Copy launch options
          </ActionButton>
        </PanelSectionRow>
        <PanelSectionRow>
          <ActionButton onClick={() => copy(state.copy_options.watermark)} description={state.copy_options.watermark}>
            Copy launch options + watermark
          </ActionButton>
        </PanelSectionRow>
        {hasLaunchOptionsPlugin() && (
          <PanelSectionRow>
            <ActionButton onClick={() => offerToLaunchOptionsPlugin(state.copy_options)}
              description={"Adds FSR4 Injector and AMD FSR4 watermark to Decky Launch Options, to switch per game there. " +
                "Then turn off Add launch option automatically above; FSR4 still has to be on here for the game's files."}>
              Add to Decky Launch Options
            </ActionButton>
          </PanelSectionRow>
        )}
      </PanelSection>

      <PanelSection>
        <SectionLink title="About" description={`Version ${state.version} · updates`} focus={visible && left}
          icon={<><circle cx="12" cy="12" r="9" /><path d="M12 11v6m0-10h.01" /></>} onOpen={() => navigate("about")} />
      </PanelSection>
    </>
  );
};
