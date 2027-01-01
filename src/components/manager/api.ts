import { invoke } from '@tauri-apps/api/core';

export type Volume = { root: string; total: number | null; free: number | null };
export type HardwareSummary = {
  cpu_name: string | null; cpu_percent: number | null; gpu_3d_percent: number | null;
  memory: { total_mb: number; free_mb: number; percent_load: number } | null;
  battery_percent: number | null; on_ac: boolean | null;
};
export type Health = {
  time_ms: number; memory: { visible: number; available: number; load: number } | null;
  antivirus: string; firewall: string; volumes: Volume[];
};
export type WindowsInventory<T> = { rows: T[]; warnings: string[] };
export type Startup = {
  id?: string; name: string; source: string; detail: string; state: string; action?: 'disable' | 'restore';
};
export type AppInfo = {
  entry_id?: string; name: string; publisher: string; version: string;
  kind: 'desktop' | 'msix' | 'start_msix'; scope: string; removal_key?: string | null;
  estimated_bytes?: number | null;
};
export type WindowsEvent = {
  time_ms: number; kind: string; source: string; event_id: number; record: number; detail: string;
  standby?: { reason_code: number | null; entered: boolean | null; disconnected: boolean | null;
    on_ac: boolean | null; sleep_us: number | null; screen_off_us: number | null;
    scenario: number | null; boot: number | null } | null;
};
type ConnectionInterface = { index: number; interface: string };
export type Connection = {
  captured_ms: number; warnings: string[];
  routes_read: boolean; profiles_read: boolean; dns_read: boolean; route_total: number;
  routes: (ConnectionInterface & { family: number; prefix: string; next_hop: string; route_metric: number;
    interface_metric: number | null; total_metric: number | null })[];
  profiles: (ConnectionInterface & { ipv4: string; ipv6: string })[];
  dns: (ConnectionInterface & { family: number; servers: string[] })[];
  split_default: (ConnectionInterface & { family: number })[];
  proxy_manual: boolean | null; proxy_pac: boolean | null;
};
export type Peak = { time_ms: number; metric: 'memory' | 'cpu' | 'disk' | 'network'; value: number };
export type UpdateInfo = { time_ms: number; title: string; result: number; source?: string };

export type ScanTarget = { kind: 'volume'; root: string; verify_duplicates?: boolean }
  | { kind: 'folder'; verify_duplicates?: boolean } | { kind: 'cleanup' };

export type VolumeSample = {
  captured_ms: number;
  totals: { total: number; free: number; used: number; reserved?: number | null; pool_unavailable?: number | null } | null;
  classified: [number, number, number, number, number];
  unresolved: number | null;
  recycle: { bytes: number; items: number } | null;
  skipped: number;
  unknown_allocation: number;
};
export type VolumeOverview = {
  current: VolumeSample; previous: VolumeSample | null; save_available: boolean; saved: boolean; notice: string | null;
};
export type Session = { hardware: boolean; recovery?: string | null };
export type PowerMode = 'efficiency' | 'balanced' | 'performance';
export type Playback = { device: string; volume: number; muted: boolean };
type ControlReading<T> = { value: T | null; problem: string | null };
export type ControlSnapshot = { audio: ControlReading<Playback>; power: ControlReading<PowerMode> };
export type ControlAction = { kind: 'volume'; device: string; expected: number; level: number }
  | { kind: 'mute'; device: string; expected: boolean; muted: boolean }
  | { kind: 'energy'; expected: PowerMode; mode: PowerMode };
export type Section = 'tree' | 'largest' | 'duplicates' | 'cleanup';
export type ScanRow = {
  id: number; path: string; category: string; logical: number; allocated: number | null; count: number; group: number | null;
};
export type Scan = {
  id: number; kind: 'space' | 'cleanup'; state: 'running' | 'canceling' | 'canceled' | 'partial' | 'complete' | 'failed';
  scope: string; volume?: Volume | null; overview?: VolumeOverview | null; duplicates_requested?: boolean; notes: string[]; error?: string | null; total: number[];
  reviewed_recycle?: boolean;
  cleanup_summary?: { candidates: number; allocated: number; unknown: number } | null;
  progress: { files: number; skipped: number; logical: number; allocated: number };
  stats?: { files: number; logical: number; allocated: number; skipped: number; aliases: number;
    unknown_allocation: number; uncategorized: number; cleanup_limited: boolean; duplicates_limited: boolean } | null;
};
export type Action = { kind: 'cleanup'; job_id: number; ids: number[] }
  | { kind: 'recycle_reviewed'; job_id: number; row_id: number }
  | { kind: 'startup'; id: string; restore: boolean }
  | { kind: 'close' | 'trim'; process: string };
