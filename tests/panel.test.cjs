// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// The panel's real TSX with controlled hooks, RPC calls and timers (DeckyKit's frontend_harness.cjs).
const test = require('node:test');
const assert = require('node:assert/strict');
const { harness, all, find, findText, settle } = require('./frontend_harness.cjs');

const DLO = '~/.dlo/run %command%';
const TOKEN = 'WINEDLLOVERRIDES=amdxc64=n,b';
const game = { appid: 1817070, name: 'Spider-Man', target_dir: '/g', anticheat: false, enabled: false, verdict: 'unknown', reason: '' };
const gpu890 = { device: 0x150e, family: 150, rev: 20, arch: 'RDNA 3.5', model: 'INT8_LITE', model_name: 'INT8 Lite', verified: true };
const state = (over = {}) => ({
  version: '1.0.0', home: '/home/deck', dll_ready: true, shim_ready: true, gpu: gpu890, error: '',
  recipe: { driver: 'Adrenalin 26.10.1', fsr: '4.1.2', dll_size: 1 }, eula_url: 'https://x',
  download: { state: 'idle', done: 0, total: 1, error: '' }, scanned: true, games: [game],
  settings: { auto_launch_options: true, watermark: false, session_toast: false },
  copy_options: { plain: `${TOKEN} %command%`, watermark: `${TOKEN} FSR_WATERMARK=1 %command%` },
  ...over,
});
const ok = (s, extra = {}) => ({ ok: true, state: s, ...extra });

/** The panel with a Steam whose launch options read back what was last set (DLO's by default). */
function panel() {
  const options = {}, applied = [], copied = [], steam = {}, switches = new Map();
  let steamClient;
  // Steam's ToggleField moves by itself when pressed and follows `checked` only when that changes, so a switch whose
  // change failed stays where the press left it unless the panel moves it back.
  const ToggleField = props => {
    const s = switches.get(props.label) ?? { given: props.checked, shown: props.checked };
    if (s.given !== props.checked) s.given = s.shown = props.checked;
    switches.set(props.label, s);
    return { type: 'ToggleField', props: { ...props, checked: s.shown, onChange: on => { s.shown = on; return props.onChange(on); } } };
  };
  const h = harness({
    ui: { ToggleField },
    globals: {
      appStore: { GetAppOverviewByAppID: id => ({ 1817070: [2, 22], 2: [2, 28], 4: [2, 22], 5: [2, 1, 36, 38] }[id]
        ? { store_category: { 1817070: [2, 22], 2: [2, 28], 4: [2, 22], 5: [2, 1, 36, 38] }[id] } : null) },
      SteamClient: steamClient = {
        Apps: {
          RegisterForAppDetails(appid, fn) {
            if (steam.failRead === appid) throw new Error('Steam did not answer');
            // a non-Steam shortcut reports its options from before the last write first, then the new ones
            if (steam.stale?.[appid] !== undefined) Promise.resolve().then(() => fn({ strLaunchOptions: steam.stale[appid] }));
            Promise.resolve().then(() => fn({ strLaunchOptions: options[appid] ?? DLO }));
            return { unregister() {} };
          },
          SetAppLaunchOptions(appid, value) { applied.push([appid, value]); if (!steam.ignoreWrites) options[appid] = value; },
        },
        GameSessions: { RegisterForAppLifetimeNotifications(fn) { steam.lifetime = fn; return { unregister() {} }; } },
      },
      navigator: { clipboard: { writeText: async t => { copied.push(t); } } },
    },
  });
  const remount = h.remount;
  return Object.assign(h, { applied, copied, steam, steamClient, options, remount() { switches.clear(); return remount.call(h); } });
}
const pending = (h, name) => h.calls.some(c => c.name === name && !c.settled);
const text = tree => all(tree).flatMap(n => [n.props?.label, typeof n.props?.description === 'string' ? n.props.description : null,
  ...[].concat(n.props?.children ?? []).filter(c => typeof c === 'string')]).filter(Boolean).join(' | ');
const button = (tree, label) => all(tree).find(n => n.type === 'ButtonItem' && [].concat(n.props.children).includes(label));
const toggleOf = (tree, label) => all(tree).find(n => n.type === 'ToggleField' && n.props.label === label);

async function open(h, s = state()) {
  h.render();
  h.respond('get_state', ok(s));
  await settle();
  return h.render();
}

test('opens with a spinner once, then renders the last state at once and refreshes underneath', async () => {
  const h = panel();
  assert.ok(find(h.render(), 'Spinner'));
  h.respond('get_state', ok(state()));
  await settle();
  assert.ok(!pending(h, 'scan_games'), 'the backend has just scanned at startup');
  assert.match(text(h.render()), /Spider-Man/);
  const tree = h.remount();
  assert.ok(!find(tree, 'Spinner'), 'reopening the panel must not show a spinner');
  assert.match(text(tree), /Spider-Man/);
});

test('a backend that does not answer is a message with Try again, never an endless spinner; updates stay reachable', async () => {
  const h = panel();
  h.render();
  h.fail('get_state');
  await settle();
  let tree = h.render();
  assert.ok(findText(find(tree, 'Field', 'FSR4 Injector unavailable'), 'backend gone'));
  assert.ok(button(tree, 'Check for updates'), 'a plugin that cannot start can still be updated');
  assert.match(text(tree), /Installed version 0\.0\.0-test/);
  button(tree, 'Try again').props.onClick();
  await settle();
  assert.ok(find(h.render(), 'Spinner'), 'trying again shows the spinner');
  h.respond('get_state', ok(state()));
  await settle();
  tree = h.render();
  assert.match(text(tree), /Spider-Man/);
  assert.ok(!find(tree, 'Field', 'FSR4 Injector unavailable'));
});

test('a failed refresh keeps the last state and says it is old and why, until the next state arrives', async () => {
  const h = panel();
  const stale = () => find(h.render(), 'Field', 'Could not refresh');
  const reopen = async answer => { h.remount(); answer(); await settle(); };
  await open(h);
  assert.ok(!stale());
  await reopen(() => h.fail('get_state'));
  assert.ok(findText(stale(), 'backend gone'), 'the reason is shown');
  assert.match(text(h.render()), /Spider-Man/, 'the last state stays');

  // any answer that brings the state clears it, not only get_state
  button(h.render(), 'Rescan library').props.onClick();
  await settle();
  h.respond('scan_games', ok(state()));
  await settle();
  assert.ok(!stale(), 'a rescan brought the current state');

  // the panel's other read: after the watermark changed
  toggleOf(h.render(), "Show AMD's FSR4 watermark").props.onChange(true);
  await settle();
  h.respond('set_setting', ok(state()));
  await settle();
  h.fail('get_state');
  await settle();
  assert.ok(findText(stale(), 'backend gone'));
  await reopen(() => h.respond('get_state', ok(state())));
  assert.ok(!stale());
});

