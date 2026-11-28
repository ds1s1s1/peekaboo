import type { Language } from "./types";

export interface Copy {
  appName: string;
  active: string;
  standby: string;
  masterToggle: string;
  blackoutTitle: string;
  brightnessTitle: string;
  linkTogether: string;
  unlinkedLabel: string;
  baselinePrefix: string;
  ddcUnsupported: string;
  ddcDisabledHint: string;
  monitorsHeading: string;
  refreshMonitors: string;
  primaryTag: string;
  ddcTag: string;
  noMonitorSelected: string;
  hotkeyLabel: string;
  hotkeyRecording: string;
  glassBarLabel: string;
  glassBarToggleTip: string;
  startupLabel: string;
  quitLabel: string;
  quitTitle: string;
  expandFlyout: string;
  dragBarTip: string;
  quickSliderLabel: string;
  toggleBrightnessEngine: string;
}

export const COPY: Record<Language, Copy> = {
  ar: {
    appName: "بيكابو",
    active: "مفعّل",
    standby: "متوقف",
    masterToggle: "تشغيل أو إيقاف التعتيم",
    blackoutTitle: "تعتيم الشاشة",
    brightnessTitle: "سطوع الشاشة الحقيقي",
    linkTogether: "مع بعض",
    unlinkedLabel: "منفصل",
    baselinePrefix: "الأصل",
    ddcUnsupported: "DDC/CI غير مدعوم على هذه الشاشة",
    ddcDisabledHint: "التحكم بسطوع الإضاءة متوقف — السطوع الأصلي محفوظ",
    monitorsHeading: "الشاشات المستهدفة",
    refreshMonitors: "تحديث الشاشات",
    primaryTag: "الرئيسية",
    ddcTag: "DDC",
    noMonitorSelected: "اختر شاشة واحدة على الأقل لتطبيق التعتيم",
    hotkeyLabel: "اختصار عام",
    hotkeyRecording: "اضغط الاختصار…",
    glassBarLabel: "الشريط الزجاجي",
    glassBarToggleTip: "إظهار أو إخفاء الشريط الزجاجي العائم",
    startupLabel: "مع ويندوز",
    quitLabel: "خروج",
    quitTitle: "إنهاء بيكابو واستعادة سطوع الشاشات الأصلي",
    expandFlyout: "فتح لوحة التحكم",
    dragBarTip: "اسحب لتحريك الشريط — انقر مرتين لإعادة الموضع",
    quickSliderLabel: "تحكم سريع بالتعتيم",
    toggleBrightnessEngine: "تفعيل التحكم بسطوع الإضاءة الحقيقي",
  },
  en: {
    appName: "Peekaboo",
    active: "Active",
    standby: "Off",
    masterToggle: "Toggle Peekaboo dimming",
    blackoutTitle: "Screen Blackout",
    brightnessTitle: "Hardware Brightness",
    linkTogether: "Link Together",
    unlinkedLabel: "Independent",
    baselinePrefix: "Base",
    ddcUnsupported: "DDC/CI not supported on this display",
    ddcDisabledHint: "Backlight control paused — original brightness restored",
    monitorsHeading: "Target Displays",
    refreshMonitors: "Refresh displays",
    primaryTag: "Primary",
    ddcTag: "DDC",
    noMonitorSelected: "Select at least one display to dim",
    hotkeyLabel: "Global hotkey",
    hotkeyRecording: "Press shortcut…",
    glassBarLabel: "Glass Bar",
    glassBarToggleTip: "Show or hide the Clear Glass Taskbar Bar",
    startupLabel: "Start with Windows",
    quitLabel: "Quit",
    quitTitle: "Quit Peekaboo and restore original monitor brightness",
    expandFlyout: "Open controls",
    dragBarTip: "Drag to reposition — double-click to reset dock",
    quickSliderLabel: "Quick dim slider",
    toggleBrightnessEngine: "Toggle hardware backlight control",
  },
};

export function formatHotkeyDisplay(combo: string): string {
  return combo
    .split("+")
    .map((part) => {
      const p = part.trim();
      if (p === "Control") return "Ctrl";
      if (p === "Meta") return "Win";
      if (p.startsWith("Key")) return p.slice(3);
      if (p.startsWith("Digit")) return p.slice(5);
      return p;
    })
    .join(" + ");
}

const IGNORED_CODES = new Set([
  "ControlLeft",
  "ControlRight",
  "AltLeft",
  "AltRight",
  "ShiftLeft",
  "ShiftRight",
  "MetaLeft",
  "MetaRight",
  "CapsLock",
  "Tab",
]);

/** Captures a layout-independent physical KeyboardEvent.code combo so Arabic keyboard works seamlessly. */
export function buildPhysicalHotkey(e: KeyboardEvent): string | null {
  if (IGNORED_CODES.has(e.code)) return null;
  const mods: string[] = [];
  if (e.ctrlKey) mods.push("Control");
  if (e.altKey) mods.push("Alt");
  if (e.shiftKey) mods.push("Shift");
  if (e.metaKey) mods.push("Meta");
  if (mods.length === 0) return null;

  const validKey =
    /^Key[A-Z]$/.test(e.code) ||
    /^Digit[0-9]$/.test(e.code) ||
    /^F([1-9]|1[0-2])$/.test(e.code) ||
    e.code === "Space" ||
    e.code === "Backquote" ||
    e.code === "Minus" ||
    e.code === "Equal";

  if (!validKey) return null;
  return [...mods, e.code].join("+");
}
