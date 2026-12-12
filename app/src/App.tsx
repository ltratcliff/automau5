import { type ReactNode, useCallback, useEffect, useReducer, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { Action, JobConfig, JobEvent, ProStatus, PurchaseResult } from "./types";
import KeyPicker, { ProBadge, STOP_HOTKEY, formatCombo, isHoldValid, type TypeMode } from "./KeyPicker";

const ACTIONS: { id: Action; label: string; hint: string; icon: ReactNode }[] = [
  {
    id: "move",
    label: "Move",
    hint: "Nudge the cursor",
    icon: (
      <svg viewBox="0 0 24 24" aria-hidden="true">
        <path d="M12 2v20M2 12h20M12 2l-3 3M12 2l3 3M12 22l-3-3M12 22l3-3M2 12l3-3M2 12l3 3M22 12l-3-3M22 12l-3 3" />
      </svg>
    ),
  },
  {
    id: "click",
    label: "Click",
    hint: "Left click in place",
    icon: (
      <svg viewBox="0 0 24 24" aria-hidden="true">
        <path d="M5 3l6 16 2.5-6.5L20 10z" />
        <path d="M14 14l5 5" />
      </svg>
    ),
  },
  {
    id: "type",
    label: "Type",
    hint: "Random letter or your keys",
    icon: (
      <svg viewBox="0 0 24 24" aria-hidden="true">
        <rect x="2" y="6" width="20" height="12" rx="2" />
        <path d="M6 10h.01M10 10h.01M14 10h.01M18 10h.01M7 14h10" />
      </svg>
    ),
  },
  {
    id: "keepAwake",
    label: "Keep awake",
    hint: "Block sleep, no input",
    icon: (
      <svg viewBox="0 0 24 24" aria-hidden="true">
        <path d="M4 10h12v4a5 5 0 0 1-5 5H9a5 5 0 0 1-5-5z" />
        <path d="M16 11.5h1.5a2.5 2.5 0 0 1 0 5H16" />
        <path d="M8 3.5v3M12 3.5v3" />
      </svg>
    ),
  },
];

const VERB: Record<Action, string> = { move: "move", click: "click", type: "keypress", keepAwake: "check" };
const SETTINGS_KEY = "automau5.settings";
const MAX_LOG = 100;
/** How often a keep-awake job reports progress. */
const AWAKE_TICK_MS = 60_000;
/** Must match MIN_INTERVAL_MS in src/lib.rs. */
const MIN_INTERVAL_MS = 50;
const UNIT_MS = { ms: 1, sec: 1000, min: 60_000 } as const;
/** "Vary the timing": each wait is up to this much shorter or longer. */
const JITTER_PCT = 30;
/** Largest nudge per axis for each move distance, in pixels. */
const DISTANCE_PX = { small: 25, medium: 100, large: 250 } as const;
type Distance = keyof typeof DISTANCE_PX;

interface Settings {
  action: Action;
  // Move / click / type
  interval: number;
  unit: keyof typeof UNIT_MS;
  count: number;
  forever: boolean;
  vary: boolean;
  // Safeguards (every action)
  pauseWhenLocked: boolean;
  batteryStop: boolean;
  batteryPct: number;
  // Move
  distance: Distance;
  // Type
  typeMode: TypeMode;
  keys: string[];
  holdMs: number;
  // Keep awake
  awakeFor: number;
  awakeUnit: "min" | "hour";
  awakeForever: boolean;
  keepDisplayOn: boolean;
}

const DEFAULT_SETTINGS: Settings = {
  action: "move",
  interval: 60,
  unit: "sec",
  count: 60,
  forever: false,
  vary: false,
  pauseWhenLocked: false,
  batteryStop: false,
  batteryPct: 20,
  distance: "large",
  typeMode: "random",
  keys: [],
  holdMs: 100,
  awakeFor: 2,
  awakeUnit: "hour",
  awakeForever: false,
  keepDisplayOn: false,
};

function loadSettings(): Settings {
  try {
    const raw = localStorage.getItem(SETTINGS_KEY);
    if (raw) {
      const saved = { ...DEFAULT_SETTINGS, ...JSON.parse(raw) };
      if (ACTIONS.some((a) => a.id === saved.action)) return saved;
    }
  } catch {
    /* storage unavailable or corrupt */
  }
  return DEFAULT_SETTINGS;
}

function toConfig(s: Settings, hasBattery: boolean): JobConfig {
  const safeguards = {
    ...(s.pauseWhenLocked && { pauseWhenLocked: true }),
    ...(s.batteryStop && hasBattery && { minBatteryPct: s.batteryPct }),
  };
  if (s.action === "keepAwake") {
    return {
      action: s.action,
      intervalMs: AWAKE_TICK_MS,
      count: s.awakeForever ? null : Math.round(s.awakeFor * (s.awakeUnit === "hour" ? 60 : 1)),
      keepDisplayOn: s.keepDisplayOn,
      ...safeguards,
    };
  }
  const useKeys = s.action === "type" && s.typeMode === "keys";
  return {
    ...safeguards,
    action: s.action,
    intervalMs: Math.round(s.interval * UNIT_MS[s.unit]),
    count: s.forever ? null : s.count,
    ...(s.vary && { jitterPct: JITTER_PCT }),
    ...(s.action === "move" && { moveRange: DISTANCE_PX[s.distance] }),
    ...(useKeys && { keys: s.keys, holdMs: s.holdMs }),
  };
}

function validationError(s: Settings, c: JobConfig): string | null {
  if (!(c.intervalMs >= MIN_INTERVAL_MS)) {
    return `Interval must be at least ${MIN_INTERVAL_MS} ms.`;
  }
  if (c.count !== null && !(Number.isInteger(c.count) && c.count >= 1)) {
    return "Values must be at least 1.";
  }
  if (s.action === "type" && s.typeMode === "keys") {
    if (s.keys.length === 0) return "Record at least one key.";
    if (!isHoldValid(s.holdMs)) return "Hold must be 0–600000 ms.";
  }
  const pct = c.minBatteryPct;
  if (pct != null && !(Number.isInteger(pct) && pct >= 1 && pct <= 99)) {
    return "Battery level must be 1–99%.";
  }
  return null;
}

/** Why a job needs Pro, or null. Mirrors required_for in src-tauri/src/pro.rs. */
function proRequirement(c: JobConfig): string | null {
  if (c.keys?.length) return "Specific keys need Automau5 Pro.";
  if (c.action !== "keepAwake" && c.intervalMs < 1000) return "Intervals under 1 second need Automau5 Pro.";
  if (c.pauseWhenLocked || c.minBatteryPct != null) return "Safeguards need Automau5 Pro.";
  return null;
}

interface LogEntry {
  id: number;
  time: Date;
  text: string;
  error?: boolean;
}

interface JobState {
  status: "idle" | "starting" | "running" | "stopping";
  config: JobConfig | null;
  done: number;
  startedAt: number | null;
  nextAt: number | null;
  log: LogEntry[];
  /** A safeguard paused the job (screen locked). */
  paused: boolean;
  error: string | null;
  /** Stop hotkey: unknown until reported, then active or why it isn't. */
  hotkey: { active: true } | { active: false; error: string } | null;
}

type Msg =
  | { type: "event"; event: JobEvent }
  | { type: "start"; config: JobConfig }
  | { type: "startFailed"; error: string }
  | { type: "stop" }
  | { type: "restore"; config: JobConfig }
  | { type: "dismiss" }
  | { type: "clearLog" }
  | { type: "hotkey"; error: string | null };

let logId = 0;
function addLog(log: LogEntry[], text: string, error = false): LogEntry[] {
  return [{ id: logId++, time: new Date(), text, error }, ...log].slice(0, MAX_LOG);
}

function startedText(c: JobConfig): string {
  if (c.action === "keepAwake") {
    const span = c.count === null ? "until stopped" : `for ${formatDuration((c.count * c.intervalMs) / 1000)}`;
    return `Keeping awake ${span}${c.keepDisplayOn ? " (display on)" : ""}`;
  }
  const what = c.keys?.length
    ? c.keys.length === 1
      ? formatCombo(c.keys[0])
      : `keys in order (${c.keys.map(formatCombo).join(", ")})`
    : c.action;
  const vary = c.jitterPct ? ` ±${c.jitterPct}%` : "";
  return `Started: ${c.count ?? "∞"} × ${what} every ${formatInterval(c.intervalMs)}${vary}`;
}

function progressText(iteration: number, count: number | null): string {
  return count === null ? `#${iteration}` : `${iteration}/${count}`;
}

function reducer(s: JobState, m: Msg): JobState {
  const now = Date.now();
  switch (m.type) {
    case "start":
      // Remember the full config: events don't carry keepDisplayOn.
      return { ...s, status: "starting", config: m.config, error: null, hotkey: null, paused: false };
    case "startFailed":
      return { ...s, status: "idle", error: m.error };
    case "stop":
      return { ...s, status: "stopping" };
    case "dismiss":
      return { ...s, error: null };
    case "clearLog":
      return { ...s, log: [] };
    case "hotkey":
      return { ...s, hotkey: m.error === null ? { active: true } : { active: false, error: m.error } };
    case "restore":
      return { ...s, status: "running", config: m.config, startedAt: null, nextAt: null, hotkey: null };
    case "event": {
      const e = m.event;
      switch (e.kind) {
        case "started": {
          const config: JobConfig = {
            ...s.config,
            action: e.action,
            intervalMs: e.intervalMs,
            count: e.count,
          };
          return {
            ...s,
            status: s.status === "stopping" ? "stopping" : "running",
            config,
            done: 0,
            startedAt: now,
            nextAt: e.nextMs === null ? null : now + e.nextMs,
            log: addLog(s.log, startedText(config)),
          };
        }
        case "performed":
        case "failed": {
          const quiet = e.kind === "performed" && s.config?.action === "keepAwake";
          return {
            ...s,
            done: e.iteration,
            nextAt: e.nextMs === null ? null : now + e.nextMs,
            log: quiet
              ? s.log
              : e.kind === "performed"
                ? addLog(s.log, `${progressText(e.iteration, e.count)} · ${e.detail}`)
                : addLog(s.log, `${progressText(e.iteration, e.count)} · ${e.error}`, true),
          };
        }
        case "finished":
          return {
            ...s,
            status: "idle",
            nextAt: null,
            log: addLog(s.log, s.config?.action === "keepAwake" ? "Keep awake finished" : `Finished all ${e.completed}`),
          };
        case "paused":
          return { ...s, paused: true, nextAt: null, log: addLog(s.log, `Paused: ${e.reason.toLowerCase()}`) };
        case "resumed":
          return {
            ...s,
            paused: false,
            nextAt: e.nextMs === null ? s.nextAt : now + e.nextMs,
            log: addLog(s.log, "Resumed"),
          };
        case "lowBattery":
          return {
            ...s,
            status: "idle",
            nextAt: null,
            paused: false,
            log: addLog(s.log, `Stopped: battery at ${e.percent}%`, true),
          };
        case "stopped":
          return {
            ...s,
            status: "idle",
            nextAt: null,
            paused: false,
            log: addLog(
              s.log,
              s.config?.action === "keepAwake" || s.config?.count === null
                ? `Stopped after ${formatDuration(s.startedAt ? (now - s.startedAt) / 1000 : 0)}`
                : `Stopped after ${e.completed}`,
            ),
          };
      }
    }
  }
}

/** "250 ms", "1.5 s", "2 min" */
function formatInterval(ms: number): string {
  if (ms < 1000) return `${Math.round(ms)} ms`;
  if (ms < 60_000 && ms % 1000 !== 0) return `${(ms / 1000).toFixed(1)} s`;
  return formatDuration(ms / 1000);
}

function formatDuration(totalSecs: number): string {
  const s = Math.max(0, Math.round(totalSecs));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const sec = s % 60;
  if (h) return m ? `${h} h ${m} min` : `${h} h`;
  if (m) return sec ? `${m} min ${sec} s` : `${m} min`;
  return `${sec} s`;
}

function formatClock(ms: number): string {
  const s = Math.max(0, Math.ceil(ms / 1000));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const sec = String(s % 60).padStart(2, "0");
  return h ? `${h}:${String(m).padStart(2, "0")}:${sec}` : `${m}:${sec}`;
}

function endTime(secsFromNow: number): string {
  return new Date(Date.now() + secsFromNow * 1000).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
}

const isMac = navigator.userAgent.includes("Mac");

export default function App() {
  const [settings, setSettings] = useState<Settings>(loadSettings);
  const [job, dispatch] = useReducer(reducer, {
    status: "idle",
    config: null,
    done: 0,
    startedAt: null,
    nextAt: null,
    log: [],
    paused: false,
    error: null,
    hotkey: null,
  });
  const [hasBattery, setHasBattery] = useState(false);
  const [now, setNow] = useState(Date.now());
  const [pro, setPro] = useState<ProStatus | null>(null);
  const [proBusy, setProBusy] = useState<"buy" | "restore" | null>(null);
  const [proMessage, setProMessage] = useState<{ text: string; error: boolean } | null>(null);

  const busy = job.status !== "idle";
  const keepAwake = settings.action === "keepAwake";
  const draft = toConfig(settings, hasBattery);
  const invalid = validationError(settings, draft);
  const valid = invalid === null;
  // Until the first answer, assume unlocked; start_job still enforces it.
  const locked = pro !== null && pro.store && !pro.unlocked;
  const needsPro = locked && valid ? proRequirement(draft) : null;

  useEffect(() => {
    try {
      localStorage.setItem(SETTINGS_KEY, JSON.stringify(settings));
    } catch {
      /* ignore */
    }
  }, [settings]);

  useEffect(() => {
    let cancelled = false;
    const unlisteners: (() => void)[] = [];
    const keep = (fn: () => void) => (cancelled ? fn() : unlisteners.push(fn));
    listen<JobEvent>("job-event", (e) => dispatch({ type: "event", event: e.payload })).then(keep);
    listen<string | null>("stop-hotkey", (e) => dispatch({ type: "hotkey", error: e.payload })).then(keep);
    listen<ProStatus>("pro-changed", (e) => {
      setPro((p) => ({ ...e.payload, price: e.payload.price ?? p?.price ?? null }));
      if (e.payload.unlocked) setProMessage({ text: "Automau5 Pro is unlocked. Thanks!", error: false });
    }).then(keep);
    invoke<ProStatus>("pro_status")
      .then((status) => !cancelled && setPro(status))
      // The store couldn't be reached: stay on the free tier, still sellable.
      .catch(() => !cancelled && setPro({ unlocked: false, store: true, price: null }));
    invoke<boolean>("has_battery").then((has) => !cancelled && setHasBattery(has));
    invoke<JobConfig | null>("job_status").then((config) => {
      if (!cancelled && config) {
        dispatch({ type: "restore", config });
        setSettings((s) => ({ ...s, action: config.action }));
      }
    });
    return () => {
      cancelled = true;
      unlisteners.forEach((fn) => fn());
    };
  }, []);

  useEffect(() => {
    if (!busy) return;
    const t = setInterval(() => setNow(Date.now()), 250);
    return () => clearInterval(t);
  }, [busy]);

  async function start(fromTray = false) {
    if (fromTray && (!valid || needsPro)) {
      // The summary under the settings says why; show it.
      invoke("show_window");
      return;
    }
    dispatch({ type: "start", config: draft });
    try {
      await invoke("start_job", { config: draft });
    } catch (err) {
      dispatch({ type: "startFailed", error: String(err) });
      if (fromTray) invoke("show_window");
    }
  }

  // "Start" in the tray menu: start with whatever the window shows now.
  const startRef = useRef(start);
  startRef.current = start;
  useEffect(() => {
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    listen("tray-start", () => startRef.current(true)).then((fn) => (cancelled ? fn() : (unlisten = fn)));
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, []);

  async function stop() {
    dispatch({ type: "stop" });
    await invoke("stop_job");
  }

  async function buyPro() {
    setProBusy("buy");
    setProMessage(null);
    try {
      const result = await invoke<PurchaseResult>("buy_pro");
      setPro((p) => ({ ...result.status, price: result.status.price ?? p?.price ?? null }));
      if (result.outcome === "unlocked") setProMessage({ text: "Automau5 Pro is unlocked. Thanks!", error: false });
      if (result.outcome === "pending")
        setProMessage({ text: "Purchase pending approval. Pro unlocks as soon as it's approved.", error: false });
    } catch (err) {
      setProMessage({ text: String(err), error: true });
    } finally {
      setProBusy(null);
    }
  }

  async function restorePro() {
    setProBusy("restore");
    setProMessage(null);
    try {
      const status = await invoke<ProStatus>("restore_pro");
      setPro((p) => ({ ...status, price: status.price ?? p?.price ?? null }));
      setProMessage(
        status.unlocked
          ? { text: "Automau5 Pro is unlocked.", error: false }
          : { text: "No previous Pro purchase found for this account.", error: false },
      );
    } catch (err) {
      setProMessage({ text: String(err), error: true });
    } finally {
      setProBusy(null);
    }
  }

  const unlockLabel =
    proBusy === "buy" ? "Opening the store…" : `Unlock Pro${pro?.price ? ` · ${pro.price}` : ""}`;

  const update = <K extends keyof Settings>(key: K, value: Settings[K]) =>
    setSettings((s) => ({ ...s, [key]: value }));
  const patchSettings = useCallback((patch: Partial<Settings>) => setSettings((s) => ({ ...s, ...patch })), []);

  const running = busy ? job.config : null;
  // Time until the next tick, plus a full interval for each one after it.
  const remainingSecs =
    running && running.count !== null
      ? job.nextAt
        ? (job.nextAt - now) / 1000 + ((running.count - job.done - 1) * running.intervalMs) / 1000
        : ((running.count - job.done) * running.intervalMs) / 1000
      : null;
  const draftTotal = draft.count === null ? null : (draft.count * draft.intervalMs) / 1000;

  let summary: ReactNode;
  if (!valid) {
    summary = <span className="invalid">{invalid}</span>;
  } else if (needsPro && !running) {
    summary = <span className="pro-note">{needsPro}</span>;
  } else if (running) {
    summary = remainingSecs !== null ? `About ${formatDuration(remainingSecs)} left` : "Runs until you press Stop";
  } else if (draftTotal === null) {
    summary = keepAwake ? "Prevents sleep until you press Stop" : "Runs until you press Stop";
  } else {
    const about = draft.jitterPct ? "about " : "";
    summary = `${keepAwake ? "Prevents sleep for" : "Runs for"} ${about}${formatDuration(draftTotal)} · until about ${endTime(draftTotal)}`;
  }

  let statusLeft = "";
  let statusRight = "";
  if (running) {
    if (running.action === "keepAwake") {
      statusLeft = running.keepDisplayOn ? "Awake · display on" : "Awake";
      statusRight =
        remainingSecs !== null
          ? `Ends in ${formatClock(remainingSecs * 1000)}`
          : job.startedAt
            ? `On for ${formatClock(now - job.startedAt)}`
            : "";
    } else {
      statusLeft = running.count === null ? `${job.done} done` : `${job.done} of ${running.count}`;
      // Below a second a countdown just flickers; show the rate instead.
      statusRight =
        running.intervalMs < 1000
          ? `${Math.round(1000 / running.intervalMs)} per second`
          : job.nextAt
            ? `Next ${VERB[running.action]} in ${formatClock(job.nextAt - now)}`
            : "";
    }
    if (job.paused) statusRight = "Paused · screen locked";
    if (job.status === "starting") statusRight = "Starting…";
    if (job.status === "stopping") statusRight = "Stopping…";
  }

  return (
    <main>
      <header>
        <h1>
          Automau5
          {pro?.store && pro.unlocked && <span className="pro-badge">Pro</span>}
        </h1>
        <p>Move, click, type, or just stay awake.</p>
      </header>

      {job.error && (
        <div className="banner" role="alert">
          <div>
            <strong>Couldn't start.</strong> {job.error}
            {isMac && !keepAwake && (
              <p>
                Allow Automau5 in System Settings → Privacy &amp; Security → Accessibility, then press
                Start again. Keep awake works without it.
              </p>
            )}
          </div>
          <button className="ghost" onClick={() => dispatch({ type: "dismiss" })} aria-label="Dismiss">
            ×
          </button>
        </div>
      )}

      <section className="card">
        <div className="actions" role="radiogroup" aria-label="Action">
          {ACTIONS.map((a) => (
            <button
              key={a.id}
              role="radio"
              aria-checked={settings.action === a.id}
              className={settings.action === a.id ? "action selected" : "action"}
              disabled={busy}
              onClick={() => update("action", a.id)}
            >
              {a.icon}
              <span className="label">{a.label}</span>
              <span className="hint">{a.hint}</span>
            </button>
          ))}
        </div>

        {keepAwake ? (
          <>
            <div className="fields">
              <label>
                <span>For</span>
                <div className="combo">
                  <input
                    type="number"
                    min={1}
                    value={settings.awakeFor}
                    disabled={busy || settings.awakeForever}
                    onChange={(e) => update("awakeFor", e.target.valueAsNumber || 0)}
                  />
                  <select
                    value={settings.awakeUnit}
                    disabled={busy || settings.awakeForever}
                    onChange={(e) => update("awakeUnit", e.target.value as Settings["awakeUnit"])}
                  >
                    <option value="min">minutes</option>
                    <option value="hour">hours</option>
                  </select>
                </div>
              </label>
            </div>
            <div className="checks">
              <label className="check">
                <input
                  type="checkbox"
                  checked={settings.awakeForever}
                  disabled={busy}
                  onChange={(e) => update("awakeForever", e.target.checked)}
                />
                Until I stop it
              </label>
              <label className="check">
                <input
                  type="checkbox"
                  checked={settings.keepDisplayOn}
                  disabled={busy}
                  onChange={(e) => update("keepDisplayOn", e.target.checked)}
                />
                Keep display on
              </label>
            </div>
          </>
        ) : (
          <>
            {settings.action === "move" && (
              <div className="distance">
                <span id="distance-label">Distance</span>
                <div className="segmented three" role="radiogroup" aria-labelledby="distance-label">
                  {(Object.keys(DISTANCE_PX) as Distance[]).map((d) => (
                    <button
                      key={d}
                      role="radio"
                      aria-checked={settings.distance === d}
                      className={settings.distance === d ? "selected" : undefined}
                      disabled={busy}
                      title={`Up to ${DISTANCE_PX[d]} pixels each way`}
                      onClick={() => update("distance", d)}
                    >
                      {d[0].toUpperCase() + d.slice(1)}
                    </button>
                  ))}
                </div>
              </div>
            )}
            {settings.action === "type" && (
              <KeyPicker
                mode={settings.typeMode}
                keys={settings.keys}
                holdMs={settings.holdMs}
                disabled={busy}
                proBadge={locked}
                onChange={patchSettings}
              />
            )}
            <div className="fields">
              <label>
                <span>Every</span>
                <div className="combo">
                  <input
                    type="number"
                    min={1}
                    value={settings.interval}
                    disabled={busy}
                    onChange={(e) => update("interval", e.target.valueAsNumber || 0)}
                  />
                  <select
                    value={settings.unit}
                    disabled={busy}
                    onChange={(e) => update("unit", e.target.value as Settings["unit"])}
                  >
                    <option value="ms">milliseconds{locked ? " (Pro)" : ""}</option>
                    <option value="sec">seconds</option>
                    <option value="min">minutes</option>
                  </select>
                </div>
              </label>
              <label>
                <span>Times</span>
                <input
                  type="number"
                  min={1}
                  step={1}
                  value={settings.count}
                  disabled={busy || settings.forever}
                  onChange={(e) => update("count", e.target.valueAsNumber || 0)}
                />
              </label>
            </div>
            <div className="checks">
              <label className="check">
                <input
                  type="checkbox"
                  checked={settings.forever}
                  disabled={busy}
                  onChange={(e) => update("forever", e.target.checked)}
                />
                Until I stop it
              </label>
              <label className="check" title={`Each wait is up to ${JITTER_PCT}% shorter or longer`}>
                <input
                  type="checkbox"
                  checked={settings.vary}
                  disabled={busy}
                  onChange={(e) => update("vary", e.target.checked)}
                />
                Vary the timing
              </label>
            </div>
          </>
        )}

        <fieldset className="safeguards" disabled={busy}>
          <legend>
            Safeguards
            {locked && <ProBadge />}
          </legend>
          <label className="check">
            <input
              type="checkbox"
              checked={settings.pauseWhenLocked}
              onChange={(e) => update("pauseWhenLocked", e.target.checked)}
            />
            {keepAwake ? "Let it sleep while the screen is locked" : "Pause while the screen is locked"}
          </label>
          {hasBattery && (
            <div className="battery-row">
              <label className="check">
                <input
                  type="checkbox"
                  checked={settings.batteryStop}
                  onChange={(e) => update("batteryStop", e.target.checked)}
                />
                Stop on battery below
              </label>
              <input
                type="number"
                className="pct"
                min={1}
                max={99}
                aria-label="Battery percentage"
                value={settings.batteryPct}
                disabled={!settings.batteryStop}
                onChange={(e) => update("batteryPct", e.target.valueAsNumber || 0)}
              />
              <span>%</span>
            </div>
          )}
        </fieldset>

        <p className="summary">{summary}</p>

        {busy ? (
          <button className="primary stop" onClick={stop} disabled={job.status === "stopping"}>
            {job.status === "stopping" ? "Stopping…" : "Stop"}
          </button>
        ) : needsPro ? (
          <button className="primary" onClick={buyPro} disabled={proBusy !== null}>
            {unlockLabel}
          </button>
        ) : (
          <button className="primary" onClick={() => start()} disabled={!valid}>
            Start
          </button>
        )}
      </section>

      {running && (
        <section className="card status" aria-live="polite">
          <div className="status-row">
            <span>{statusLeft}</span>
            <span>{statusRight}</span>
          </div>
          {running.count !== null ? (
            <div
              className="bar"
              role="progressbar"
              aria-valuemin={0}
              aria-valuemax={running.count}
              aria-valuenow={job.done}
            >
              <div style={{ width: `${(job.done / running.count) * 100}%` }} />
            </div>
          ) : (
            <div className="bar indeterminate" aria-hidden="true">
              <div />
            </div>
          )}
          {job.hotkey &&
            (job.hotkey.active ? (
              <p className="hotkey-hint">
                Press <kbd>{formatCombo(STOP_HOTKEY)}</kbd> anywhere to stop
              </p>
            ) : (
              <p className="hotkey-hint unavailable" title={job.hotkey.error}>
                Stop hotkey unavailable. Use the Stop button.
              </p>
            ))}
        </section>
      )}

      {(locked || proMessage) && (
        <section className={proMessage?.error ? "pro-bar error" : "pro-bar"} aria-live="polite">
          {proMessage ? (
            <p>{proMessage.text}</p>
          ) : (
            <p>
              <strong>Automau5 Pro</strong> adds specific keys, sub-second intervals and safeguards. One-time
              purchase.
            </p>
          )}
          <div className="pro-actions">
            {locked && (
              <>
                <button className="link" onClick={restorePro} disabled={proBusy !== null}>
                  {proBusy === "restore" ? "Restoring…" : "Restore purchase"}
                </button>
                {!needsPro && (
                  <button className="secondary" onClick={buyPro} disabled={proBusy !== null}>
                    {unlockLabel}
                  </button>
                )}
              </>
            )}
            {proMessage && (
              <button className="ghost" onClick={() => setProMessage(null)} aria-label="Dismiss">
                ×
              </button>
            )}
          </div>
        </section>
      )}

      <section className="log">
        <h2>Activity</h2>
        <div className="terminal">
          <div className="prompt">
            <span aria-hidden="true">
              &gt; <span className="cursor" />
            </span>
            {job.log.length > 0 && (
              <button className="clear" onClick={() => dispatch({ type: "clearLog" })} aria-label="Clear activity">
                clear
              </button>
            )}
          </div>
          {job.log.length === 0 ? (
            <p className="empty">
              {keepAwake
                ? "Keeps your computer from going to sleep using the system's power settings. It generates no input and needs no special permissions."
                : "Nothing yet. Press Start and the first action happens after one interval."}
            </p>
          ) : (
            <ol>
              {job.log.map((l) => (
                <li key={l.id} className={l.error ? "error" : undefined}>
                  <time>{l.time.toLocaleTimeString()}</time>
                  <span>{l.text}</span>
                </li>
              ))}
            </ol>
          )}
        </div>
      </section>
    </main>
  );
}
