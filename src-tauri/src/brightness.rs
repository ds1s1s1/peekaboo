use std::collections::HashMap;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Devices::Display::{
    DestroyPhysicalMonitors, GetMonitorBrightness, GetNumberOfPhysicalMonitorsFromHMONITOR,
    GetPhysicalMonitorsFromHMONITOR, SetMonitorBrightness, PHYSICAL_MONITOR,
};
use windows_sys::Win32::Graphics::Gdi::HMONITOR;

use crate::monitors::find_hmonitors_by_id;

const DEBOUNCE_MS: u64 = 45;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DdcProbe {
    pub supports_ddc: bool,
    pub current_pct: Option<u8>,
    pub current_raw: u32,
    pub min_raw: u32,
    pub max_raw: u32,
}

impl DdcProbe {
    pub fn unsupported() -> Self {
        Self {
            supports_ddc: false,
            current_pct: None,
            current_raw: 0,
            min_raw: 0,
            max_raw: 100,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BrightnessBaseline {
    pub original_raw: u32,
    pub min_raw: u32,
    pub max_raw: u32,
    pub original_pct: u8,
}

/// Pure, testable state machine tracking original monitor hardware brightness
/// so every modified display is deterministically restored on toggle-off or quit.
#[derive(Debug, Default)]
pub struct BrightnessSnapshotStore {
    baselines: HashMap<String, BrightnessBaseline>,
    modified: HashMap<String, u32>,
}

impl BrightnessSnapshotStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn raw_to_pct(raw: u32, min_raw: u32, max_raw: u32) -> u8 {
        if max_raw <= min_raw {
            return raw.min(100) as u8;
        }
        let span = max_raw - min_raw;
        let clamped = raw.clamp(min_raw, max_raw) - min_raw;
        ((clamped * 100 + span / 2) / span).min(100) as u8
    }

    pub fn pct_to_raw(pct: u8, min_raw: u32, max_raw: u32) -> u32 {
        if max_raw <= min_raw {
            return min_raw;
        }
        let span = max_raw - min_raw;
        min_raw + ((pct.min(100) as u32 * span + 50) / 100)
    }

    pub fn record_baseline_if_absent(
        &mut self,
        monitor_id: &str,
        current_raw: u32,
        min_raw: u32,
        max_raw: u32,
    ) -> BrightnessBaseline {
        *self
            .baselines
            .entry(monitor_id.to_string())
            .or_insert_with(|| BrightnessBaseline {
                original_raw: current_raw,
                min_raw,
                max_raw,
                original_pct: Self::raw_to_pct(current_raw, min_raw, max_raw),
            })
    }

    pub fn mark_modified(&mut self, monitor_id: &str, applied_raw: u32) {
        self.modified.insert(monitor_id.to_string(), applied_raw);
    }

    pub fn baseline_percentages(&self) -> HashMap<String, u8> {
        self.baselines
            .iter()
            .map(|(k, v)| (k.clone(), v.original_pct))
            .collect()
    }

    pub fn take_restore_list(&mut self, only_ids: Option<&[String]>) -> Vec<(String, u32)> {
        let mut out = Vec::new();
        match only_ids {
            Some(ids) => {
                for id in ids {
                    if self.modified.remove(id).is_some() {
                        if let Some(base) = self.baselines.remove(id) {
                            out.push((id.clone(), base.original_raw));
                        }
                    }
                }
            }
            None => {
                let keys: Vec<String> = self.modified.keys().cloned().collect();
                for id in keys {
                    self.modified.remove(&id);
                    if let Some(base) = self.baselines.remove(&id) {
                        out.push((id, base.original_raw));
                    }
                }
            }
        }
        out
    }

    pub fn is_modified(&self, monitor_id: &str) -> bool {
        self.modified.contains_key(monitor_id)
    }
}

/// RAII wrapper ensuring `DestroyPhysicalMonitors` always runs on every exit path.
struct PhysicalMonitorsGuard {
    monitors: Vec<PHYSICAL_MONITOR>,
}

impl PhysicalMonitorsGuard {
    unsafe fn from_hmonitor(hmonitor: HMONITOR) -> Option<Self> {
        let mut count: u32 = 0;
        if GetNumberOfPhysicalMonitorsFromHMONITOR(hmonitor, &mut count) == 0 || count == 0 {
            return None;
        }
        let mut list: Vec<PHYSICAL_MONITOR> = vec![std::mem::zeroed(); count as usize];
        if GetPhysicalMonitorsFromHMONITOR(hmonitor, count, list.as_mut_ptr()) == 0 {
            return None;
        }
        Some(Self { monitors: list })
    }
}

impl Drop for PhysicalMonitorsGuard {
    fn drop(&mut self) {
        if !self.monitors.is_empty() {
            unsafe {
                DestroyPhysicalMonitors(self.monitors.len() as u32, self.monitors.as_mut_ptr());
            }
        }
    }
}

pub(crate) fn probe_hmonitor_ddc(hmonitor: HMONITOR) -> DdcProbe {
    unsafe {
        let Some(guard) = PhysicalMonitorsGuard::from_hmonitor(hmonitor) else {
            return DdcProbe::unsupported();
        };
        for pm in &guard.monitors {
            let mut min_b: u32 = 0;
            let mut cur_b: u32 = 0;
            let mut max_b: u32 = 0;
            if GetMonitorBrightness(pm.hPhysicalMonitor, &mut min_b, &mut cur_b, &mut max_b) != 0 {
                return DdcProbe {
                    supports_ddc: true,
                    current_pct: Some(BrightnessSnapshotStore::raw_to_pct(cur_b, min_b, max_b)),
                    current_raw: cur_b,
                    min_raw: min_b,
                    max_raw: max_b,
                };
            }
        }
    }
    DdcProbe::unsupported()
}

fn write_ddc_brightness_pct(
    monitor_id: &str,
    hmonitor: HMONITOR,
    target_pct: u8,
    store: &Arc<Mutex<BrightnessSnapshotStore>>,
) {
    unsafe {
        let Some(guard) = PhysicalMonitorsGuard::from_hmonitor(hmonitor) else {
            return;
        };
        let Some(pm) = guard.monitors.first() else {
            return;
        };

        // Ensure we have snapshotted original hardware brightness before changing it
        let baseline = {
            let existing = store
                .lock()
                .ok()
                .and_then(|s| s.baselines.get(monitor_id).copied());
            match existing {
                Some(b) => Some(b),
                None => {
                    let mut min_b: u32 = 0;
                    let mut cur_b: u32 = 0;
                    let mut max_b: u32 = 0;
                    if GetMonitorBrightness(
                        pm.hPhysicalMonitor,
                        &mut min_b,
                        &mut cur_b,
                        &mut max_b,
                    ) != 0
                    {
                        store
                            .lock()
                            .ok()
                            .map(|mut s| s.record_baseline_if_absent(monitor_id, cur_b, min_b, max_b))
                    } else {
                        None
                    }
                }
            }
        };

        let Some(base) = baseline else {
            return;
        };

        let target_raw = BrightnessSnapshotStore::pct_to_raw(target_pct, base.min_raw, base.max_raw);
        let already_same = store
            .lock()
            .ok()
            .and_then(|s| s.modified.get(monitor_id).copied())
            == Some(target_raw);
        if already_same {
            return;
        }

        if SetMonitorBrightness(pm.hPhysicalMonitor, target_raw) != 0 {
            if let Ok(mut s) = store.lock() {
                s.mark_modified(monitor_id, target_raw);
            }
        }
    }
}

fn write_ddc_raw(hmonitor: HMONITOR, raw_value: u32) {
    unsafe {
        let Some(guard) = PhysicalMonitorsGuard::from_hmonitor(hmonitor) else {
            return;
        };
        for pm in &guard.monitors {
            let _ = SetMonitorBrightness(pm.hPhysicalMonitor, raw_value);
        }
    }
}

enum BrightnessCmd {
    SetTargets(Vec<(String, u8)>),
    RestoreMonitors(Vec<String>),
    RestoreAll(Option<Sender<()>>),
    Shutdown(Sender<()>),
}

pub struct BrightnessEngine {
    tx: Sender<BrightnessCmd>,
    store: Arc<Mutex<BrightnessSnapshotStore>>,
    handle: Mutex<Option<thread::JoinHandle<()>>>,
}

impl BrightnessEngine {
    pub fn new(store: Arc<Mutex<BrightnessSnapshotStore>>) -> Self {
        let (tx, rx) = mpsc::channel::<BrightnessCmd>();
        let worker_store = Arc::clone(&store);

        let handle = thread::Builder::new()
            .name("peekaboo-ddc-worker".into())
            .spawn(move || {
                let mut pending: HashMap<String, u8> = HashMap::new();
                let mut deadline: Option<Instant> = None;

                loop {
                    let next_cmd = match deadline {
                        Some(dl) => {
                            let wait = dl.saturating_duration_since(Instant::now());
                            match rx.recv_timeout(wait) {
                                Ok(cmd) => Some(cmd),
                                Err(RecvTimeoutError::Timeout) => None,
                                Err(RecvTimeoutError::Disconnected) => break,
                            }
                        }
                        None => match rx.recv() {
                            Ok(cmd) => Some(cmd),
                            Err(_) => break,
                        },
                    };

                    if let Some(cmd) = next_cmd {
                        match cmd {
                            BrightnessCmd::SetTargets(targets) => {
                                for (id, pct) in targets {
                                    pending.insert(id, pct.min(100));
                                }
                                deadline = Some(Instant::now() + Duration::from_millis(DEBOUNCE_MS));
                            }
                            BrightnessCmd::RestoreMonitors(ids) => {
                                for id in &ids {
                                    pending.remove(id);
                                }
                                let to_restore = worker_store
                                    .lock()
                                    .map(|mut s| s.take_restore_list(Some(&ids)))
                                    .unwrap_or_default();
                                if !to_restore.is_empty() {
                                    let hmons = find_hmonitors_by_id();
                                    for (id, raw) in to_restore {
                                        if let Some(&hmon) = hmons.get(&id) {
                                            write_ddc_raw(hmon, raw);
                                        }
                                    }
                                }
                            }
                            BrightnessCmd::RestoreAll(ack) => {
                                pending.clear();
                                deadline = None;
                                restore_all_now(&worker_store);
                                if let Some(done) = ack {
                                    let _ = done.send(());
                                }
                            }
                            BrightnessCmd::Shutdown(ack) => {
                                pending.clear();
                                restore_all_now(&worker_store);
                                let _ = ack.send(());
                                break;
                            }
                        }
                    } else if !pending.is_empty() {
                        // Trailing debounce elapsed — flush latest values over DDC/CI
                        let batch: Vec<(String, u8)> = pending.drain().collect();
                        deadline = None;
                        let hmons = find_hmonitors_by_id();
                        for (id, pct) in batch {
                            if let Some(&hmon) = hmons.get(&id) {
                                write_ddc_brightness_pct(&id, hmon, pct, &worker_store);
                            }
                        }
                    } else {
                        deadline = None;
                    }
                }

                // Final safety restore if channel disconnected unexpectedly
                restore_all_now(&worker_store);
            })
            .ok();

        Self {
            tx,
            store,
            handle: Mutex::new(handle),
        }
    }

    pub fn set_targets(&self, targets: Vec<(String, u8)>) {
        if targets.is_empty() {
            return;
        }
        let _ = self.tx.send(BrightnessCmd::SetTargets(targets));
    }

    pub fn restore_monitors(&self, ids: Vec<String>) {
        if ids.is_empty() {
            return;
        }
        let _ = self.tx.send(BrightnessCmd::RestoreMonitors(ids));
    }

    pub fn restore_all_async(&self) {
        let _ = self.tx.send(BrightnessCmd::RestoreAll(None));
    }

    pub fn restore_all_sync(&self) {
        let (ack_tx, ack_rx) = mpsc::channel();
        if self.tx.send(BrightnessCmd::RestoreAll(Some(ack_tx))).is_ok() {
            let _ = ack_rx.recv_timeout(Duration::from_secs(3));
        } else {
            restore_all_now(&self.store);
        }
    }

    pub fn shutdown(&self) {
        let (ack_tx, ack_rx) = mpsc::channel();
        if self.tx.send(BrightnessCmd::Shutdown(ack_tx)).is_ok() {
            let _ = ack_rx.recv_timeout(Duration::from_secs(3));
        } else {
            restore_all_now(&self.store);
        }
        if let Ok(mut h) = self.handle.lock() {
            if let Some(join) = h.take() {
                let _ = join.join();
            }
        }
    }
}

impl Drop for BrightnessEngine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub fn restore_all_now(store: &Arc<Mutex<BrightnessSnapshotStore>>) {
    let to_restore = store
        .lock()
        .map(|mut s| s.take_restore_list(None))
        .unwrap_or_default();
    if to_restore.is_empty() {
        return;
    }
    let hmons = find_hmonitors_by_id();
    for (id, raw) in to_restore {
        if let Some(&hmon) = hmons.get(&id) {
            write_ddc_raw(hmon, raw);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_and_restore_state_machine() {
        let mut store = BrightnessSnapshotStore::new();
        let b = store.record_baseline_if_absent("\\\\.\\DISPLAY2", 75, 0, 100);
        assert_eq!(b.original_raw, 75);
        assert_eq!(b.original_pct, 75);

        // Recording a second time must keep the original baseline, never overwrite with dimmed value
        let b2 = store.record_baseline_if_absent("\\\\.\\DISPLAY2", 15, 0, 100);
        assert_eq!(b2.original_raw, 75);

        store.mark_modified("\\\\.\\DISPLAY2", 15);
        assert!(store.is_modified("\\\\.\\DISPLAY2"));

        let restore = store.take_restore_list(None);
        assert_eq!(restore, vec![("\\\\.\\DISPLAY2".to_string(), 75)]);
        assert!(!store.is_modified("\\\\.\\DISPLAY2"));

        // Second restore is a no-op
        assert!(store.take_restore_list(None).is_empty());
    }

    #[test]
    fn raw_and_pct_conversion_handles_nonzero_ranges() {
        assert_eq!(BrightnessSnapshotStore::raw_to_pct(50, 0, 100), 50);
        assert_eq!(BrightnessSnapshotStore::raw_to_pct(150, 100, 200), 50);
        assert_eq!(BrightnessSnapshotStore::pct_to_raw(50, 100, 200), 150);
        assert_eq!(BrightnessSnapshotStore::pct_to_raw(0, 10, 90), 10);
        assert_eq!(BrightnessSnapshotStore::pct_to_raw(100, 10, 90), 90);
    }
}
