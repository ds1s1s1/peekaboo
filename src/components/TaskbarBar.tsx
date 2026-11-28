import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type MouseEvent,
  type WheelEvent,
} from "react";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";

import { COPY } from "../i18n";
import type { UiSnapshot } from "../types";
import { GlassSlider } from "./GlassSlider";
import {
  ChevronUpIcon,
  EclipseIcon,
  GripDotsIcon,
  PowerIcon,
} from "./Icons";

interface TaskbarBarProps {
  snapshot: UiSnapshot;
  onUpdate: (next: UiSnapshot) => void;
}

export function TaskbarBar({ snapshot, onUpdate }: TaskbarBarProps) {
  const { settings } = snapshot;
  const t = COPY[settings.language];
  const [hovered, setHovered] = useState(false);
  const rootRef = useRef<HTMLDivElement>(null);

  // If pointer leaves while dragging the inline slider, collapse once mouse button releases outside
  useEffect(() => {
    if (!hovered) return;
    const onPointerUp = (e: PointerEvent) => {
      const el = rootRef.current;
      if (!el) return;
      const r = el.getBoundingClientRect();
      const inside =
        e.clientX >= r.left &&
        e.clientX <= r.right &&
        e.clientY >= r.top &&
        e.clientY <= r.bottom;
      if (!inside) setHovered(false);
    };
    window.addEventListener("pointerup", onPointerUp);
    return () => window.removeEventListener("pointerup", onPointerUp);
  }, [hovered]);

  const handleToggleEnabled = useCallback(async () => {
    const next = await invoke<UiSnapshot>("set_enabled", {
      enabled: !settings.enabled,
    });
    onUpdate(next);
  }, [settings.enabled, onUpdate]);

  const handleSlider = useCallback(
    async (pct: number) => {
      const next = await invoke<UiSnapshot>("set_blackout", { pct });
      onUpdate(next);
    },
    [onUpdate]
  );

  const handleOpenFlyout = useCallback(async () => {
    await invoke("toggle_flyout");
  }, []);

  const handleWheel = useCallback(
    async (e: WheelEvent<HTMLDivElement>) => {
      e.preventDefault();
      const delta = e.deltaY < 0 ? 5 : -5;
      const next = await invoke<UiSnapshot>("adjust_quick_delta", { delta });
      onUpdate(next);
    },
    [onUpdate]
  );

  const handleResetDock = useCallback(async () => {
    const next = await invoke<UiSnapshot>("reset_bar_position");
    onUpdate(next);
  }, [onUpdate]);

  // Fix ponytail #1: handle double-click reset directly on mouseDown so Win32 startDragging never swallows it
  const handleGripMouseDown = useCallback(
    async (e: MouseEvent<HTMLButtonElement>) => {
      if (e.button !== 0) return;
      if (e.detail >= 2) {
        e.preventDefault();
        await handleResetDock();
        return;
      }
      const win = getCurrentWebviewWindow();
      try {
        await win.startDragging();
        const pos = await win.outerPosition();
        const next = await invoke<UiSnapshot>("save_bar_position", {
          x: pos.x,
        });
        onUpdate(next);
      } catch {
        // Ignore canceled drag
      }
    },
    [handleResetDock, onUpdate]
  );

  const activeColor = settings.enabled ? "text-[#F5C569]" : "text-white/85";
  const barFillColor = settings.enabled ? "bg-[#F0B44C]" : "bg-white/45";
  const progressScale = Math.max(0, Math.min(100, settings.blackout_pct)) / 100;

  return (
    <div
      ref={rootRef}
      onMouseEnter={() => setHovered(true)}
      onMouseLeave={(e) => {
        if (e.buttons === 0) setHovered(false);
      }}
      onWheel={handleWheel}
      className={`h-screen w-screen flex items-center justify-center rounded-full px-1.5 text-[#F4F6FA] ${
        hovered
          ? "inline-taskbar-hover border border-white/[0.12]"
          : "bg-transparent border border-transparent"
      }`}
    >
      {hovered ? (
        /* Hover / Interactive Clear Glass capsule */
        <div className="w-full flex items-center gap-1">
          <button
            type="button"
            onMouseDown={handleGripMouseDown}
            title={t.dragBarTip}
            aria-label={t.dragBarTip}
            className="w-3.5 h-6 shrink-0 flex items-center justify-center rounded-full text-white/45 hover:text-white/85 cursor-grab active:cursor-grabbing pressable"
          >
            <GripDotsIcon className="w-2.5 h-3" />
          </button>

          <button
            type="button"
            onClick={handleToggleEnabled}
            aria-label={t.masterToggle}
            aria-pressed={settings.enabled}
            title={t.masterToggle}
            className={`w-5.5 h-5.5 shrink-0 rounded-full flex items-center justify-center pressable ${
              settings.enabled
                ? "bg-[#F0B44C] text-[#141008]"
                : "bg-white/[0.10] text-white/80 hover:bg-white/[0.18]"
            }`}
          >
            <PowerIcon className="w-3 h-3" />
          </button>

          <div className="flex-1 min-w-0">
            <GlassSlider
              id="bar-quick-slider"
              label={t.quickSliderLabel}
              value={settings.blackout_pct}
              tone="amber"
              compact
              onChange={handleSlider}
            />
          </div>

          <span className="tabular-nums text-[10.5px] font-semibold text-white/90 w-6.5 text-center shrink-0">
            {settings.blackout_pct}%
          </span>

          <button
            type="button"
            onClick={handleOpenFlyout}
            aria-label={t.expandFlyout}
            title={t.expandFlyout}
            className="w-5.5 h-5.5 shrink-0 rounded-full flex items-center justify-center bg-white/[0.08] text-white/80 hover:bg-white/[0.18] hover:text-white pressable"
          >
            <ChevronUpIcon className="w-3 h-3" />
          </button>
        </div>
      ) : (
        /* Resting frameless 100% transparent inline taskbar readout */
        <button
          type="button"
          onClick={handleOpenFlyout}
          aria-label={t.expandFlyout}
          className="inline-readout-shadow flex flex-col items-center justify-center gap-[3px] px-2 py-0.5 rounded-full bg-transparent pressable"
        >
          <div className="flex items-center gap-1.5 leading-none">
            <EclipseIcon className={`w-3.5 h-3.5 shrink-0 ${activeColor}`} />
            <span className="tabular-nums text-[12px] font-semibold tracking-[-0.01em] text-[#F4F6FA]">
              {settings.blackout_pct}%
            </span>
            {settings.linked ? (
              <span
                className={`w-1.5 h-1.5 rounded-full shrink-0 ${
                  settings.enabled ? "bg-[#F0B44C]" : "bg-white/40"
                }`}
                aria-hidden="true"
              />
            ) : null}
          </div>

          {/* Ultra-thin 2px accent underline progress bar */}
          <div className="w-14 h-[2px] rounded-full bg-white/[0.20] overflow-hidden">
            <div
              className={`h-full w-full rounded-full origin-left rtl:origin-right ${barFillColor}`}
              style={{ transform: `scaleX(${progressScale})` }}
            />
          </div>
        </button>
      )}
    </div>
  );
}
