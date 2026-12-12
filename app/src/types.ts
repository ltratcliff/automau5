// Mirrors the serde types in src/lib.rs.
export type Action = "move" | "click" | "type" | "keepAwake";

export interface JobConfig {
  action: Action;
  /** milliseconds, at least 50 */
  intervalMs: number;
  /** null = run until stopped */
  count: number | null;
  keepDisplayOn?: boolean;
  /** type only: combos like "ctrl+shift+a", pressed in order and repeated; empty/absent = random letter */
  keys?: string[];
  holdMs?: number;
  /** vary each wait by up to this many percent either way (0-90) */
  jitterPct?: number;
  /** move only: largest nudge in pixels per axis */
  moveRange?: number;
  /** safeguard: do nothing while the screen is locked */
  pauseWhenLocked?: boolean;
  /** safeguard: stop on battery below this percentage (1-99) */
  minBatteryPct?: number | null;
}

export type JobEvent =
  // nextMs: the wait before the next action (null after the last one).
  | { kind: "started"; action: Action; intervalMs: number; count: number | null; nextMs: number | null }
  | { kind: "performed"; iteration: number; count: number | null; detail: string; nextMs: number | null }
  | { kind: "failed"; iteration: number; count: number | null; error: string; nextMs: number | null }
  | { kind: "paused"; reason: string }
  | { kind: "resumed"; nextMs: number | null }
  | { kind: "finished"; completed: number }
  | { kind: "stopped"; completed: number }
  | { kind: "lowBattery"; completed: number; percent: number };

export interface ProStatus {
  unlocked: boolean;
  /** This build sells Pro (Microsoft Store / Mac App Store). */
  store: boolean;
  /** Localized price, e.g. "$4.99", if the store reported one. */
  price: string | null;
}

export interface PurchaseResult {
  outcome: "unlocked" | "cancelled" | "pending";
  status: ProStatus;
}