test('a failed change says why under its control and in a toast, until its next outcome', async () => {
  const h = panel();
  toggleOf(await open(h), 'Spider-Man').props.onChange(true);
  await settle();
  h.respond('enable_game', { ok: false, error: 'A file in the game folder is not ours.', state: state() });
  await settle();
  assert.deepEqual([h.toasts.at(-1).title, h.toasts.at(-1).body], ['Spider-Man', 'A file in the game folder is not ours.']);
  assert.ok(findText(toggleOf(h.render(), 'Spider-Man').props.description, 'is not ours'));
  toggleOf(h.render(), 'Spider-Man').props.onChange(true);
  await settle();
  h.respond('enable_game', ok(state({ games: [{ ...game, enabled: true }] }), { launch_options: DLO }));
  await settle();
  assert.ok(!findText(toggleOf(h.render(), 'Spider-Man').props.description, 'is not ours'), 'a success clears it');
  button(h.render(), 'Rescan library').props.onClick();
  await settle();
  h.respond('scan_games', { ok: false, error: 'Steam library not found.' });
  await settle();
  assert.ok(findText(button(h.render(), 'Rescan library').props.description, 'not found'));
  // a failed turn-off still gives launch options back; saving them does not clear why it failed
  toggleOf(h.render(), 'Spider-Man').props.onChange(false);
  await settle();
  h.respond('disable_game', { ok: false, error: 'The list of games was not saved.', state: state(), launch_options: '-novid', kept: [] });
  await settle();
  h.respond('launch_options_saved', { ok: true });
  await settle();
  assert.deepEqual(h.applied.at(-1), [1817070, '-novid']);
  assert.ok(findText(toggleOf(h.render(), 'Spider-Man').props.description, 'was not saved'));
  // it was shown, so the next opening starts without it: by then it may not be true any more
  const tree = h.remount();
  assert.ok(!findText(toggleOf(tree, 'Spider-Man').props.description, 'was not saved'));
  assert.ok(!findText(button(tree, 'Rescan library').props.description, 'not found'));
});

test('a switch whose change failed goes back to what is true', async () => {
  const h = panel();
  const marked = [{ ...game, enabled: true, managed_options: true, watermark: true }, { ...game, appid: 4, name: 'Other' }];
  const settings = { auto_launch_options: false, watermark: true, session_toast: false };
  await open(h, state({ settings, games: marked }));
  const press = async (label, on) => {
    toggleOf(h.render(), label).props.onChange(on);
    await settle();
    assert.equal(toggleOf(h.render(), label).props.checked, on, `${label} moves at once`);
  };
  const shown = label => toggleOf(h.render(), label).props.checked;

  await press('Other', true);
  h.respond('enable_game', { ok: false, error: 'not ours', state: state({ settings, games: marked }) });
  await settle();
  assert.equal(shown('Other'), false);

  await press('Tell me when FSR4 runs', true);
  h.respond('set_setting', { ok: false, error: 'No space left on device', state: state({ settings, games: marked }) });
  await settle();
  assert.equal(shown('Tell me when FSR4 runs'), false);

  // saved as off, but a game keeps it
  await press("Show AMD's FSR4 watermark", false);
  const off = ok(state({ settings: { ...settings, watermark: false }, games: marked }));
  h.respond('set_setting', off);
  await settle();
  h.respond('apply_watermark', { ok: false, error: 'quotes', launch_options: DLO });
  await settle();
  h.respond('get_state', off);
  await settle();
  assert.equal(shown("Show AMD's FSR4 watermark"), true);
  assert.equal(toggleOf(h.render(), "Show AMD's FSR4 watermark").props.disabled, false);

  // taken out: the panel learns it only from the state read at the end, and the switch does not jump back meanwhile
  await press("Show AMD's FSR4 watermark", false);
  h.respond('set_setting', off);
  await settle();
  h.respond('apply_watermark', { ok: true, launch_options: DLO });
  await settle();
  assert.ok(pending(h, 'get_state'));
  assert.equal(shown("Show AMD's FSR4 watermark"), false);
  h.respond('get_state', ok(state({ settings: { ...settings, watermark: false }, games: [{ ...marked[0], watermark: false }] })));
  await settle();
  assert.equal(shown("Show AMD's FSR4 watermark"), false);
});

test('Steam and non-Steam games are two lists of the same rows, one under the other', async () => {
  const h = panel();
  const witcher = { ...game, appid: 3816576258, name: 'Witcher (GOG)' };
  let tree = await open(h, state({ games: [game, witcher] }));
  const sections = all(tree).filter(n => n.type === 'PanelSection').map(n => n.props.title);
  assert.deepEqual(sections.slice(1, 4), ['Steam games', 'Non-Steam games', 'All games']);
  const rowsOf = title => all(all(tree).find(n => n.type === 'PanelSection' && n.props.title === title))
    .filter(n => n.type === 'ToggleField').map(n => n.props.label);
  assert.deepEqual([rowsOf('Steam games'), rowsOf('Non-Steam games')], [['Spider-Man'], ['Witcher (GOG)']]);
  toggleOf(tree, 'Witcher (GOG)').props.onChange(true);
  await settle();
  assert.deepEqual(h.respond('enable_game', ok(state({ games: [game, { ...witcher, enabled: true }] }),
    { launch_options: `${TOKEN} ${DLO}` })).args, [3816576258, DLO]);
  await settle();

  // each list says what to do when it is empty
  assert.ok(find(await open(panel(), state({ games: [witcher] })), 'Field', 'No compatible Steam games found'));
  assert.ok(findText(find(await open(panel(), state({ games: [game] })), 'Field', 'No compatible non-Steam games found'),
    'Add a Non-Steam Game'));
});