export type Preview = { id: number; kind: string; caption: string; items: string[]; selected_bytes: number | null; recovery: string };
export type ItemResult = { item: string; status: 'done' | 'skipped' | 'unverified' | 'pending'; detail: string };
export type Receipt = {
  id: number; time_ms: number; kind: string; canceled: boolean; rows: ItemResult[]; warning?: string | null;
  volumes: { root: string; free_before: number | null; free_after: number | null }[];
};
export type ShellPage = 'apps' | 'startup' | 'storage' | 'update' | 'security' | 'recycle';
export type MaintenanceLane = 'protection' | 'updates' | 'install' | 'apps';
export type MaintenanceRequest = { kind: 'defender_scan'; full: boolean } | { kind: 'defender_signatures' }
  | { kind: 'find_updates' } | { kind: 'install_updates'; catalog: number; keys: string[] }
  | { kind: 'uninstall'; key: string; name: string };
export type MaintenanceJob<T> = {
  id: number; state: 'running' | 'complete' | 'canceled' | 'failed'; started_ms: number;
  finished_ms: number | null; result: T | null; error: string | null;
};
export type Protection = {
  enabled: boolean | null; realtime: boolean | null; mode: string; version: string;
  signature_ms: number | null; quick_start_ms: number | null; quick_end_ms: number | null;
  full_start_ms: number | null; full_end_ms: number | null;
  threats: { name: string; id: string; executed: boolean }[] | null; warning: string | null;
};
export type ProtectionResult = { accepted?: boolean; scan_type?: 'QuickScan' | 'FullScan'; requested_ms?: number; before?: string; after?: string };
export type ProtectionSwitchStatus = 'disabled' | 'realtime_off' | 'pending_effect' | 'partial' | 'external_off' | 'enabled' | 'unknown';
export type ProtectionSwitchState = {
  supported: boolean; elevated: boolean; tamper_protected: boolean | null;
  antivirus_enabled: boolean | null; realtime_enabled: boolean | null; windefend_running: boolean | null;
  running_mode: string | null;
  policy_antivirus: boolean; policy_realtime: boolean; policy_configured: boolean;
  services: { name: string; exists: boolean; start: number | null; original_start: number | null }[];
  services_disabled: boolean; managed: boolean; backup_present: boolean; backup_ms: number | null;
  status: ProtectionSwitchStatus; reboot_required: boolean; problem: string | null; checked_ms: number;
};
export type ProtectionSwitchAction = 'disable' | 'restore';
export type ProtectionSwitchOutcome = {
  action: ProtectionSwitchAction; changed: string[]; warnings: string[]; verified: boolean;
  reboot_required: boolean; fallback_used: boolean; state: ProtectionSwitchState;
};

export type UpdateCatalog = {
  total: number; code: number; warning_count: number;
  rows: { key: string; title: string; kb: string[]; max_bytes: number; downloaded: boolean; installable: boolean; block: string }[];
};
export type InstallResult = {
  reboot_required: boolean; rows: { key: string; title: string; state: string; code: number | null; hresult?: string }[];
};
export type RemovalResult = {
  name: string; removed: boolean; reboot_required: boolean; code: number | null;
  desktop_handoff?: boolean; readback?: 'submitted' | 'removed' | 'changed' | null; warning?: string | null;
};
export type Tool = 'calculator' | 'capture' | 'task_manager' | 'default_apps';
export type ToolAction = { kind: 'open_toolbar' | 'open_manager' } | { kind: 'launch'; tool: Tool };
export type PopupRow = { id: number; title: string; app: string; class: string; expires_ms: number | null };
export type Popups = { visible: PopupRow[]; paused: PopupRow[]; rules: PopupRow[]; problem: string | null };
export type PopupAction = { kind: 'pause' | 'restore' | 'stop'; id: number } | { kind: 'arm'; id: number; minutes: number };
export type Association = { kind: string; name: string | null; prog_id: string | null };
export type SmartAction = { kind: 'start'; minutes: number } | { kind: 'stop' };
export type SmartStatus = {
  active: boolean; expires_ms: number | null; next_ms: number | null;
  last: { at_ms: number; state: string; observed: number; moved: number; skipped: number; limited: boolean; detail: string | null } | null;
};

