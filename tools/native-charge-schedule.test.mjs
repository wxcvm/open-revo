import test from 'node:test';
import assert from 'node:assert/strict';
import { beginManualCharge, confirmManualCharge, chargeSlot, nextChargeStart, parseSchedule, tickChargeSchedule, DEFAULT_SCHEDULE, FULL } from '../src/chargeSchedule.mjs';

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

test('verified lease survives close/relaunch and restores the exact persisted cap', async () => {
  const opening=rig();
  opening.setState({ threshold1:67 });
  assert.equal(await tickChargeSchedule(at(24,22,8),opening.io),'allowing-full');
  const serialized = JSON.stringify(opening.io.load());
  assert.equal(parseSchedule(serialized).lease.original.threshold1,67);
  // Nothing runs while the app is closed; this models a fresh process reading disk.
  const reboot=rig(parseSchedule(serialized));
  reboot.setState(FULL);
  assert.equal(await tickChargeSchedule(at(25,3),reboot.io),'allowing-full');
  assert.deepEqual(reboot.writes,[]);
  assert.equal(await tickChargeSchedule(at(25,8),reboot.io),'restored');
  assert.deepEqual(reboot.writes,[{enabled:true,threshold:67}]);
  assert.equal(reboot.io.load().lease,null);
});

test('fresh process preserves a deliberate later cap and does not take over again that night', async () => {
  const first=rig();
  await tickChargeSchedule(at(21,22),first.io);
  const restarted=rig(parseSchedule(JSON.stringify(first.io.load())));
  restarted.setState({ enabled:1,threshold1:73,threshold2:100 });
  assert.equal(await tickChargeSchedule(at(22,6),restarted.io),'external-change');
  assert.equal(await tickChargeSchedule(at(21,23),restarted.io),'waiting');
  assert.deepEqual(restarted.writes,[]);
});

test('explicit battery power and nonmatching hardware both fail closed', async () => {
  const r=rig();
  r.setAC(false);
  assert.equal(await tickChargeSchedule(at(21,22),r.io),'waiting-ac');
  r.setAC(true);
  r.setState({ matched:false, available:true });
  assert.equal(await tickChargeSchedule(at(21,22),r.io),'unavailable');
  assert.deepEqual(r.writes,[]);
});

test('weekly wall-clock start stays at local 22:00 across a DST transition', () => {
  const friday=new Date(2026,2,6,22,0);
  const sunday=nextChargeStart(friday);
  assert.equal(sunday.getDay(),0);
  assert.equal(sunday.getHours(),22);
  assert.equal(sunday.getMinutes(),0);
  if (process.env.TZ === 'America/New_York') {
    assert.equal((sunday-friday)/3_600_000,47);
  }
  assert.equal(chargeSlot(new Date(2026,2,9,5,59)), '2026-03-08');
  assert.equal(chargeSlot(new Date(2026,2,9,6)), null);
});

test('failed manual pre-persist never enters IPC', async () => {
  const r=rig();
  await tickChargeSchedule(at(21,22),r.io);
  const before=r.io.load();
  let manualWrites=0;
  assert.throws(() => {
    beginManualCharge({...r.io, save:()=>{ throw Error('storage'); }}, before);
    manualWrites++;
  }, /storage/);
  assert.equal(manualWrites,0);
  assert.equal(r.io.load(),before);
});

test('confirmed manual FULL with failed final persistence survives restart without restore', async () => {
  const r=rig();
  await tickChargeSchedule(at(21,22),r.io);
  const before=r.io.load(), journal=beginManualCharge(r.io,before);
  const result=await r.io.apply(false,100,FULL);
  const next=confirmManualCharge(r.io.load(),before,journal,result,FULL,FULL);
  assert.equal(next.lease,null);
  assert.equal(next.enabled,false);
  const failSave=()=>{throw Error('storage');};
  assert.throws(()=>failSave(next),/storage/);
  const reloaded=parseSchedule(JSON.stringify(r.io.load()));
  assert.equal(reloaded.lease.phase,'manual');
  assert.equal(await tickChargeSchedule(at(22,6),{...r.io,load:()=>reloaded}), 'needs-review');
  assert.equal(r.writes.length,2);
});

test('verified failed manual attempt restores ownership; unknown does not', async () => {
  const r=rig();
  await tickChargeSchedule(at(21,22),r.io);
  const before=r.io.load(), journal=beginManualCharge(r.io,before);
  const requested={enabled:1,threshold1:73,threshold2:100};
  assert.equal(confirmManualCharge(journal,before,journal,undefined,requested,FULL),journal);
  assert.equal(confirmManualCharge(journal,before,journal,{applied:true,state:FULL},requested,FULL),journal);
  assert.equal(confirmManualCharge(journal,before,journal,{applied:false,state:requested},requested,FULL),journal);
  const changed={...journal,enabled:false};
  assert.equal(confirmManualCharge(changed,before,journal,{applied:true,state:requested},requested,FULL),changed);
  const recovered=confirmManualCharge(journal,before,journal,{applied:false,state:FULL},requested,FULL);
  assert.equal(recovered,before);
  r.io.save(recovered);
  assert.equal(await tickChargeSchedule(at(22,6),r.io), 'restored');
});

test('in-window disconnect reports waiting; reconnect rechecks ownership without rewriting', async () => {
  const r=rig();
  await tickChargeSchedule(at(21,22),r.io);
  r.setAC(false);
  assert.equal(await tickChargeSchedule(at(21,23),r.io),'waiting-ac');
  r.setAC(true);
  assert.equal(await tickChargeSchedule(at(21,23,1),r.io),'allowing-full');
  r.setState({enabled:1,threshold1:73,threshold2:100});
  assert.equal(await tickChargeSchedule(at(21,23,2),r.io),'external-change');
  assert.equal(await tickChargeSchedule(at(22,6),r.io),'waiting');
  assert.equal(r.writes.length,1);
});