test('a backend still scanning says so; Rescan gives feedback', async () => {
  const h = panel();
  await open(h, state({ scanned: false, games: [] }));
  assert.match(text(h.render()), /Scanning your library/);
  h.respond('scan_games', ok(state()));
  await settle();
  button(h.render(), 'Rescan library').props.onClick();
  assert.ok(button(h.render(), 'Scanning…').props.disabled, 'Rescan shows "Scanning…" and is disabled while running');
  h.respond('scan_games', ok(state({ games: [game, { ...game, appid: 2, name: 'E33' },
    { ...game, appid: 7, enabled: true, missing: true }] })));
  await settle();
  assert.equal(button(h.render(), 'Rescan library').props.description, 'Found 2 compatible games.');
});

test('opening the panel scans the library in the background, at most once a minute and without a failure message', async () => {
  const h = panel();
  const scans = () => h.calls.filter(c => c.name === 'scan_games').length;
  const reopen = async () => { h.remount(); h.respond('get_state', ok(state())); await settle(); return h.render(); };
  await open(h);
  h.advance(59_999);
  await reopen();
  assert.equal(scans(), 0);
  h.advance(1);
  let tree = await reopen();
  assert.equal(scans(), 1);
  assert.ok(!toggleOf(tree, 'Spider-Man').props.disabled, 'the old list stays and works meanwhile');
  h.advance(60_000);
  await reopen();
  assert.equal(scans(), 1, 'a panel opened during a scan waits for the same one');
  h.respond('scan_games', ok(state({ games: [game, { ...game, appid: 2, name: 'New game' }] })));
  await settle();
  tree = h.render();
  assert.ok(toggleOf(tree, 'New game'));
  assert.ok(button(tree, 'Rescan library'));

  h.advance(59_999);
  await reopen();
  assert.equal(scans(), 1, 'the minute counts from the end of the last scan');
  h.advance(1);
  await reopen();
  h.fail('scan_games');
  await settle();
  tree = h.render();
  assert.ok(toggleOf(tree, 'Spider-Man'));
  assert.equal(h.toasts.length, 0);
  assert.ok(!findText(tree, 'backend gone'));
  await reopen();
  assert.equal(scans(), 2, 'a scan that failed is not repeated at once either');
});

test('a toggle applies what the backend computed and reports what Steam kept', async () => {
  const h = panel();
  toggleOf(await open(h), 'Spider-Man').props.onChange(true);
  await settle();
  const on = `${TOKEN} ${DLO}`;
  const call = h.respond('enable_game', ok(state({ games: [{ ...game, enabled: true }] }), { launch_options: on }));
  assert.deepEqual(call.args, [1817070, DLO]);
  await settle();
  assert.deepEqual(h.applied, [[1817070, on]]);
  assert.deepEqual(h.respond('launch_options_saved', ok(state({ games: [{ ...game, enabled: true }] }))).args, [1817070, on]);
  await settle();
  assert.ok(toggleOf(h.render(), 'Spider-Man').props.checked, 'the answer carries the new state');
  assert.equal(h.toasts.length, 0);

  // Steam ignores the write: the backend records what Steam has and the user is told
  h.steam.ignoreWrites = true;
  toggleOf(h.render(), 'Spider-Man').props.onChange(false);
  await settle();
  h.respond('disable_game', ok(state(), { launch_options: '-novid', kept: [] }));
  await settle();
  h.advance(1000);  // the read-back waits a second for the written value before taking what Steam has
  await settle();
  h.respond('launch_options_saved', { ok: true });
  await settle();
  assert.match(h.toasts.at(-1).body, /did not keep the restored launch options/);
  toggleOf(h.render(), 'Spider-Man').props.onChange(true);
  await settle();
  h.respond('enable_game', ok(state(), { launch_options: `${TOKEN} -novid` }));
  await settle();
  assert.ok(!pending(h, 'launch_options_saved'), 'Steam may still report the write; the read-back waits');
  h.advance(1000);
  await settle();
  assert.deepEqual(h.respond('launch_options_saved', { ok: false, error: 'Steam did not keep the new launch options' }).args[1], on);
  await settle();
  assert.equal(h.toasts.at(-1).body, 'Steam did not keep the new launch options');
});

test('a turn-off that could not delete a file says so, not that the user changed it', async () => {
  const h = panel();
  toggleOf(await open(h, state({ games: [{ ...game, enabled: true }] })), 'Spider-Man').props.onChange(false);
  await settle();
  h.respond('disable_game', ok(state(), { launch_options: DLO, kept: [], stuck: ['amdxc64.dll'] }));
  await settle();
  assert.equal(h.toasts.at(-1).body, 'Could not delete amdxc64.dll; the plugin tries again the next time it starts');
});

test('a non-Steam shortcut reporting its old options first still reads back the saved ones', async () => {
  const h = panel();
  h.steam.stale = { 1817070: DLO };
  toggleOf(await open(h), 'Spider-Man').props.onChange(true);
  await settle();
  const on = `${TOKEN} ${DLO}`;
  h.respond('enable_game', ok(state({ games: [{ ...game, enabled: true }] }), { launch_options: on }));
  await settle();
  assert.deepEqual(h.respond('launch_options_saved', ok(state())).args, [1817070, on], 'no wait when the value arrives');
});

test('a FidelityFX DLL not signed by AMD shows a "probably" warning until FSR4 is confirmed in that game', async () => {
  const h = panel();
  const games = [{ ...game, appid: 4, name: 'Rayman', ffx_by_amd: false },
    { ...game, appid: 2, name: 'Lucky', ffx_by_amd: false, enabled: true, verdict: 'ok' }, game];
  const tree = await open(h, state({ games }));
  const warned = name => all(toggleOf(tree, name).props.description)
    .some(n => n.props?.style?.color && findText(n, "FSR4 probably won't work in this game"));
  assert.ok(warned('Rayman'), 'yellow warning under the game');
  assert.ok(!toggleOf(tree, 'Rayman').props.disabled, 'it can still be turned on');
  assert.ok(!warned('Lucky'), 'no warning once FSR4 ran there');
  assert.ok(!warned('Spider-Man'));
});

