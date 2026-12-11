// Mirrors the serde types in src/lib.rs.
export type Action = "move" | "click" | "type" | "keepAwake";

export interface JobConfig {
  action: Action;
  /** milliseconds, at least 50 */
  intervalMs: number;
  /** null = run until stopped */
  count: number | null;
  keepDisplayOn?: boolean;
  /** type only: combos like "ctrl+shift+a"; empty/absent = random letter */
  keys?: string[];
  holdMs?: number;
}

export type JobEvent =
  | { kind: "started"; action: Action; intervalMs: number; count: number | null }
  | { kind: "performed"; iteration: number; count: number | null; detail: string }
  | { kind: "failed"; iteration: number; count: number | null; error: string }
  | { kind: "finished"; completed: number }
  | { kind: "stopped"; completed: number };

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
