export interface ChargeSnapshot { enabled:number; threshold1:number; threshold2:number }
export type ChargePhase = 'opening' | 'owned' | 'restoring' | 'attention' | 'manual';
export interface ChargeSchedule {
  enabled:boolean;
  attemptedSlot:string|null;
  lease:{ phase:ChargePhase; slot:string; original:ChargeSnapshot }|null;
}
export const DEFAULT_SCHEDULE: Readonly<ChargeSchedule>;
export const FULL: Readonly<ChargeSnapshot>;
export function chargeSlot(date:Date):string|null;
export function nextChargeStart(date:Date):Date|null;
export function isCap(state:unknown):state is ChargeSnapshot;
export function parseSchedule(value:string|null):ChargeSchedule;
export function tickChargeSchedule(now:Date, io:{
  now?():Date;
  load():ChargeSchedule;
  save(settings:ChargeSchedule):void;
  readPower():Promise<boolean|null>;
  readState():Promise<Partial<ChargeSnapshot> & {matched?:boolean; available?:boolean}>;
  apply(enabled:boolean,threshold:number,expected:ChargeSnapshot):Promise<{applied:boolean; state:ChargeSnapshot|null}>;
}):Promise<string>;

export function beginManualCharge(io:{load():ChargeSchedule;save(settings:ChargeSchedule):void}, before:ChargeSchedule):ChargeSchedule|null;
export function confirmManualCharge(current:ChargeSchedule, before:ChargeSchedule, journal:ChargeSchedule|null, result:{applied:boolean;state:ChargeSnapshot|null}|undefined, requested:ChargeSnapshot, expected:ChargeSnapshot):ChargeSchedule;