test('Turn on all skips anti-cheat, online and unknown games; Turn off all restores every game', async () => {
  const h = panel();
  const games = [{ ...game, enabled: true, verdict: 'ok' }, { ...game, appid: 2, name: 'E33' },
    { ...game, appid: 3, name: 'Anti-cheat', anticheat: true }, { ...game, appid: 4, name: 'Hitman' },
    { ...game, appid: 5, name: 'Forza' }, { ...game, appid: 6, name: 'No data' }];
  const tree = await open(h, state({ games }));
  assert.ok(findText(toggleOf(tree, 'Forza'), 'Online multiplayer: skipped by Turn on FSR4 in all games.'));
  const ac = toggleOf(tree, 'Anti-cheat');
  assert.ok(!ac.props.disabled, 'an anti-cheat game can be turned on by hand');
  assert.ok(all(ac.props.description).some(n => n.props?.style?.color && findText(n, 'Anti-cheat detected')), 'red warning');
  assert.ok(!toggleOf(tree, 'Forza').props.disabled, 'an online game can still be turned on by hand');
  button(tree, 'Turn on FSR4 in all games').props.onClick();
  await settle();
  assert.ok(button(h.render(), 'Turning on… 1/2'), 'progress shows on the button that runs');
  assert.ok(button(h.render(), 'Turn off FSR4 and restore all games').props.disabled);
  assert.equal(h.respond('enable_game', ok(state({ games }), { launch_options: 'T %command%' })).args[0], 2);
  await settle();
  h.respond('launch_options_saved', ok(state({ games })));
  await settle();
  assert.equal(h.respond('enable_game', { ok: false, error: 'not ours', state: state({ games }) }).args[0], 4);
  await settle();
  assert.ok(!pending(h, 'enable_game'), 'anti-cheat, online, unknown and already-enabled games are skipped');
  assert.equal(h.toasts.at(-1).body, 'FSR4 turned on in 1 game. 1 game could not be changed; see the messages above. '
    + 'Skipped as possibly online: 2 games; turn them on by hand if you want.');

  // nothing it would turn on: no button; it stays while its last game is being set up
  const none = [{ ...game, enabled: true }, { ...game, ffx_by_amd: false }, { ...game, appid: 5 }, { ...game, appid: 3816576258 },
    { ...game, appid: 4, anticheat: true }];
  const h2 = panel();
  assert.ok(!button(await open(h2, state({ games: none })), 'Turn on FSR4 in all games'));
  const last = [{ ...game }, { ...game, appid: 2, name: 'Rayman', ffx_by_amd: false },
    { ...game, appid: 3816576258, name: 'Not signed, no categories', ffx_by_amd: false }];
  const h3 = panel();
  button(await open(h3, state({ games: last })), 'Turn on FSR4 in all games').props.onClick();
  await settle();
  h3.respond('enable_game', ok(state({ games: [{ ...game, enabled: true }, ...last.slice(1)] }), { launch_options: 'T %command%' }));
  await settle();
  assert.ok(button(h3.render(), 'Turning on… 1/1'));
  h3.respond('launch_options_saved', { ok: true });
  await settle();
  assert.ok(!pending(h3, 'enable_game'), 'a game whose DLL is not signed by AMD is left out');
  assert.equal(h3.toasts.at(-1).body, 'FSR4 turned on in 1 game.', 'and is not called online');
  assert.ok(!button(h3.render(), 'Turn on FSR4 in all games'));

  const on = [{ ...game, enabled: true }, { ...game, appid: 2, name: 'E33', enabled: true }];
  h.remount();
  h.respond('get_state', ok(state({ games: on })));
  await settle();
  button(h.render(), 'Turn off FSR4 and restore all games').props.onClick();
  await settle();
  assert.ok(button(h.render(), 'Restoring… 1/2'));
  for (const id of [1817070, 2]) {
    assert.equal(h.respond('disable_game', ok(state(), { launch_options: '-novid', kept: [] })).args[0], id);
    await settle();
    h.respond('launch_options_saved', { ok: true });
    await settle();
  }
  assert.equal(h.toasts.at(-1).body, '2 games restored to how they were.');

  // files left behind (a card not inserted) or options Steam did not take back: not restored
  h.remount();
  h.respond('get_state', ok(state({ games: on })));
  await settle();
  button(h.render(), 'Turn off FSR4 and restore all games').props.onClick();
  await settle();
  h.respond('disable_game', ok(state(), { launch_options: '-novid', kept: [], stuck: ['amdxc64.dll'] }));
  await settle();
  h.steam.ignoreWrites = true;
  h.respond('disable_game', ok(state(), { launch_options: '-other', kept: [] }));
  await settle();
  h.advance(1000);
  await settle();
  h.respond('launch_options_saved', { ok: true });
  await settle();
  assert.equal(h.toasts.at(-1).body, '0 games restored to how they were. 2 games could not be changed; see the messages above.');
});

test('a panel opened again during a change of many games shows its progress, its results and its failures', async () => {
  const h = panel();
  const games = [game, { ...game, appid: 4, name: 'Hitman' }];
  const steamGame = on => games.map(g => ({ ...g, enabled: g.appid === on }));
  button(await open(h, state({ games })), 'Turn on FSR4 in all games').props.onClick();
  await settle();
  h.remount();
  h.respond('get_state', ok(state({ games })));
  await settle();
  let tree = h.render();
  assert.ok(button(tree, 'Turning on… 1/2'));
  assert.ok(toggleOf(tree, 'Hitman').props.disabled);
  assert.ok(button(tree, 'Rescan library').props.disabled);

  h.respond('enable_game', { ok: false, error: 'not ours', state: state({ games }) });
  await settle();
  assert.ok(button(h.render(), 'Turning on… 2/2'));
  h.unmount();
  h.respond('enable_game', ok(state({ games: steamGame(4) }), { launch_options: DLO }));
  await settle();
  tree = h.remount();
  assert.ok(toggleOf(tree, 'Hitman').props.checked);
  assert.ok(!toggleOf(tree, 'Hitman').props.disabled);
  assert.match(h.toasts.at(-1).body, /see the messages above/);
  assert.ok(findText(toggleOf(tree, 'Spider-Man').props.description, 'not ours'));
  tree = h.remount();
  assert.ok(!findText(toggleOf(tree, 'Spider-Man').props.description, 'not ours'), 'shown once after the change ended');
});

