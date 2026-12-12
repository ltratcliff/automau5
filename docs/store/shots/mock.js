// Stand-in for the Tauri backend, for store screenshots. Plays a scripted
// job per ?scene=, with timers that headless Chrome fast-forwards.
(function () {
  const scene = new URLSearchParams(location.search).get("scene") || "hero";
  const callbacks = new Map();
  const listeners = {};
  let nextId = 1;
  const MIN = 60_000;
  const base = { interval: 60, unit: "sec", count: 60, forever: false, vary: false, pauseWhenLocked: false,
    batteryStop: false, batteryPct: 20, distance: "large", typeMode: "random", keys: [], holdMs: 100,
    awakeFor: 2, awakeUnit: "hour", awakeForever: false, keepDisplayOn: false };
  const moves = [[-214, -221], [187, -79], [-43, 63], [-80, 61], [96, 12], [-21, -88], [64, 47], [-73, 25], [38, -91], [-55, 70], [83, -14], [-12, 59]];
  const SCENES = {
    hero: {
      settings: { ...base, action: "move", distance: "medium", vary: true },
      play(t) {
        t(0, "job-event", { kind: "started", action: "move", intervalMs: MIN, count: 60, nextMs: MIN });
        t(0, "stop-hotkey", null);
        for (let i = 1; i <= 18; i++) {
          const [x, y] = moves[i % moves.length];
          t(i * MIN, "job-event", { kind: "performed", iteration: i, count: 60, detail: `Moved cursor by (${x}, ${y})`, nextMs: MIN });
        }
        return 18 * MIN + 19_000;
      },
    },
    awake: { settings: { ...base, action: "keepAwake", keepDisplayOn: true }, play: () => 0 },
    keys: {
      settings: { ...base, action: "type", typeMode: "keys", keys: ["f5", "ctrl+shift+a", "space"], interval: 30, count: 120 },
      play(t) {
        t(0, "job-event", { kind: "started", action: "type", intervalMs: 30_000, count: 120, nextMs: 30_000 });
        t(0, "stop-hotkey", null);
        const seq = ["f5", "ctrl+shift+a", "space", "f5", "ctrl+shift+a", "space", "f5", "ctrl+shift+a", "space"];
        seq.forEach((k, i) =>
          t((i + 1) * 30_000, "job-event", { kind: "performed", iteration: i + 1, count: 120, detail: `Pressed ${k} for 100 ms`, nextMs: 30_000 }));
        return seq.length * 30_000 + 12_000;
      },
    },
    safeguards: {
      settings: { ...base, action: "click", vary: true, forever: true, pauseWhenLocked: true, batteryStop: true },
      play(t) {
        t(0, "job-event", { kind: "started", action: "click", intervalMs: MIN, count: null, nextMs: MIN });
        t(0, "stop-hotkey", null);
        let at = 0, n = 0;
        for (let i = 0; i < 4; i++) { at += MIN; n++; t(at, "job-event", { kind: "performed", iteration: n, count: null, detail: "Clicked left button", nextMs: MIN }); }
        at += 20_000; t(at, "job-event", { kind: "paused", reason: "Screen locked" });
        at += 25 * MIN; t(at, "job-event", { kind: "resumed", nextMs: MIN });
        for (let i = 0; i < 3; i++) { at += MIN; n++; t(at, "job-event", { kind: "performed", iteration: n, count: null, detail: "Clicked left button", nextMs: MIN }); }
        at += 40_000; t(at, "job-event", { kind: "stopped", completed: n });
        return at + 1000;
      },
    },
  };
  const S = SCENES[scene];
  localStorage.setItem("automau5.settings", JSON.stringify(S.settings));

  function emit(event, payload) {
    for (const id of listeners[event] || []) callbacks.get(id)?.({ event, id, payload });
  }
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
  window.__TAURI_INTERNALS__ = {
    transformCallback(fn) { const id = nextId++; callbacks.set(id, fn); return id; },
    unregisterCallback(id) { callbacks.delete(id); },
    convertFileSrc: (p) => p,
    metadata: { currentWindow: { label: "main" }, currentWebview: { windowLabel: "main", label: "main" } },
    async invoke(cmd, args) {
      switch (cmd) {
        case "plugin:event|listen":
          (listeners[args.event] ||= []).push(args.handler);
          return args.handler;
        case "pro_status": return { unlocked: true, store: false, price: null };
        case "has_battery": return true;
        default: return null;
      }
    },
  };
  // Start once the app has subscribed.
  setTimeout(() => {
    const t = (at, event, payload) => setTimeout(() => emit(event, payload), at);
    S.play(t);
  }, 500);
})();
