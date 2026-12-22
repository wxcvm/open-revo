/** Local, opt-in temporary full-charge scheduler. No firmware calls here. */
const NIGHTS = new Set([0, 1, 2, 3, 4]);
const START = 22 * 60;
const END = 6 * 60;
export const FULL = Object.freeze({ enabled: 0, threshold1: 0, threshold2: 0 });

const key = (date) => [
  date.getFullYear(), String(date.getMonth() + 1).padStart(2, '0'),
  String(date.getDate()).padStart(2, '0'),
].join('-');

export function chargeSlot(date) {
  if (!(date instanceof Date) || !Number.isFinite(date.getTime())) return null;
  const minute = date.getHours() * 60 + date.getMinutes();
  if (minute >= START) return NIGHTS.has(date.getDay()) ? key(date) : null;
  if (minute >= END) return null;
  // Noon is a stable civil-date anchor across daylight-saving changes.
  const start = new Date(date.getFullYear(), date.getMonth(), date.getDate() - 1, 12);
  return NIGHTS.has(start.getDay()) ? key(start) : null;
}

export function nextChargeStart(date) {
  if (!(date instanceof Date) || !Number.isFinite(date.getTime())) return null;
  for (let offset = 0; offset < 8; offset++) {
    const start = new Date(date.getFullYear(), date.getMonth(), date.getDate() + offset, 22);
    if (NIGHTS.has(start.getDay()) && start.getTime() > date.getTime()) return start;
  }
  return null;
}

export function isCap(state) {
  return state?.enabled === 1 && Number.isInteger(state.threshold1) &&
    state.threshold1 >= 1 && state.threshold1 <= 99 && state.threshold2 === 100;
}

const same = (a, b) => a && b && a.enabled === b.enabled &&
  a.threshold1 === b.threshold1 && a.threshold2 === b.threshold2;
/** Persist the HOLD before manual IPC. A restart must never treat an
 * unresolved manual request as normal scheduled ownership. */
export function beginManualCharge(io, before) {
  if (!before.lease) return null;
  const journal = { ...before, lease: { ...before.lease, phase: 'manual' } };
  io.save(journal);
  if (JSON.stringify(io.load()) !== JSON.stringify(journal)) throw new Error('manual-journal-not-saved');
  return journal;
}

export function confirmManualCharge(current, before, journal, result, requested, expected) {
  if (!journal || JSON.stringify(current) !== JSON.stringify(journal)) return current;
  if (result?.applied === true && same(result.state, requested)) {
    return { ...current, lease: null, enabled: false };
  }
  // A verified failed write that left the exact scheduled state unchanged
  // can return ownership. Unknown results and older unresolved journals cannot.
  if (before.lease?.phase === 'owned' && result?.applied === false &&
      same(expected, FULL) && same(result.state, FULL)) return before;
  return current;
}
const validSlot = (value) => typeof value === 'string' && /^\d{4}-\d{2}-\d{2}$/.test(value);
export const DEFAULT_SCHEDULE = Object.freeze({ enabled: false, attemptedSlot: null, lease: null });

export function parseSchedule(value) {
  if (value === null) return { ...DEFAULT_SCHEDULE };
  const parsed = JSON.parse(value);
  if (typeof parsed?.enabled !== 'boolean' ||
      (parsed.attemptedSlot !== null && !validSlot(parsed.attemptedSlot)) ||
      (parsed.lease !== null && (!validSlot(parsed.lease?.slot) ||
        !['opening', 'owned', 'restoring', 'attention', 'manual'].includes(parsed.lease?.phase) ||
        !isCap(parsed.lease?.original)))) throw new Error('invalid-charge-schedule');
  return parsed;
}

/** Returns a named status; all hardware access goes through the injected, guarded adapter. */
export async function tickChargeSchedule(now, io) {
  let data = io.load();
  const slot = chargeSlot(now);
  const lease = data.lease;
  if (lease && lease.phase !== 'owned') return 'needs-review';
  if (!lease && !data.enabled) return 'off';
  if (!lease && (!slot || data.attemptedSlot === slot)) return 'waiting';
  const holding = lease && data.enabled && lease.slot === slot;

  const power = await io.readPower();
  if (power !== true) return 'waiting-ac';
  const state = await io.readState();
  if (state?.matched !== true || state.available !== true) return 'unavailable';
  // Do not overwrite changes made while the async reads were pending.
  if (JSON.stringify(data) !== JSON.stringify(io.load())) return 'changed';
  const save = (next) => { io.save(next); data = next; };

  if (lease) {
    if (!same(state, FULL)) {
      save({ ...data, lease: null });
      return 'external-change';
    }
    if (holding) return 'allowing-full';
    save({ ...data, lease: { ...lease, phase: 'restoring' } });
    let restored = false;
    try {
      const result = await io.apply(true, lease.original.threshold1, FULL);
      restored = result?.applied === true && same(result.state, lease.original);
    } catch { /* uncertain write; never replay automatically */ }
    save({ ...data, lease: restored ? null : { ...lease, phase: 'attention' } });
    return restored ? 'restored' : 'needs-review';
  }

  if (same(state, FULL)) return 'already-full-enabled';
  if (!isCap(state)) return 'unavailable';
  if (io.now && chargeSlot(io.now()) !== slot) return 'changed';
  const original = { enabled: state.enabled, threshold1: state.threshold1, threshold2: state.threshold2 };
  const attempt = { phase: 'opening', slot, original };
  save({ ...data, attemptedSlot: slot, lease: attempt });
  let applied = false;
  try {
    const result = await io.apply(false, 100, original);
    applied = result?.applied === true && same(result.state, FULL);
  } catch { /* uncertain write; preserve baseline for manual review */ }
  save({ ...data, lease: { ...attempt, phase: applied ? 'owned' : 'attention' } });
  return applied ? 'allowing-full' : 'needs-review';
}