test('Repair re-checks the library, then sets up every enabled game again', async () => {
  const h = panel();
  const games = [{ ...game, enabled: true }, { ...game, appid: 2, name: 'E33' }];
  button(await open(h, state({ games })), 'Repair FSR4 in all games').props.onClick();
  await settle();
  h.respond('verify_library', ok(state({ games })));
  await settle();
  assert.ok(button(h.render(), 'Repairing… 1/1'), 'repair shows its own progress');
  assert.equal(h.respond('enable_game', ok(state({ games }), { launch_options: DLO })).args[0], 1817070);
  await settle();
  assert.ok(!pending(h, 'enable_game'), 'only games that have FSR4 on are repaired');
  assert.equal(h.toasts.at(-1).body, 'Repaired 1 of 1 game.');
  button(h.render(), 'Repair FSR4 in all games').props.onClick();
  await settle();
  h.respond('verify_library', ok(state({ dll_ready: false, games })));
  await settle();
  assert.ok(!pending(h, 'enable_game'), 'nothing is copied from a damaged library');
  assert.match(h.toasts.at(-1).body, /missing or damaged/);
});

test('a game that is not found has its name from Steam and says so; Repair skips it, turning it off works', async () => {
  const h = panel();
  const gone = { ...game, appid: 2050650, name: 'App 2050650', enabled: true, missing: true, reason: 'Not found: uninstalled.' };
  const games = [{ ...game, enabled: true }, gone, { ...gone, appid: 7, name: 'App 7' }];
  const known = h.window.appStore.GetAppOverviewByAppID;
  h.window.appStore.GetAppOverviewByAppID = id => (id === 2050650 ? { display_name: 'Resident Evil 4' } : known(id));
  const tree = await open(h, state({ games }));
  assert.ok(findText(toggleOf(tree, 'Resident Evil 4').props.description, 'Not found: uninstalled.'));
  assert.ok(!findText(toggleOf(tree, 'Resident Evil 4').props.description, 'Not verified yet'));
  assert.ok(toggleOf(tree, 'App 7'), 'a removed shortcut has no name in Steam either');

  button(tree, 'Repair FSR4 in all games').props.onClick();
  await settle();
  h.respond('verify_library', ok(state({ games })));
  await settle();
  assert.equal(h.respond('enable_game', ok(state({ games }), { launch_options: DLO })).args[0], 1817070);
  await settle();
  assert.ok(!pending(h, 'enable_game'));
  assert.equal(h.toasts.at(-1).body, 'Repaired 1 of 1 game. Skipped as not found: 2 games.');

  toggleOf(h.render(), 'Resident Evil 4').props.onChange(false);
  await settle();
  assert.equal(h.respond('disable_game', ok(state(), { launch_options: DLO, kept: [] })).args[0], 2050650);
});

test('watermark: a game Steam does not answer for does not stop the others', async () => {
  const h = panel();
  const games = [{ ...game, enabled: true, managed_options: true }, { ...game, appid: 4, name: 'Other', enabled: true, managed_options: true }];
  const tree = await open(h, state({ games }));
  h.steam.failRead = 1817070;
  toggleOf(tree, "Show AMD's FSR4 watermark").props.onChange(true);
  await settle();
  h.respond('set_setting', ok(state({ settings: { auto_launch_options: true, watermark: true }, games })));
  await settle();
  assert.deepEqual(h.respond('apply_watermark', { ok: true, launch_options: DLO }).args, [4, DLO]);
  await settle();
  assert.match(h.toasts.at(-1).body, /Steam did not answer/);
});

test('watermark: a setting that could not be saved leaves the games alone and says why under the switch', async () => {
  const h = panel();
  const games = [{ ...game, enabled: true, managed_options: true }];
  const old = state({ games });
  const toggle = () => toggleOf(h.render(), "Show AMD's FSR4 watermark");
  await open(h, old);
  toggle().props.onChange(true);
  await settle();
  assert.equal(toggle().props.disabled, true, 'busy while the setting is saved');
  h.respond('set_setting', { ok: false, error: 'The setting could not be saved (No space left on device).', state: old });
  await settle();
  assert.ok(!pending(h, 'apply_watermark'), 'the old setting must not be applied to the games');
  h.respond('get_state', ok(old));
  await settle();
  assert.equal(toggle().props.disabled, false);
  assert.ok(findText(toggle().props.description, 'No space left on device'), 'the reason stays under the switch');
  assert.deepEqual(h.applied, []);
  assert.equal(h.toasts.length, 1);
});

test('launch options: automatic option, the watermark tied to it, copy buttons, Decky Launch Options', async () => {
  const h = panel();
  const games = [{ ...game, enabled: true, managed_options: true }, { ...game, appid: 2, name: 'E33', enabled: true }];
  let tree = await open(h, state({ games }));
  const sw = label => toggleOf(tree, label).props;
  assert.equal(sw('Add launch option automatically').checked, true);
  assert.equal(sw("Show AMD's FSR4 watermark").disabled, false);
  sw("Show AMD's FSR4 watermark").onChange(true);
  await settle();
  assert.deepEqual(h.respond('set_setting', ok(state({ settings: { auto_launch_options: true, watermark: true }, games }))).args,
    ['watermark', true]);
  await settle();
  const marked = `${TOKEN} FSR_WATERMARK=1 ${DLO}`;
  assert.deepEqual(h.respond('apply_watermark', { ok: true, launch_options: marked }).args, [1817070, DLO]);
  await settle();
  assert.deepEqual(h.respond('launch_options_saved', ok(state({ games }))).args, [1817070, marked]);
  await settle();
  assert.ok(!pending(h, 'apply_watermark'), 'only games whose launch options the plugin manages are changed');
  assert.deepEqual(h.applied, [[1817070, marked]]);
  const withMark = [{ ...games[0], watermark: true }, games[1]];
  h.respond('get_state', ok(state({ settings: { auto_launch_options: false, watermark: true }, games: withMark })));
  await settle();
  tree = h.render();
  assert.deepEqual([sw("Show AMD's FSR4 watermark").checked, sw("Show AMD's FSR4 watermark").disabled], [true, false],
    'games set up before still have the watermark, so it can be turned off');
  sw("Show AMD's FSR4 watermark").onChange(false);
  await settle();
  const bothOff = { auto_launch_options: false, watermark: false };
  assert.deepEqual(h.respond('set_setting', ok(state({ settings: bothOff, games: withMark }))).args, ['watermark', false]);
  await settle();
  assert.deepEqual(h.respond('apply_watermark', { ok: true, launch_options: `${TOKEN} ${DLO}` }).args, [1817070, marked]);
  await settle();
  h.respond('launch_options_saved', ok(state({ settings: bothOff, games })));
  await settle();
  h.respond('get_state', ok(state({ settings: bothOff, games })));
  await settle();
  assert.deepEqual(h.applied.at(-1), [1817070, `${TOKEN} ${DLO}`]);
  tree = h.render();
  assert.deepEqual([sw("Show AMD's FSR4 watermark").checked, sw("Show AMD's FSR4 watermark").disabled], [false, true],
    'greyed out without the automatic launch option once it is off');
  button(tree, 'Copy launch options').props.onClick();
  await settle();
  button(tree, 'Copy launch options + watermark').props.onClick();
  await settle();
  assert.deepEqual(h.copied, [`${TOKEN} %command%`, `${TOKEN} FSR_WATERMARK=1 %command%`]);
  assert.match(h.toasts.at(-1).body, /^Copied: /);
  sw('Add launch option automatically').onChange(true);
  await settle();
  h.respond('set_setting', { ok: false, error: 'The setting could not be saved (No space left on device).', state: state() });
  await settle();
  assert.match(h.toasts.at(-1).body, /could not be saved/);

  assert.ok(!button(tree, 'Add to Decky Launch Options'));
  h.window.hasDeckyLaunchOptions = true;
  button(h.render(), 'Add to Decky Launch Options').props.onClick();
  assert.equal(h.events.at(-1).type, 'dlo-add-launch-options');
  assert.deepEqual(h.events.at(-1).detail.map(o => [o.id, o.group, o.name, o.on, o.off, o.enableGlobally]), [
    ['fsr4-injector', 'FSR4 Injector', 'FSR4 Injector', TOKEN, '', false],
    ['fsr4-injector-watermark', 'FSR4 Injector', 'AMD FSR4 watermark', 'FSR_WATERMARK=1', '', false],
  ]);
});

