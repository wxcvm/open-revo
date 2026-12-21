import test from 'node:test';
import assert from 'node:assert/strict';
import { chargeSlot, nextChargeStart, parseSchedule, tickChargeSchedule, DEFAULT_SCHEDULE, FULL } from '../src/chargeSchedule.mjs';

const at = (day, h, m = 0) => new Date(2026, 11, day, h, m);
const cap = { enabled:1, threshold1:80, threshold2:100 };
function rig(changes = {}) {
  let data = { ...DEFAULT_SCHEDULE, enabled:true, ...changes };
  let state = { ...cap, matched:true, available:true };
  let ac = true;
  const writes = [];
  const io = {
    load: () => data,
    save: (next) => { data = next; },
    readPower: async () => ac,
    readState: async () => state,
    apply: async (enabled, threshold, expected) => {
      assert.deepEqual(expected, { enabled:state.enabled, threshold1:state.threshold1, threshold2:state.threshold2 });
      writes.push({ enabled, threshold });
      const next = enabled ? {enabled:1,threshold1:threshold,threshold2:100} : FULL;
      state = {...state,...next};
      return {applied:true, state:next};
    },
  };
  return { io, writes, setAC: (x) => { ac = x; }, setState: (x) => { state = {...state,...x}; } };
}

test('Sunday through Thursday nights only, including cross-midnight and exact cutoffs', () => {
  assert.equal(chargeSlot(at(20,21,59)), null);
  assert.equal(chargeSlot(at(20,22)), '2026-12-20');
  assert.equal(chargeSlot(at(21,5,59)), '2026-12-20');
  assert.equal(chargeSlot(at(21,6)), null);
  for (const d of [21,22,23,24]) assert.equal(chargeSlot(at(d,22)), '2026-12-'+d);
  assert.equal(chargeSlot(at(25,5)), '2026-12-24');
  assert.equal(chargeSlot(at(25,22)), null);
  assert.equal(chargeSlot(at(26,22)), null);
  assert.equal(chargeSlot(at(27,2)), null);
  assert.equal(nextChargeStart(at(25,22)).getTime(), at(27,22).getTime());
  assert.equal(chargeSlot(new Date(NaN)), null);
});

test('opt-in must be explicit; closed or invalid schedules do not enable anything', async () => {
  const r = rig({ enabled:false });
  r.io.readPower = async () => { throw Error('unexpected poll'); };
  assert.equal(await tickChargeSchedule(at(21,22),r.io), 'off');
  assert.deepEqual(r.writes,[]);
  assert.deepEqual(parseSchedule(null), DEFAULT_SCHEDULE);
  assert.throws(() => parseSchedule('{"enabled":true}'), /invalid-charge-schedule/);
});

test('applies full charge exactly once in-window with AC, restores exact old cap', async () => {
  const r = rig();
  r.setAC(null);
  assert.equal(await tickChargeSchedule(at(21,22),r.io), 'waiting-ac');
  r.setAC(true);
  assert.equal(await tickChargeSchedule(at(21,22,1),r.io),'allowing-full');
  assert.equal(await tickChargeSchedule(at(22,0),r.io),'allowing-full');
  assert.deepEqual(r.writes,[{enabled:false,threshold:100}]);
  r.setAC(false);
  assert.equal(await tickChargeSchedule(at(22,6),r.io),'waiting-ac');
  r.setAC(true);
  assert.equal(await tickChargeSchedule(at(22,7),r.io),'restored');
  assert.deepEqual(r.writes,[{enabled:false,threshold:100},{enabled:true,threshold:80}]);
  assert.equal(r.io.load().lease,null);
});

test('disabling early restores a verified lease; outside/manual changes are not overwritten', async () => {
  const r = rig();
  await tickChargeSchedule(at(21,22),r.io);
  r.io.save({...r.io.load(),enabled:false});
  assert.equal(await tickChargeSchedule(at(21,23),r.io),'restored');
  const s = rig();
  await tickChargeSchedule(at(21,22),s.io);
  s.setState({ enabled:1,threshold1:60,threshold2:100 });
  assert.equal(await tickChargeSchedule(at(22,6),s.io),'external-change');
  assert.equal(s.writes.length,1);
});

test('write failure or interrupted intermediate receipt is not automatically replayed', async () => {
  const r = rig();
  let calls = 0;
  r.io.apply = async () => { calls++; throw Error('unconfirmed'); };
  assert.equal(await tickChargeSchedule(at(21,22),r.io),'needs-review');
  assert.equal(await tickChargeSchedule(at(21,23),r.io),'needs-review');
  assert.equal(calls,1);
  assert.deepEqual(parseSchedule(JSON.stringify(r.io.load())).lease.original,cap);
  r.io.save({...r.io.load(),lease:{...r.io.load().lease,phase:'opening'}});
  assert.equal(await tickChargeSchedule(at(22,6),r.io),'needs-review');
  assert.equal(calls,1);
});

test('does not take ownership of an already unrestricted or unsupported battery', async () => {
  const r = rig();
  r.setState(FULL);
  assert.equal(await tickChargeSchedule(at(21,22),r.io),'already-full-enabled');
  assert.equal(r.io.load().lease,null);
  r.setState({available:false});
  assert.equal(await tickChargeSchedule(at(21,22),r.io),'unavailable');
  assert.deepEqual(r.writes,[]);
});

test('aborts if opt-in changed while checking hardware', async () => {
  const r=rig();
  r.io.readPower=async()=>{r.io.save({...r.io.load(),enabled:false});return true;};
  assert.equal(await tickChargeSchedule(at(21,22),r.io),'changed');
  assert.deepEqual(r.writes,[]);
});

test('a delayed health check cannot start full charge after the window closes', async () => {
  const r=rig();
  r.io.now=()=>at(22,6);
  assert.equal(await tickChargeSchedule(at(22,5,59),r.io),'changed');
  assert.deepEqual(r.writes,[]);
});
