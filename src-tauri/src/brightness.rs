use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, TryLockError};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use windows_sys::Win32::Devices::Display::{
    DestroyPhysicalMonitors, GetMonitorBrightness, GetNumberOfPhysicalMonitorsFromHMONITOR,
    GetPhysicalMonitorsFromHMONITOR, SetMonitorBrightness, PHYSICAL_MONITOR,
};
use windows_sys::Win32::Graphics::Gdi::HMONITOR;

use crate::monitors::find_hmonitors_by_id;
use crate::state::write_json_atomic;

const DEBOUNCE_MS: u64 = 45;
/// DDC/CI runs over a slow I2C line and single writes often get lost, so a failed one is repeated.
const WRITE_ATTEMPTS: u32 = 3;
const WRITE_RETRY_DELAY: Duration = Duration::from_millis(50);

/// The hardware calls the engine needs, so tests can run it against a fake display.
pub trait DdcBackend: Send + Sync {
    /// Raw (min, current, max) brightness, or None when the display is gone or does not answer.
    fn read(&self, monitor_id: &str) -> Option<(u32, u32, u32)>;
    fn write(&self, monitor_id: &str, raw: u32) -> bool;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrightnessBaseline {
    pub original_raw: u32,
    pub min_raw: u32,
    pub max_raw: u32,
    pub original_pct: u8,
}

/// Remembers the original brightness of every display Peekaboo has dimmed until that display
/// is really back to it. The list is also kept on disk, so a kill, crash or power cut while
/// dimmed is repaired on the next start instead of the dimmed level being taken as the original.
#[derive(Debug, Default)]
pub struct BrightnessSnapshotStore {
    baselines: HashMap<String, BrightnessBaseline>,
    modified: HashMap<String, u32>,
    journal: Option<PathBuf>,
}

impl BrightnessSnapshotStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_journal(path: PathBuf) -> Self {
        let mut baselines: HashMap<String, BrightnessBaseline> = fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        baselines.retain(|_, b| b.min_raw < b.max_raw && (b.min_raw..=b.max_raw).contains(&b.original_raw));
        Self {
            baselines,
            modified: HashMap::new(),
            journal: Some(path),
        }
    }