test('the watermark switch follows the games that have it, not the setting alone', async () => {
  const sw = async (auto, watermark, over) => {
    const games = [{ ...game, enabled: true, managed_options: true, ...over }];
    const tree = await open(panel(), state({ settings: { auto_launch_options: auto, watermark }, games }));
    const { checked, disabled } = toggleOf(tree, "Show AMD's FSR4 watermark").props;
    return [!!checked, disabled];
  };
  assert.deepEqual(await sw(false, false, { watermark: true }), [true, false], 'taking it out failed: it can be tried again');
  assert.deepEqual(await sw(true, false, { watermark: true }), [true, false]);
  assert.deepEqual(await sw(false, true, { managed_options: false }), [false, true], 'no game has it');
  assert.deepEqual(await sw(true, true, {}), [true, false], 'the next game turned on gets it');
  assert.deepEqual(await sw(true, false, { watermark: true, missing: true }), [false, false], 'it can be turned on for the rest');
});

test('a game the watermark could not be changed in is named, not skipped silently', async () => {
  const h = panel();
  const games = [{ ...game, enabled: true, managed_options: true }];
  const tree = await open(h, state({ games }));
  toggleOf(tree, "Show AMD's FSR4 watermark").props.onChange(true);
  await settle();
  h.respond('set_setting', ok(state({ settings: { auto_launch_options: true, watermark: true }, games })));
  await settle();
  h.respond('apply_watermark', { ok: false, error: 'not managed', launch_options: DLO });
  await settle();
  assert.deepEqual([h.toasts.at(-1).title, h.toasts.at(-1).body], [game.name, 'not managed']);
  assert.deepEqual(h.applied, [], 'launch options stay as they were');
});

test('the AMD download polls only its progress and says why it failed', async () => {
  const h = panel();
  button(await open(h, state({ dll_ready: false })), 'Accept and download').props.onClick();
  await settle();
  assert.match(text(h.render()), /Downloading from AMD…/);
  const polls = h.calls.length;
  h.advance(500);
  await settle();
  assert.ok(pending(h, 'download_progress'));
  assert.equal(h.calls.slice(polls).filter(c => c.name === 'get_state').length, 0, 'no full state while it runs');
  h.respond('download_progress', { ok: true, download: { state: 'running', done: 20 * 2 ** 20, total: 43 * 2 ** 20, error: '' }, dll_ready: false });
  await settle();
  assert.equal(find(h.render(), 'Field', 'Downloading from AMD…').props.children.join(''), '20 MB / 43 MB');
  h.respond('download_dll', { ok: false, error: 'HTTP 503', state: state({ dll_ready: false, download: { state: 'error', done: 0, total: 1, error: 'HTTP 503' } }) });
  await settle();
  assert.deepEqual([h.toasts.at(-1).title, h.toasts.at(-1).body], ['FSR4 download failed', 'HTTP 503']);
  assert.match(text(h.render()), /Last attempt failed \| HTTP 503/);
});

test('a download the user cancelled gives the button back without a message', async () => {
  const h = panel();
  button(await open(h, state({ dll_ready: false })), 'Accept and download').props.onClick();
  await settle();
  button(h.render(), 'Cancel').props.onClick();
  await settle();
  h.respond('cancel_download', ok(state({ dll_ready: false, download: { state: 'running', done: 1, total: 2, error: '' } })));
  h.respond('download_dll', ok(state({ dll_ready: false })));
  await settle();
  const tree = h.render();
  assert.ok(button(tree, 'Accept and download'));
  assert.doesNotMatch(text(tree), /Last attempt failed/);
  assert.equal(h.toasts.length, 0);
});

test('a download that ended while the panel was reopened leaves the progress view', async () => {
  const h = panel();
  button(await open(h, state({ dll_ready: false })), 'Accept and download').props.onClick();
  await settle();
  h.remount();
  h.respond('get_state', ok(state({ dll_ready: false, download: { state: 'running', done: 1, total: 2, error: '' } })));
  await settle();
  h.render();
  h.advance(500);
  await settle();
  h.respond('download_progress', { ok: true, download: { state: 'done', done: 2, total: 2, error: '' }, dll_ready: true });
  await settle();
  assert.ok(pending(h, 'get_state'), 'the full state is fetched once the download is over');
  h.respond('get_state', ok(state()));
  await settle();
  assert.equal(find(h.render(), 'Field', 'AMD FSR4 DLL').props.children, 'Ready');
});