export type HardwareAction =
  | { op: 'status' }
  | { op: 'mode'; expected: number; value: number }
  | { op: 'timer'; expected: number; seconds: number }
  | { op: 'charge'; enabled: number; first: number; second: number; limit: number };
export type HardwareReadback = {
  mode: number | null;
  timer: number | null;
  fans: [number, number] | null;
  charge: [number, number, number] | null;
  warnings: string[];
};

export const manager = {
  service: (action: HardwareAction) => invoke<HardwareReadback>('manager_hardware_service', { action }),
  hardwareOverview: () => invoke<HardwareSummary>('manager_hardware_overview'),
  session: () => invoke<Session>('manager_session'),
  hardwarePanel: () => invoke<void>('manager_hardware_panel'),
  quickControls: () => invoke<ControlSnapshot>('manager_quick_controls'),
  setQuickControl: (action: ControlAction) => invoke<ControlSnapshot>('manager_set_quick_control', { action }),
  saveVolume: (id: number) => invoke<Scan>('manager_save_volume_snapshot', { id }),
  health: () => invoke<Health>('manager_health'),
  connection: () => invoke<Connection>('manager_connection'),
  protection: () => invoke<Protection>('manager_protection'),
  protectionSwitchState: () => invoke<ProtectionSwitchState>('manager_protection_switch_state'),
  applyProtectionSwitch: (action: ProtectionSwitchAction) => invoke<ProtectionSwitchOutcome>('manager_protection_switch_apply', { action }),
  maintenance: <T>(lane: MaintenanceLane) => invoke<MaintenanceJob<T> | null>('manager_maintenance_status', { lane }),
  startMaintenance: <T>(action: MaintenanceRequest) => invoke<MaintenanceJob<T>>('manager_maintenance_start', { action }),
  uninstallReadback: (id: number) => invoke<MaintenanceJob<RemovalResult>>('manager_uninstall_readback', { id }),
  tools: (action: ToolAction) => invoke<void>('manager_tools', { action }),
  popups: (action?: PopupAction) => invoke<Popups>('manager_popups', { action: action ?? null }),
  associations: () => invoke<Association[]>('manager_associations'),
  smart: (action?: SmartAction) => invoke<SmartStatus>('manager_smart_cleanup', { action: action ?? null }),
  windows: <T>(kind: 'apps' | 'startup' | 'health' | 'events', hours?: number) =>
    invoke<T>('manager_inventory', { kind, hours }),
  startup: () => invoke<WindowsInventory<Startup>>('manager_startup'),
  shell: (page: ShellPage) => invoke('manager_shell', { page }),
  scan: (target: ScanTarget) => invoke<Scan | null>('manager_scan', { target }),
  status: (id: number) => invoke<Scan>('manager_scan_status', { id }),
  page: (id: number, section: Section, offset: number) => invoke<ScanRow[]>('manager_scan_page', { id, section, offset }),
  cancel: (id: number) => invoke('manager_scan_cancel', { id }),
  reveal: (jobId: number, rowId: number) => invoke('manager_reveal', { jobId, rowId }),
  preview: (action: Action) => invoke<Preview>('manager_preview', { action }),
  apply: (id: number) => invoke<Receipt>('manager_apply', { id }),
  receipts: () => invoke<Receipt[]>('manager_receipts'),
  peaks: () => invoke<Peak[]>('manager_peaks'),
};
export const textError = (e: unknown) => e instanceof Error ? e.message : String(e);
export const dateTime = (ms: number) => new Date(ms).toLocaleString('zh-CN', { hour12: false });
export const basename = (path: string) => path.split(/[\\/]/).filter(Boolean).at(-1) ?? path;