    fn save_journal(&self) {
        if let Some(path) = &self.journal {
            let _ = if self.baselines.is_empty() {
                fs::remove_file(path)
            } else {
                write_json_atomic(path, &self.baselines)
            };
        }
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

    pub fn baseline_percentages(&self) -> HashMap<String, u8> {
        self.baselines
            .iter()
            .map(|(k, v)| (k.clone(), v.original_pct))
            .collect()
    }

    /// Sets a display to `pct`, recording its original brightness first.
    pub fn dim(&mut self, ddc: &dyn DdcBackend, monitor_id: &str, pct: u8) {
        let known = self.baselines.get(monitor_id).copied();
        let base = match known {
            Some(b) => b,
            None => {
                let Some((min_raw, current, max_raw)) = ddc.read(monitor_id) else {
                    return;
                };
                BrightnessBaseline {
                    original_raw: current,
                    min_raw,
                    max_raw,
                    original_pct: Self::raw_to_pct(current, min_raw, max_raw),
                }
            }
        };

        let target_raw = Self::pct_to_raw(pct, base.min_raw, base.max_raw);
        if self.modified.get(monitor_id) == Some(&target_raw) {
            return;
        }
        if known.is_none() {
            // On disk before the display changes, so no crash can fall in between
            self.baselines.insert(monitor_id.to_string(), base);
            self.save_journal();
        }

        if write_with_retry(ddc, monitor_id, target_raw) {
            self.modified.insert(monitor_id.to_string(), target_raw);
        } else {
            self.modified.remove(monitor_id);
            if known.is_none() {
                self.baselines.remove(monitor_id);
                self.save_journal();
            }
        }
    }

    /// Puts displays back to their original brightness. One that does not answer (unplugged,
    /// asleep) stays on the list, so it is restored when it comes back.
    pub fn restore(&mut self, ddc: &dyn DdcBackend, only_ids: Option<&[String]>) {
        let ids: Vec<String> = self
            .baselines
            .keys()
            .filter(|id| only_ids.is_none_or(|only| only.contains(id)))
            .cloned()
            .collect();
        for id in ids {
            self.modified.remove(&id);
            if write_with_retry(ddc, &id, self.baselines[&id].original_raw) {
                self.baselines.remove(&id);
                self.save_journal();
            }
        }
    }
}

fn write_with_retry(ddc: &dyn DdcBackend, monitor_id: &str, raw: u32) -> bool {
    (0..WRITE_ATTEMPTS).any(|attempt| {
        if attempt > 0 {
            thread::sleep(WRITE_RETRY_DELAY);
        }
        ddc.write(monitor_id, raw)
    })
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

/// Calls `f` with the physical monitor behind `hmonitor` that answers brightness requests.
/// Cloned displays share one HMONITOR and not all of them have to support DDC/CI.
fn with_ddc_monitor<T>(
    hmonitor: HMONITOR,
    f: impl FnOnce(&PHYSICAL_MONITOR, (u32, u32, u32)) -> T,
) -> Option<T> {
    unsafe {
        let guard = PhysicalMonitorsGuard::from_hmonitor(hmonitor)?;
        for pm in &guard.monitors {
            let (mut min_b, mut cur_b, mut max_b) = (0u32, 0u32, 0u32);
            if GetMonitorBrightness(pm.hPhysicalMonitor, &mut min_b, &mut cur_b, &mut max_b) != 0
                && max_b > min_b
            {
                return Some(f(pm, (min_b, cur_b, max_b)));
            }
        }
    }
    None
}

/// Current brightness in percent, or None when the display has no working DDC/CI.
pub(crate) fn probe_hmonitor_ddc(hmonitor: HMONITOR) -> Option<u8> {
    with_ddc_monitor(hmonitor, |_, (min, cur, max)| {
        BrightnessSnapshotStore::raw_to_pct(cur, min, max)
    })
}

/// Real displays through dxva2.
pub struct WindowsDdc;

impl DdcBackend for WindowsDdc {
    fn read(&self, monitor_id: &str) -> Option<(u32, u32, u32)> {
        with_ddc_monitor(*find_hmonitors_by_id().get(monitor_id)?, |_, range| range)
    }

    fn write(&self, monitor_id: &str, raw: u32) -> bool {
        let Some(&hmonitor) = find_hmonitors_by_id().get(monitor_id) else {
            return false;
        };
        with_ddc_monitor(hmonitor, |pm, _| unsafe {
            SetMonitorBrightness(pm.hPhysicalMonitor, raw) != 0
        })
        .unwrap_or(false)
    }
}

enum BrightnessCmd {
    SetTargets(Vec<(String, u8)>),
    RestoreMonitors(Vec<String>),
    RestoreAll,
    Shutdown,
}

pub struct BrightnessEngine {
    tx: Sender<BrightnessCmd>,
    store: Arc<Mutex<BrightnessSnapshotStore>>,
    ddc: Arc<dyn DdcBackend>,
    handle: Mutex<Option<thread::JoinHandle<()>>>,
}

impl BrightnessEngine {
    pub fn new(store: Arc<Mutex<BrightnessSnapshotStore>>, ddc: Arc<dyn DdcBackend>) -> Self {
        let (tx, rx) = mpsc::channel::<BrightnessCmd>();
        let worker_store = Arc::clone(&store);
        let worker_ddc = Arc::clone(&ddc);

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
                                if let Ok(mut s) = worker_store.lock() {
                                    s.restore(&*worker_ddc, Some(&ids));
                                }
                            }
                            BrightnessCmd::RestoreAll => {
                                pending.clear();
                                deadline = None;
                                restore_all_now(&worker_store, &*worker_ddc);
                            }
                            BrightnessCmd::Shutdown => break,
                        }
                    } else if !pending.is_empty() {
                        // Trailing debounce elapsed — flush latest values over DDC/CI
                        let batch: Vec<(String, u8)> = pending.drain().collect();
                        deadline = None;
                        if let Ok(mut s) = worker_store.lock() {
                            for (id, pct) in batch {
                                s.dim(&*worker_ddc, &id, pct);
                            }
                        }
                    } else {
                        deadline = None;
                    }
                }

                // Shutdown, or the channel closed unexpectedly
                restore_all_now(&worker_store, &*worker_ddc);
            })
            .ok();

        Self {
            tx,
            store,
            ddc,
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
        let _ = self.tx.send(BrightnessCmd::RestoreAll);
    }

    /// Restores every display and stops the worker, so nothing can dim again afterwards.
    pub fn shutdown(&self) {
        if self.tx.send(BrightnessCmd::Shutdown).is_err() {
            restore_all_now(&self.store, &*self.ddc);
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

/// Restores from any thread, including the panic hook. Waits a little for a write in progress but
/// never forever: the panicking thread itself may hold the lock, and the journal covers that case.
pub fn restore_all_now(store: &Mutex<BrightnessSnapshotStore>, ddc: &dyn DdcBackend) {
    for _ in 0..40 {
        match store.try_lock() {
            Ok(mut s) => return s.restore(ddc, None),
            Err(TryLockError::Poisoned(e)) => return e.into_inner().restore(ddc, None),
            Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(50)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{test_dir, wait_until};

    const A: &str = r"\\?\DISPLAY#AAA0001#1&1&0&UID1#{x}";
    const B: &str = r"\\?\DISPLAY#BBB0002#1&1&0&UID2#{x}";

    /// Displays with range 0..=100, or 10..=90 for `B`.
    #[derive(Default)]
    struct FakeDdc {
        current: Mutex<HashMap<String, u32>>,
        writes: Mutex<Vec<(String, u32)>>,
        failures_left: Mutex<u32>,
    }

    impl FakeDdc {
        fn with(levels: &[(&str, u32)]) -> Arc<Self> {
            let fake = Self::default();
            for (id, raw) in levels {
                fake.plug(id, *raw);
            }
            Arc::new(fake)
        }
        fn plug(&self, id: &str, raw: u32) {
            self.current.lock().unwrap().insert(id.to_string(), raw);
        }
        fn unplug(&self, id: &str) -> u32 {
            self.current.lock().unwrap().remove(id).unwrap()
        }
        fn level(&self, id: &str) -> u32 {
            self.current.lock().unwrap()[id]
        }
        fn write_count(&self) -> usize {
            self.writes.lock().unwrap().len()
        }
    }

    impl DdcBackend for FakeDdc {
        fn read(&self, id: &str) -> Option<(u32, u32, u32)> {
            let raw = *self.current.lock().unwrap().get(id)?;
            Some(if id == B { (10, raw, 90) } else { (0, raw, 100) })
        }
        fn write(&self, id: &str, raw: u32) -> bool {
            let mut left = self.failures_left.lock().unwrap();
            if *left > 0 {
                *left -= 1;
                return false;
            }
            let mut current = self.current.lock().unwrap();
            let Some(level) = current.get_mut(id) else {
                return false;
            };
            *level = raw;
            self.writes.lock().unwrap().push((id.to_string(), raw));
            true
        }
    }

    #[test]
    fn dims_then_restores_the_first_level_not_a_dimmed_one() {
        let ddc = FakeDdc::with(&[(A, 75)]);
        let mut store = BrightnessSnapshotStore::new();
        store.dim(&*ddc, A, 40);
        store.dim(&*ddc, A, 15);
        assert_eq!(ddc.level(A), 15);
        assert_eq!(store.baseline_percentages()[A], 75);

        store.restore(&*ddc, None);
        assert_eq!(ddc.level(A), 75);

        // Restoring again must not touch a level the user has chosen since
        ddc.plug(A, 50);
        store.restore(&*ddc, None);
        assert_eq!(ddc.level(A), 50);
    }

    #[test]
    fn same_level_is_not_written_twice() {
        let ddc = FakeDdc::with(&[(A, 75)]);
        let mut store = BrightnessSnapshotStore::new();
        for _ in 0..5 {
            store.dim(&*ddc, A, 30);
        }
        assert_eq!(ddc.write_count(), 1);
    }

    #[test]
    fn a_kill_while_dimmed_is_repaired_by_the_next_start() {
        let dir = test_dir("journal_kill");
        let journal = dir.join("brightness-restore.json");
        let ddc = FakeDdc::with(&[(A, 80), (B, 50)]);

        let mut killed = BrightnessSnapshotStore::with_journal(journal.clone());
        killed.dim(&*ddc, A, 5);
        killed.dim(&*ddc, B, 0);
        std::mem::forget(killed); // no exit code runs

        let mut next = BrightnessSnapshotStore::with_journal(journal.clone());
        assert_eq!(next.baseline_percentages()[A], 80, "dimmed level taken as the original");
        next.dim(&*ddc, A, 20);
        next.restore(&*ddc, None);
        assert_eq!((ddc.level(A), ddc.level(B)), (80, 50));
        assert!(!journal.exists(), "nothing left to restore");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_broken_journal_is_ignored() {
        let dir = test_dir("journal_broken");
        let journal = dir.join("brightness-restore.json");
        for bad in [
            "",
            "{",
            "[1]",
            r#"{"x":{"original_raw":900,"min_raw":0,"max_raw":100,"original_pct":100}}"#,
            r#"{"x":{"original_raw":0,"min_raw":0,"max_raw":0,"original_pct":0}}"#,
        ] {
            fs::write(&journal, bad).unwrap();
            let store = BrightnessSnapshotStore::with_journal(journal.clone());
            assert!(store.baseline_percentages().is_empty(), "accepted: {bad}");
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn unplugged_display_is_restored_when_it_returns() {
        let ddc = FakeDdc::with(&[(A, 80), (B, 50)]);
        let mut store = BrightnessSnapshotStore::new();
        store.dim(&*ddc, A, 10);
        store.dim(&*ddc, B, 10);
        let dimmed = ddc.unplug(A);
        store.restore(&*ddc, None);
        assert_eq!(ddc.level(B), 50);

        ddc.plug(A, dimmed);
        store.restore(&*ddc, None);
        assert_eq!(ddc.level(A), 80);
    }

    #[test]
    fn only_the_deselected_display_is_restored() {
        let ddc = FakeDdc::with(&[(A, 80), (B, 50)]);
        let mut store = BrightnessSnapshotStore::new();
        store.dim(&*ddc, A, 0);
        store.dim(&*ddc, B, 0);
        store.restore(&*ddc, Some(&[A.to_string()]));
        assert_eq!((ddc.level(A), ddc.level(B)), (80, 10));
    }

    #[test]
    fn lost_writes_are_repeated() {
        let ddc = FakeDdc::with(&[(A, 80)]);
        let mut store = BrightnessSnapshotStore::new();
        *ddc.failures_left.lock().unwrap() = WRITE_ATTEMPTS - 1;
        store.dim(&*ddc, A, 20);
        assert_eq!(ddc.level(A), 20);
        *ddc.failures_left.lock().unwrap() = WRITE_ATTEMPTS - 1;
        store.restore(&*ddc, None);
        assert_eq!(ddc.level(A), 80);
    }

    #[test]
    fn a_failed_restore_is_tried_again_later() {
        let ddc = FakeDdc::with(&[(A, 80)]);
        let mut store = BrightnessSnapshotStore::new();
        store.dim(&*ddc, A, 20);
        *ddc.failures_left.lock().unwrap() = WRITE_ATTEMPTS;
        store.restore(&*ddc, None);
        assert_eq!(ddc.level(A), 20);
        store.restore(&*ddc, None);
        assert_eq!(ddc.level(A), 80);
    }

    #[test]
    fn a_display_that_never_accepted_a_write_leaves_nothing_behind() {
        let dir = test_dir("journal_no_write");
        let journal = dir.join("brightness-restore.json");
        let ddc = FakeDdc::with(&[(A, 80)]);
        *ddc.failures_left.lock().unwrap() = WRITE_ATTEMPTS;
        let mut store = BrightnessSnapshotStore::with_journal(journal.clone());
        store.dim(&*ddc, A, 20);
        assert!(store.baseline_percentages().is_empty());
        assert!(!journal.exists());
        store.dim(&*ddc, "no such display", 20);
        assert!(!journal.exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn worker_sends_only_the_last_value_of_a_fast_drag() {
        let ddc = FakeDdc::with(&[(A, 80)]);
        let store = Arc::new(Mutex::new(BrightnessSnapshotStore::new()));
        let engine = BrightnessEngine::new(store, ddc.clone());
        for pct in (0..=60).rev() {
            engine.set_targets(vec![(A.to_string(), pct)]);
        }
        wait_until("drag to settle", || ddc.level(A) == 0);
        assert!(ddc.write_count() <= 2, "{} writes for one drag", ddc.write_count());
    }

    #[test]
    fn worker_restores_on_toggle_off_deselect_and_exit() {
        let ddc = FakeDdc::with(&[(A, 80), (B, 50)]);
        let store = Arc::new(Mutex::new(BrightnessSnapshotStore::new()));
        let engine = BrightnessEngine::new(store, ddc.clone());
        let both = vec![(A.to_string(), 0), (B.to_string(), 0)];

        engine.set_targets(both.clone());
        wait_until("both dimmed", || ddc.level(A) == 0 && ddc.level(B) == 10);
        engine.restore_monitors(vec![A.to_string()]);
        wait_until("deselected display restored", || ddc.level(A) == 80);
        assert_eq!(ddc.level(B), 10);
        engine.restore_all_async();
        wait_until("toggle off", || ddc.level(B) == 50);

        engine.set_targets(both.clone());
        wait_until("dimmed again", || ddc.level(A) == 0 && ddc.level(B) == 10);
        engine.shutdown();
        assert_eq!((ddc.level(A), ddc.level(B)), (80, 50));

        // A late slider event after exit started must not dim again
        engine.set_targets(both);
        thread::sleep(Duration::from_millis(DEBOUNCE_MS * 3));
        assert_eq!((ddc.level(A), ddc.level(B)), (80, 50));
    }

    #[test]
    fn a_pending_change_is_dropped_when_the_user_switches_off() {
        let ddc = FakeDdc::with(&[(A, 80)]);
        let store = Arc::new(Mutex::new(BrightnessSnapshotStore::new()));
        let engine = BrightnessEngine::new(store, ddc.clone());
        engine.set_targets(vec![(A.to_string(), 0)]);
        engine.restore_all_async();
        thread::sleep(Duration::from_millis(DEBOUNCE_MS * 3));
        assert_eq!(ddc.level(A), 80);
    }

    #[test]
    fn restore_works_after_a_panic_while_the_lock_was_held() {
        let ddc = FakeDdc::with(&[(A, 80)]);
        let store = Arc::new(Mutex::new(BrightnessSnapshotStore::new()));
        let (s2, d2) = (Arc::clone(&store), ddc.clone());
        let _ = thread::spawn(move || {
            let mut s = s2.lock().unwrap();
            s.dim(&*d2, A, 0);
            panic!("expected by this test");
        })
        .join();
        restore_all_now(&store, &*ddc);
        assert_eq!(ddc.level(A), 80);
    }

    #[test]
    fn raw_and_pct_conversion_handles_nonzero_ranges() {
        assert_eq!(BrightnessSnapshotStore::raw_to_pct(50, 0, 100), 50);
        assert_eq!(BrightnessSnapshotStore::raw_to_pct(150, 100, 200), 50);
        assert_eq!(BrightnessSnapshotStore::pct_to_raw(50, 100, 200), 150);
        assert_eq!(BrightnessSnapshotStore::pct_to_raw(0, 10, 90), 10);
        assert_eq!(BrightnessSnapshotStore::pct_to_raw(100, 10, 90), 90);
        // Every percent survives a trip through a full-size 16-bit range
        for pct in 0..=100u8 {
            let raw = BrightnessSnapshotStore::pct_to_raw(pct, 0, 65535);
            assert_eq!(BrightnessSnapshotStore::raw_to_pct(raw, 0, 65535), pct);
        }
    }
}