test('a download call that fails without a state gives the button back with the reason and stops polling', async () => {
  for (const reopened of [false, true]) {
    const h = panel();
    button(await open(h, state({ dll_ready: false })), 'Accept and download').props.onClick();
    await settle();
    h.render();
    if (reopened) {
      // what the backend said meanwhile stays: only the download is taken back
      h.remount();
      h.respond('get_state', ok(state({ dll_ready: false, games: [{ ...game, name: 'Newer game' }],
        download: { state: 'running', done: 1, total: 2, error: '' } })));
      await settle();
      h.render();
    }
    h.fail('download_dll');
    await settle();
    const tree = h.render();
    assert.ok(!button(tree, 'Cancel'));
    assert.ok(button(tree, 'Accept and download'));
    assert.match(text(tree), /Last attempt failed \| backend gone/);
    assert.deepEqual([h.toasts.at(-1).title, h.toasts.at(-1).body], ['FSR4 download failed', 'backend gone']);
    if (reopened) assert.match(text(tree), /Newer game/);
    const calls = h.calls.length;
    h.advance(2000);
    assert.equal(h.calls.length, calls, 'nothing is polled any more');
    assert.ok(button(h.remount(), 'Accept and download'), 'also after the panel is opened again');
  }
});

test('a failed download call does not undo a download the backend already reported as finished', async () => {
  const h = panel();
  button(await open(h, state({ dll_ready: false })), 'Accept and download').props.onClick();
  await settle();
  h.remount();
  h.respond('get_state', ok(state({ download: { state: 'done', done: 2, total: 2, error: '' } })));
  await settle();
  h.fail('download_dll');
  await settle();
  assert.equal(find(h.render(), 'Field', 'AMD FSR4 DLL').props.children, 'Ready');
  assert.doesNotMatch(text(h.render()), /Last attempt failed/);
});

test('a damaged manifest is shown and nothing can be turned on', async () => {
  const h = panel();
  const tree = await open(h, state({ error: 'The list of games set up is damaged, so no game can be changed.' }));
  assert.ok(findText(find(tree, 'Field', 'Games cannot be changed'), 'is damaged'));
  assert.ok(toggleOf(tree, 'Spider-Man').props.disabled);
  assert.ok(!button(tree, 'Turn on FSR4 in all games'));
});

test('the update channel chosen in About goes with every check and download', async () => {
  const h = panel();
  const newer = latest_version => ({ ok: true, current_version: '1.0.0', latest_version, update_available: true, download_available: true });
  const args = name => h.calls.filter(c => c.name === name).map(c => c.args);
  const tree = await open(h);
  h.respond('check_for_updates', newer('1.1.0'));
  await settle();
  find(tree, 'Field', 'About').props.onActivate();
  button(h.render(), 'Update to 1.1.0').props.onClick();
  h.respond('perform_update', { ok: false, error: 'The disk is full.' });
  await settle();
  find(h.render(), 'DropdownItem', 'Update channel').props.onChange({ data: 'beta' });
  h.respond('check_for_updates', newer('1.2.0-pre.1'));
  await settle();
  button(h.render(), 'Update to 1.2.0-pre.1').props.onClick();
  assert.deepEqual(args('check_for_updates'), [['stable'], ['beta']]);
  assert.deepEqual(args('perform_update'), [['1.1.0', 'stable'], ['1.2.0-pre.1', 'beta']]);
});

