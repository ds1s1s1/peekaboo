import { useCallback, useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

import {
  buildPhysicalHotkey,
  COPY,
  formatHotkeyDisplay,
} from "../i18n";
import type { Language, UiSnapshot } from "../types";
import { GlassSlider } from "./GlassSlider";
import {
  EclipseIcon,
  GlassBarIcon,
  LinkChainIcon,
  MonitorIcon,
  PeekabooMark,
  RefreshIcon,
  SunBacklightIcon,
} from "./Icons";

interface FlyoutProps {
  snapshot: UiSnapshot;
  onUpdate: (next: UiSnapshot) => void;
}

const PRESETS = [0, 50, 85, 100] as const;

export function Flyout({ snapshot, onUpdate }: FlyoutProps) {
  const { settings, monitors, launch_on_startup, effective_baseline_pct, hotkey_error } =
    snapshot;
  const t = COPY[settings.language];

  const [recordingHotkey, setRecordingHotkey] = useState(false);
  const [localError, setLocalError] = useState<"hotkeyFailed" | "startupFailed" | null>(null);
  const [refreshing, setRefreshing] = useState(false);

  const selectedSet = useMemo(
    () => new Set(settings.target_monitors),
    [settings.target_monitors]
  );
  const selectedMonitors = monitors.filter((m) => selectedSet.has(m.id));
  const anySelectedSupportsDdc = selectedMonitors.some((m) => m.supports_ddc);
  const hasSelectedMonitors = selectedMonitors.length > 0;
  const allSelected = hasSelectedMonitors && selectedMonitors.length === monitors.length;
  const error = localError ?? (hotkey_error ? "hotkeyFailed" : null);

  // Escape hides flyout (or cancels hotkey recording first)
  useEffect(() => {
    const onKeyDown = async (e: KeyboardEvent) => {
      if (recordingHotkey) {
        e.preventDefault();
        e.stopPropagation();
        if (e.code === "Escape") {
          setRecordingHotkey(false);
          setLocalError(null);
          return;
        }
        const combo = buildPhysicalHotkey(e);
        if (!combo) return;
        try {
          const next = await invoke<UiSnapshot>("set_hotkey", { hotkey: combo });
          onUpdate(next);
          setLocalError(null);
        } catch {
          setLocalError("hotkeyFailed");
        } finally {
          setRecordingHotkey(false);
        }
        return;
      }

      if (e.code === "Escape") {
        await invoke("hide_flyout");
      }
    };

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [recordingHotkey, onUpdate]);

  const setEnabled = useCallback(
    async (enabled: boolean) => {
      const next = await invoke<UiSnapshot>("set_enabled", { enabled });
      onUpdate(next);
    },
    [onUpdate]
  );

  const setBlackout = useCallback(
    async (pct: number) => {
      const next = await invoke<UiSnapshot>("set_blackout", { pct });
      onUpdate(next);
    },
    [onUpdate]
  );

  const setBrightness = useCallback(
    async (pct: number) => {
      const next = await invoke<UiSnapshot>("set_hardware_brightness", { pct });
      onUpdate(next);
    },
    [onUpdate]
  );

  const setLinked = useCallback(
    async (linked: boolean) => {
      const next = await invoke<UiSnapshot>("set_linked", { linked });
      onUpdate(next);
    },
    [onUpdate]
  );

  const setHardwareEnabled = useCallback(
    async (enabled: boolean) => {
      const next = await invoke<UiSnapshot>("set_hardware_brightness_enabled", {
        enabled,
      });
      onUpdate(next);
    },
    [onUpdate]
  );

  const toggleMonitor = useCallback(
    async (monitorId: string) => {
      const next = await invoke<UiSnapshot>("toggle_target_monitor", {
        monitorId,
      });
      onUpdate(next);
    },
    [onUpdate]
  );

  const setLanguage = useCallback(
    async (language: Language) => {
      const next = await invoke<UiSnapshot>("set_language", { language });
      onUpdate(next);
    },
    [onUpdate]
  );

  const setShowBar = useCallback(
    async (show: boolean) => {
      const next = await invoke<UiSnapshot>("set_show_taskbar_bar", { show });
      onUpdate(next);
    },
    [onUpdate]
  );

  const toggleStartup = useCallback(async () => {
    try {
      const next = await invoke<UiSnapshot>("set_startup_enabled", {
        enabled: !launch_on_startup,
      });
      onUpdate(next);
      setLocalError(null);
    } catch {
      setLocalError("startupFailed");
    }
  }, [launch_on_startup, onUpdate]);

  const refreshMonitors = useCallback(async () => {
    setRefreshing(true);
    try {
      onUpdate(await invoke<UiSnapshot>("refresh_monitors_cmd"));
    } finally {
      setRefreshing(false);
    }
  }, [onUpdate]);

  const quitApp = useCallback(async () => {
    await invoke("quit_app");
  }, []);

  const brightnessDisabled =
    !anySelectedSupportsDdc || !settings.hardware_brightness_enabled;

  return (
    <main
      onContextMenu={(e) => e.preventDefault()}
      className="glass-flyout h-screen w-screen flex flex-col justify-between overflow-y-auto p-3.5 rounded-2xl border border-white/[0.13] text-[#F4F6FA]"
    >
      {/* Header */}
      <header className="shrink-0 flex items-center justify-between gap-2 pb-2.5 border-b border-white/[0.08]">
        <div className="flex items-center gap-2 min-w-0">
          <span
            className={`shrink-0 ${
              settings.enabled ? "text-[#F0B44C]" : "text-white/75"
            }`}
          >
            <PeekabooMark className="w-6 h-6" />
          </span>
          <div className="min-w-0">
            <h1 className="text-[14px] font-semibold leading-tight tracking-[-0.015em] truncate">
              {t.appName}
            </h1>
            <p className="text-[11px] leading-tight text-[#A1ABB8]">
              {settings.enabled ? t.active : t.standby}
            </p>
          </div>
        </div>

        <div className="flex items-center gap-1.5 shrink-0">
          {/* AR / EN Quick Toggle */}
          <button
            type="button"
            onClick={() => setLanguage(settings.language === "ar" ? "en" : "ar")}
            className="h-7 px-2 rounded-lg text-[11px] font-semibold bg-white/[0.06] hover:bg-white/[0.12] border border-white/[0.09] text-white/85 pressable"
            aria-label={settings.language === "ar" ? "Switch to English" : "التبديل إلى العربية"}
          >
            {settings.language === "ar" ? "EN" : "عربي"}
          </button>

          {/* Show / Hide Clear Glass Taskbar Bar */}
          <button
            type="button"
            onClick={() => setShowBar(!settings.show_taskbar_bar)}
            aria-label={t.glassBarToggleTip}
            aria-pressed={settings.show_taskbar_bar}
            title={t.glassBarToggleTip}
            className={`w-7 h-7 rounded-lg flex items-center justify-center border pressable ${
              settings.show_taskbar_bar
                ? "bg-[#F0B44C]/18 border-[#F0B44C]/40 text-[#F5C569]"
                : "bg-white/[0.05] border-white/[0.08] text-white/55 hover:text-white/85"
            }`}
          >
            <GlassBarIcon className="w-4 h-4" />
          </button>

          {/* Master On/Off Switch */}
          <button
            type="button"
            role="switch"
            aria-checked={settings.enabled}
            aria-label={t.masterToggle}
            onClick={() => setEnabled(!settings.enabled)}
            className={`relative w-11 h-6 rounded-full p-0.5 border pressable ${
              settings.enabled
                ? "bg-[#F0B44C] border-[#F0B44C]"
                : "bg-white/[0.10] border-white/[0.14]"
            }`}
          >
            <span
              className={`block w-4.5 h-4.5 rounded-full shadow-sm switch-thumb ${
                settings.enabled
                  ? "bg-[#141008] translate-x-5 rtl:-translate-x-5"
                  : "bg-[#F4F6FA] translate-x-0"
              }`}
            />
          </button>
        </div>
      </header>

      {/* Dual Control Deck + Center مع بعض Link Button */}
      <section className="shrink-0 flex flex-col gap-0 my-2.5">
        {/* Control 1 — Screen Blackout */}
        <div className="rounded-xl bg-white/[0.045] border border-white/[0.08] p-3">
          <div className="flex items-center justify-between gap-2 mb-2">
            <label
              htmlFor="blackout-slider"
              className="flex items-center gap-1.5 text-[12.5px] font-medium text-[#F4F6FA]"
            >
              <EclipseIcon className="w-4 h-4 text-[#F0B44C] shrink-0" />
              <span>{t.blackoutTitle}</span>
            </label>
            <span className="tabular-nums text-[13px] font-semibold text-[#F5C569]">
              {settings.blackout_pct}%
            </span>
          </div>

          <GlassSlider
            id="blackout-slider"
            label={t.blackoutTitle}
            value={settings.blackout_pct}
            tone="amber"
            onChange={setBlackout}
          />

          <div className="grid grid-cols-4 gap-1.5 mt-2">
            {PRESETS.map((preset) => {
              const active = settings.blackout_pct === preset;
              return (
                <button
                  key={preset}
                  type="button"
                  onClick={() => setBlackout(preset)}
                  className={`h-6 rounded-md text-[11px] font-medium tabular-nums border pressable ${
                    active
                      ? "bg-[#F0B44C]/22 border-[#F0B44C]/55 text-[#F8D07A]"
                      : "bg-white/[0.04] border-white/[0.07] text-[#A1ABB8] hover:text-white hover:bg-white/[0.08]"
                  }`}
                >
                  {preset}%
                </button>
              );
            })}
          </div>
        </div>

        {/* Center "مع بعض" / "Link Together" Connector */}
        <div className="relative flex items-center justify-center py-1.5">
          <div className="h-px flex-1 bg-white/[0.08]" aria-hidden="true" />
          <button
            type="button"
            onClick={() => setLinked(!settings.linked)}
            aria-pressed={settings.linked}
            className={`mx-2 h-7 px-3 rounded-full flex items-center gap-1.5 text-[11.5px] font-semibold border pressable ${
              settings.linked
                ? "bg-[#F0B44C] text-[#161108] border-[#F6C86F]"
                : "bg-white/[0.06] text-[#A1ABB8] border-white/[0.12] hover:text-white hover:bg-white/[0.11]"
            }`}
          >
            <LinkChainIcon linked={settings.linked} className="w-3.5 h-3.5" />
            <span>{settings.linked ? t.linkTogether : t.unlinkedLabel}</span>
          </button>
          <div className="h-px flex-1 bg-white/[0.08]" aria-hidden="true" />
        </div>

        {/* Control 2 — Hardware Brightness (DDC/CI) */}
        <div className="rounded-xl bg-white/[0.045] border border-white/[0.08] p-3">
          <div className="flex items-center justify-between gap-2 mb-2">
            <label
              htmlFor="brightness-slider"
              className="flex items-center gap-1.5 text-[12.5px] font-medium text-[#F4F6FA] min-w-0"
            >
              <SunBacklightIcon
                className={`w-4 h-4 shrink-0 ${
                  settings.linked ? "text-[#F0B44C]" : "text-[#7EC8E3]"
                }`}
              />
              <span className="truncate">{t.brightnessTitle}</span>
            </label>

            <div className="flex items-center gap-2 shrink-0">
              {anySelectedSupportsDdc ? (
                <span className="tabular-nums text-[10.5px] text-[#A1ABB8]">
                  {t.baselinePrefix} {effective_baseline_pct}%
                </span>
              ) : null}

              <span
                className={`tabular-nums text-[13px] font-semibold ${
                  settings.linked ? "text-[#F5C569]" : "text-[#7EC8E3]"
                }`}
              >
                {settings.hardware_brightness_pct}%
              </span>

              <button
                type="button"
                role="switch"
                aria-checked={settings.hardware_brightness_enabled}
                aria-label={t.toggleBrightnessEngine}
                onClick={() =>
                  setHardwareEnabled(!settings.hardware_brightness_enabled)
                }
                className={`w-8 h-4.5 rounded-full p-0.5 border pressable ${
                  settings.hardware_brightness_enabled
                    ? settings.linked
                      ? "bg-[#F0B44C] border-[#F0B44C]"
                      : "bg-[#7EC8E3] border-[#7EC8E3]"
                    : "bg-white/[0.10] border-white/[0.14]"
                }`}
              >
                <span
                  className={`block w-3 h-3 rounded-full switch-thumb ${
                    settings.hardware_brightness_enabled
                      ? "bg-[#121418] translate-x-3.5 rtl:-translate-x-3.5"
                      : "bg-[#F4F6FA] translate-x-0"
                  }`}
                />
              </button>
            </div>
          </div>

          <GlassSlider
            id="brightness-slider"
            label={t.brightnessTitle}
            value={settings.hardware_brightness_pct}
            disabled={brightnessDisabled}
            tone={settings.linked ? "amber" : "cyan"}
            onChange={setBrightness}
          />

          {!anySelectedSupportsDdc && hasSelectedMonitors ? (
            <p className="mt-1.5 text-[11px] text-[#D7B57E]/90 leading-snug">
              {t.ddcUnsupported}
            </p>
          ) : !settings.hardware_brightness_enabled ? (
            <p className="mt-1.5 text-[11px] text-[#A1ABB8] leading-snug">
              {t.ddcDisabledHint}
            </p>
          ) : null}
        </div>
      </section>

      {/* Monitor Selector Chips */}
      <section className="grow shrink-0 flex flex-col gap-1.5">
        <div className="flex items-center justify-between">
          <h2 className="text-[11.5px] font-medium text-[#A1ABB8]">
            {t.monitorsHeading}
          </h2>
          <button
            type="button"
            onClick={refreshMonitors}
            disabled={refreshing}
            aria-label={t.refreshMonitors}
            title={t.refreshMonitors}
            className="w-6 h-6 rounded-md flex items-center justify-center text-[#A1ABB8] hover:text-white hover:bg-white/[0.08] disabled:opacity-40 pressable"
          >
            <RefreshIcon className="w-3.5 h-3.5" />
          </button>
        </div>

        <div className="flex flex-col gap-1.5 overflow-y-auto pr-0.5 max-h-[108px]">
          {monitors.map((mon) => {
            const active = selectedSet.has(mon.id);
            return (
              <button
                key={mon.id}
                type="button"
                onClick={() => toggleMonitor(mon.id)}
                aria-pressed={active}
                className={`w-full flex items-center justify-between gap-2 px-2.5 py-1.5 rounded-lg border text-start pressable ${
                  active
                    ? "bg-[#F0B44C]/14 border-[#F0B44C]/45 text-[#F4F6FA]"
                    : "bg-white/[0.03] border-white/[0.08] text-[#A1ABB8] hover:bg-white/[0.06] hover:text-white"
                }`}
              >
                <div className="flex items-center gap-2 min-w-0">
                  <MonitorIcon
                    className={`w-3.5 h-3.5 shrink-0 ${
                      active ? "text-[#F0B44C]" : "text-white/45"
                    }`}
                  />
                  <span dir="auto" className="text-[12px] font-medium truncate">
                    {mon.friendly_name}
                  </span>
                  {mon.is_primary ? (
                    <span className="px-1.5 py-0.5 rounded text-[10px] bg-white/[0.08] text-[#A1ABB8] shrink-0">
                      {t.primaryTag}
                    </span>
                  ) : null}
                </div>

                <div className="flex items-center gap-1.5 shrink-0">
                  <span dir="ltr" className="tabular-nums text-[10.5px] text-[#A1ABB8]">
                    {mon.width}×{mon.height}
                  </span>
                  {mon.supports_ddc ? (
                    <span
                      className="px-1 py-0.5 rounded text-[9.5px] font-semibold bg-[#7EC8E3]/15 text-[#7EC8E3]"
                      title="DDC/CI"
                    >
                      {t.ddcTag}
                    </span>
                  ) : null}
                </div>
              </button>
            );
          })}
        </div>

        {!hasSelectedMonitors ? (
          <p className="text-[11px] text-[#D7B57E]">{t.noMonitorSelected}</p>
        ) : allSelected ? (
          <p className="text-[11px] text-[#A1ABB8] leading-snug">{t.allMonitorsSelected}</p>
        ) : null}
      </section>

      {/* Footer Controls */}
      <footer className="shrink-0 pt-2.5 mt-2 border-t border-white/[0.08] flex flex-col gap-2">
        {error ? (
          <p
            role="alert"
            title={hotkey_error ?? undefined}
            className="text-[11px] text-rose-300 leading-snug"
          >
            {t[error]}
          </p>
        ) : null}

        <div className="flex items-center justify-between gap-1.5">
          {/* Rebindable Global Hotkey */}
          <button
            type="button"
            onClick={() => {
              setLocalError(null);
              setRecordingHotkey((v) => !v);
            }}
            aria-label={t.hotkeyLabel}
            className={`h-7 px-2.5 rounded-lg text-[11px] font-medium border tabular-nums whitespace-nowrap pressable ${
              recordingHotkey
                ? "bg-[#F0B44C]/22 border-[#F0B44C] text-[#F8D07A]"
                : "bg-white/[0.05] border-white/[0.09] text-white/85 hover:bg-white/[0.10]"
            }`}
          >
            <span dir="ltr">
              {recordingHotkey
                ? t.hotkeyRecording
                : formatHotkeyDisplay(settings.hotkey)}
            </span>
          </button>

          {/* Start with Windows */}
          <button
            type="button"
            onClick={toggleStartup}
            aria-pressed={launch_on_startup}
            className={`h-7 px-2.5 rounded-lg text-[11px] font-medium border whitespace-nowrap pressable ${
              launch_on_startup
                ? "bg-white/[0.12] border-white/[0.22] text-[#F4F6FA]"
                : "bg-white/[0.04] border-white/[0.08] text-[#A1ABB8] hover:text-white"
            }`}
          >
            {t.startupLabel}
          </button>

          {/* Quit (Restores Brightness) */}
          <button
            type="button"
            onClick={quitApp}
            title={t.quitTitle}
            className="h-7 px-2.5 rounded-lg text-[11px] font-medium bg-white/[0.05] hover:bg-rose-500/20 border border-white/[0.08] hover:border-rose-400/40 text-white/75 hover:text-rose-200 pressable"
          >
            {t.quitLabel}
          </button>
        </div>
      </footer>
    </main>
  );
}