test('About is the last row; its page has the plugin facts and updates at the bottom', async () => {
  const h = panel();
  let tree = await open(h);
  h.respond('check_for_updates', { ok: false });  // the main page's own check
  await settle();
  assert.ok(!button(tree, 'Check for updates'), 'updates live on the About page');
  const about = all(tree).filter(n => n.type === 'Field').at(-1);
  assert.equal(about.props.label, 'About', 'About is the last row');
  assert.ok(findText(about, 'Version 1.0.0 · updates'));
  about.props.onActivate();
  tree = h.render();
  assert.match(text(tree), /Version 1\.0\.0 \| AMD's official FSR 4 upscaler/);
  assert.ok(findText(find(tree, 'Field', 'Author'), 'Rayek · GPL-3.0-or-later · github.com/Rayekkk/FSR4Injector'));
  assert.ok(!toggleOf(tree, 'Spider-Man'), 'the games stay on the main page');
  assert.deepEqual(all(tree).filter(n => n.type === 'PanelSection').map(n => n.props.title), ['About', 'FSR4 Injector', "Rayek's store", 'Updates']);
  assert.match(text(tree), /Installed version 1\.0\.0 \| Checked automatically once a day\./);

  button(tree, 'Check for updates').props.onClick();
  await settle();
  assert.ok(button(h.render(), 'Checking GitHub…').props.disabled);
  h.respond('check_for_updates', { ok: true, current_version: '1.0.0', latest_version: '1.1.0', update_available: true,
    download_available: true, size: 2 * 2 ** 20 });
  await settle();
  assert.match(text(h.render()), /Update available \| Version 1\.1\.0 \(2\.0 MB\)\./);
  button(h.render(), 'Update to 1.1.0').props.onClick();
  await settle();
  assert.deepEqual(h.respond('perform_update', { ok: true, path: '/home/deck/Downloads/FSR4Injector-1.1.0.zip', sha256: 'ab', plugin: 'X', version: '1.1.0' }).args, ['1.1.0', 'stable']);
  await settle();
  assert.ok(find(h.render(), 'Field', '1.1.0 downloaded'));
  assert.ok(findText(h.render(), '~/Downloads/FSR4Injector-1.1.0.zip'), 'the saved path is shown from the home folder');
  assert.ok(findText(h.render(), 'Your games stay set up.'));
  button(h.render(), 'Check for updates').props.onClick();
  await settle();
  h.respond('check_for_updates', { ok: false, current_version: '1.0.0', update_available: false, error: "GitHub's request limit was reached. Try again later." });
  await settle();
  assert.ok(findText(find(h.render(), 'Field', 'Could not complete'), 'request limit'), 'update errors are shown');
  assert.ok(find(h.render(), 'Field', '1.1.0 downloaded'), 'a failed check keeps the saved ZIP on screen');
  button(h.render(), 'Check for updates').props.onClick();
  await settle();
  h.respond('check_for_updates', { ok: true, current_version: '1.0.0', update_available: false, no_release: true,
    message: 'No release has been published yet (or the repository is private).' });
  await settle();
  assert.ok(find(h.render(), 'Field', 'No public release yet'));
  assert.ok(!findText(h.render(), 'Up to date'));

  button(h.render(), 'FSR4 Injector').props.onClick();  // ‹ FSR4 Injector
  assert.ok(toggleOf(h.render(), 'Spider-Man'), 'back on the main page');
});

test('GPU line: verified, beta, and a GPU AMD has no model for', async () => {
  let h = panel();
  let tree = await open(h);
  assert.match(text(tree), /RDNA 3\.5 GPU \| PCI 1002:150e\. AMD's FSR 4\.1\.2 picks its INT8 Lite model here\./);
  assert.doesNotMatch(text(tree), /Beta/);
  h = panel();
  tree = await open(h, state({ gpu: { ...gpu890, device: 0x163f, family: 144, rev: 1, arch: 'RDNA 2 APU (Van Gogh)', verified: false } }));
  assert.match(text(tree), /Beta \| FSR 4 is not tested on this GPU yet\. Report problems on GitHub\./);
  h = panel();
  tree = await open(h, state({ gpu: { ...gpu890, device: 0x15bf, family: 148, arch: 'RDNA 3 APU', model: null, model_name: '' } }));
  assert.match(text(tree), /GPU not supported \| AMD's FSR 4 has no model for this GPU \(RDNA 3 APU, PCI 1002:15bf\)/);
  assert.ok(toggleOf(tree, game.name).props.disabled, 'nothing can be turned on without a model');
  assert.ok(!button(tree, 'Turn on FSR4 in all games'));
});

test('without a GPU FSR 4 runs on, nothing asks to download AMD\'s library; one there or on its way is shown', async () => {
  const running = { state: 'running', done: 1, total: 2, error: '' };
  for (const gpu of [null, { ...gpu890, model: null, model_name: '' }]) {
    const tree = await open(panel(), state({ gpu, dll_ready: false }));
    assert.ok(!button(tree, 'Accept and download'));
    assert.ok(!find(tree, 'Field', 'AMD FSR4 DLL needed'));
    assert.ok(button(await open(panel(), state({ gpu, dll_ready: false, download: running })), 'Cancel'));
    assert.equal(find(await open(panel(), state({ gpu })), 'Field', 'AMD FSR4 DLL').props.children, 'Ready');
  }
  assert.ok(button(await open(panel(), state({ dll_ready: false })), 'Accept and download'));
});

test('"Tell me when FSR4 runs" is off by default and saves its setting', async () => {
  const h = panel();
  const tree = await open(h);
  const sw = toggleOf(tree, 'Tell me when FSR4 runs');
  assert.equal(sw.props.checked, false);
  sw.props.onChange(true);
  await settle();
  const on = { auto_launch_options: true, watermark: false, session_toast: true };
  assert.deepEqual(h.respond('set_setting', ok(state({ settings: on }))).args, ['session_toast', true]);
});

test('a watched session tells once when FSR4 runs; a game that ends first stops the checks', async () => {
  const h = panel();
  h.exports.default();
  h.respond('startup_notice', { ok: true, message: '' });
  h.steam.lifetime({ unAppID: 1817070, bRunning: true });
  await settle();
  h.respond('session_started', { ok: true, managed: true, watch: true });
  await settle();
  h.advance(4000);
  assert.deepEqual(h.respond('session_check', { ok: true, running: null }).args, [1817070]);
  await settle();
  h.advance(4000);
  h.respond('session_check', { ok: true, running: 'FSR 4.1.2 (INT8_LITE)' });
  await settle();
  assert.deepEqual([h.toasts.at(-1).title, h.toasts.at(-1).body], ['FSR4 active', 'FSR 4.1.2 (INT8_LITE) is running.']);
  h.advance(60000);
  assert.ok(!pending(h, 'session_check'), 'one toast, then no more checks');

  h.steam.lifetime({ unAppID: 2, bRunning: true });
  await settle();
  h.respond('session_started', { ok: true, managed: true, watch: true });
  await settle();
  h.steam.lifetime({ unAppID: 2, bRunning: false });
  await settle();
  h.respond('session_ended', { ok: true, managed: true, verdict: 'unused', reason: '' });
  h.advance(60000);
  assert.ok(!pending(h, 'session_check'), 'no checks after the game ended');

  h.steam.lifetime({ unAppID: 4, bRunning: true });
  await settle();
  h.respond('session_started', { ok: true, managed: true, watch: false });
  await settle();
  h.advance(60000);
  assert.ok(!pending(h, 'session_check'), 'the setting off: no checks');
  assert.equal(h.toasts.length, 1);
});

test('plugin load: SteamOS update notice, and a warning when a session ended without FSR4', async () => {
  const h = panel();
  const plugin = h.exports.default();
  assert.equal(plugin.name, 'FSR4 Injector');
  h.respond('startup_notice', { ok: true, message: 'SteamOS was updated (a → b).' });
  await settle();
  assert.equal(h.toasts.at(-1).body, 'SteamOS was updated (a → b).');
  h.steam.lifetime({ unAppID: 1817070, bRunning: true });
  await settle();
  h.respond('session_started', { ok: true, managed: true });
  h.steam.lifetime({ unAppID: 1817070, bRunning: false });
  await settle();
  const ended = h.respond('session_ended', { ok: true, managed: true, verdict: 'failed', reason: 'fell back to FSR3' });
  assert.deepEqual(ended.args, [1817070, DLO]);
  await settle();
  assert.deepEqual([h.toasts.at(-1).title, h.toasts.at(-1).body], ['FSR4 not active', 'fell back to FSR3']);
  h.steam.lifetime({ unAppID: 1817070, bRunning: false });
  await settle();
  h.fail('session_ended');  // a backend restarting: no toast, no unhandled rejection
  await settle();
  assert.equal(h.toasts.length, 2);
  h.steam.failRead = 1817070;
  h.steam.lifetime({ unAppID: 1817070, bRunning: false });
  await settle();
  assert.deepEqual(h.respond('session_ended', { ok: true }).args, [1817070, null], 'not read is not empty');
});

test('a Steam without the game start and end event loses only the session checks, not the panel', async () => {
  const h = panel();
  h.steamClient.GameSessions = undefined;
  const plugin = h.exports.default();
  assert.equal(plugin.name, 'FSR4 Injector');
  plugin.onDismount();
});
