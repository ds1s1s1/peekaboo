import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";

import { COPY, type Lang } from "./i18n";

type Step = "welcome" | "options" | "installing" | "complete";

interface EnvInfo {
  defaultDir: string;
  isUpgrade: boolean;
  installedVersion: string | null;
  targetVersion: string;
  savedLanguage: string | null;
  savedDesktopShortcut: boolean | null;
  savedStartMenuShortcut: boolean | null;
  savedLaunchStartup: boolean | null;
  freeMb: number;
  hasUserData: boolean;
}

interface ProgressPayload {
  percent: number;
  stepKey: string;
  phase: string;
  status: string;
  filesDone: number;
  filesTotal: number;
  speedMb: number;
  etaSec: number;
}

const STEP_ORDER: Step[] = ["welcome", "options", "installing", "complete"];

function PeekabooMark({ className = "w-7 h-7" }: { className?: string }) {
  return (
    <svg viewBox="0 0 24 24" fill="none" className={className} aria-hidden="true">
      <rect
        x="2"
        y="2"
        width="20"
        height="20"
        rx="6"
        fill="#141821"
        stroke="#F0B44C"
        strokeOpacity="0.38"
        strokeWidth="1.2"
      />
      <path
        fillRule="evenodd"
        clipRule="evenodd"
        d="M12 6.2a5.8 5.8 0 1 0 5.8 5.8A5.8 5.8 0 0 0 12 6.2Zm2.05 1.02a4.65 4.65 0 1 1-4.65 4.65 4.65 4.65 0 0 1 4.65-4.65Z"
        fill="#F0B44C"
      />
    </svg>
  );
}

function Toggle({
  checked,
  onChange,
  label,
  danger = false,
}: {
  checked: boolean;
  onChange: (next: boolean) => void;
  label: string;
  danger?: boolean;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      onClick={() => onChange(!checked)}
      className={`relative w-10 h-5.5 rounded-full p-0.5 border shrink-0 pressable ${
        checked
          ? danger
            ? "bg-rose-500/85 border-rose-400"
            : "bg-[#F0B44C] border-[#F6C86F]"
          : "bg-white/[0.10] border-white/[0.14]"
      }`}
    >
      <span
        className={`block w-4 h-4 rounded-full switch-thumb ${
          checked
            ? danger
              ? "bg-white translate-x-4.5 rtl:-translate-x-4.5"
              : "bg-[#141008] translate-x-4.5 rtl:-translate-x-4.5"
            : "bg-slate-200 translate-x-0"
        }`}
      />
    </button>
  );
}

export function App() {
  const [showSplash, setShowSplash] = useState(true);
  const [lang, setLang] = useState<Lang>("ar");
  const [step, setStep] = useState<Step>("welcome");

  const [env, setEnv] = useState<EnvInfo>({
    defaultDir: "%LOCALAPPDATA%\\Peekaboo",
    isUpgrade: false,
    installedVersion: null,
    targetVersion: "",
    savedLanguage: null,
    savedDesktopShortcut: null,
    savedStartMenuShortcut: null,
    savedLaunchStartup: null,
    freeMb: 0,
    hasUserData: false,
  });

  const [destDir, setDestDir] = useState("%LOCALAPPDATA%\\Peekaboo");
  const [freeMb, setFreeMb] = useState(0);
  const [desktopShortcut, setDesktopShortcut] = useState(true);
  const [startMenuShortcut, setStartMenuShortcut] = useState(true);
  const [launchStartup, setLaunchStartup] = useState(false);
  const [cleanInstall, setCleanInstall] = useState(false);

  const [progress, setProgress] = useState<ProgressPayload>({
    percent: 0,
    stepKey: "",
    phase: "runtime",
    status: "working",
    filesDone: 0,
    filesTotal: 1,
    speedMb: 0,
    etaSec: 0,
  });
  const [cancelling, setCancelling] = useState(false);
  const [installError, setInstallError] = useState<string | null>(null);

  const t = COPY[lang];
  const isAr = lang === "ar";

  // Smooth brief splash reveal (skippable on click or Escape)
  useEffect(() => {
    const id = window.setTimeout(() => setShowSplash(false), 950);
    return () => window.clearTimeout(id);
  }, []);

  useEffect(() => {
    document.documentElement.lang = lang;
    document.documentElement.dir = isAr ? "rtl" : "ltr";
  }, [lang, isAr]);

  useEffect(() => {
    void invoke<EnvInfo>("detect_environment")
      .then((info) => {
        setEnv(info);
        setDestDir(info.defaultDir);
        setFreeMb(info.freeMb);
        if (info.savedLanguage === "ar" || info.savedLanguage === "en") {
          setLang(info.savedLanguage);
        }
        if (typeof info.savedDesktopShortcut === "boolean") {
          setDesktopShortcut(info.savedDesktopShortcut);
        }
        if (typeof info.savedStartMenuShortcut === "boolean") {
          setStartMenuShortcut(info.savedStartMenuShortcut);
        }
        if (typeof info.savedLaunchStartup === "boolean") {
          setLaunchStartup(info.savedLaunchStartup);
        }
      })
      .catch(() => {});
  }, []);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    void listen<ProgressPayload>("install-progress", (ev) => {
      const p = ev.payload;
      if (p.status === "error") {
        setInstallError(p.stepKey);
        setCancelling(false);
        return;
      }
      setProgress(p);
      if (p.status === "cancelled") {
        setCancelling(false);
        setStep("welcome");
      } else if (p.status === "complete" || p.percent >= 100) {
        setCancelling(false);
        setStep("complete");
      }
    }).then((fn) => {
      unlisten = fn;
    });
    return () => {
      if (unlisten) unlisten();
    };
  }, []);

  const handleMinimize = useCallback(() => {
    void getCurrentWindow().minimize();
  }, []);

  // Instant 0ms close
  const handleClose = useCallback(() => {
    void invoke("close_installer").catch(() => getCurrentWindow().close());
  }, []);

  const handleBrowse = useCallback(async () => {
    try {
      const picked = await invoke<string | null>("pick_install_dir", {
        initial: destDir,
      });
      if (picked) {
        const finalDir = picked.toLowerCase().endsWith("\\peekaboo")
          ? picked
          : `${picked.replace(/[\\/]+$/, "")}\\Peekaboo`;
        setDestDir(finalDir);
        const mb = await invoke<number>("check_disk_space", { path: finalDir });
        setFreeMb(mb);
      }
    } catch {
      // ignore canceled dialog
    }
  }, [destDir]);

  const handleStartInstall = useCallback(
    async (forceClean = cleanInstall) => {
      setInstallError(null);
      setCancelling(false);
      setProgress({
        percent: 5,
        stepKey: "",
        phase: "runtime",
        status: "working",
        filesDone: 0,
        filesTotal: 1,
        speedMb: 0,
        etaSec: 0,
      });
      setStep("installing");
      try {
        await invoke("start_install", {
          options: {
            destDir,
            language: lang,
            cleanInstall: forceClean,
            desktopShortcut,
            startMenuShortcut,
            launchStartup,
          },
        });
      } catch (err) {
        setInstallError(String(err));
      }
    },
    [cleanInstall, destDir, desktopShortcut, lang, launchStartup, startMenuShortcut]
  );

  const handleCancel = useCallback(async () => {
    // The "cancelled" event goes back to the start; setup may also be past the point of stopping
    setCancelling(true);
    await invoke("cancel_install").catch(() => setCancelling(false));
  }, []);

  const handleLaunchApp = useCallback(async () => {
    setInstallError(null);
    try {
      await invoke("launch_installed_app", { path: destDir });
      await invoke("close_installer").catch(() => getCurrentWindow().close());
    } catch (err) {
      setInstallError(String(err));
    }
  }, [destDir]);

  const currentIdx = STEP_ORDER.indexOf(step);
  const railScale = step === "complete" ? 1 : currentIdx / (STEP_ORDER.length - 1);
  const freeGb = freeMb > 0 ? `${(freeMb / 1024).toFixed(1)} GB` : "—";

  return (
    <div className="relative flex h-screen w-screen flex-col overflow-hidden bg-[#07080C] text-[#F4F6FA] border border-white/[0.09]">
      {/* Pure CSS radial atmosphere — zero backdrop-blur stutter or terminal bleed-through */}
      <div className="pointer-events-none absolute inset-0 overflow-hidden" aria-hidden="true">
        <div className="pk-aurora-gold absolute -top-40 -start-36 h-[520px] w-[560px] rounded-full" />
        <div className="pk-aurora-cyan absolute -bottom-44 -end-36 h-[480px] w-[520px] rounded-full" />
      </div>

      {/* Launch Splash Reveal */}
      {showSplash ? (
        <button
          type="button"
          onClick={() => setShowSplash(false)}
          className="splash-fade absolute inset-0 z-40 flex flex-col items-center justify-center gap-3 bg-[#07080C] text-center cursor-pointer"
          aria-label={t.skipIntro}
        >
          <PeekabooMark className="h-16 w-16" />
          <div className="text-xl font-bold tracking-tight text-white">{t.brand}</div>
          <div className="text-xs text-[#A1ABB8]">{t.splashTagline}</div>
        </button>
      ) : null}

      {/* Opaque Frameless Title Bar */}
      <header
        data-tauri-drag-region
        className="relative z-20 flex h-12 shrink-0 items-center justify-between border-b border-white/[0.08] bg-[#0A0C12] px-4"
      >
        <div data-tauri-drag-region className="flex items-center gap-2.5">
          <PeekabooMark className="h-6.5 w-6.5 shrink-0" />
          <span className="text-sm font-bold tracking-tight text-white">{t.brand}</span>
          {env.targetVersion ? (
            <span className="rounded-md border border-[#F0B44C]/30 bg-[#F0B44C]/12 px-2 py-0.5 text-[10px] font-bold text-[#F7CF75] tabular-nums">
              v{env.targetVersion}
            </span>
          ) : null}
          <span className="text-xs text-[#A1ABB8]">· {t.setupLabel}</span>
        </div>

        <div className="flex items-center gap-1.5">
          <button
            type="button"
            onClick={() => setLang(isAr ? "en" : "ar")}
            disabled={step === "installing" && installError === null}
            className="h-7 px-2.5 rounded-lg border border-white/[0.10] bg-white/[0.04] text-[11px] font-semibold text-slate-200 hover:bg-white/[0.10] disabled:opacity-40 pressable"
          >
            {isAr ? "English" : "العربية"}
          </button>

          <button
            type="button"
            onClick={handleMinimize}
            aria-label={t.minimize}
            className="flex h-7 w-7 items-center justify-center rounded-lg text-slate-400 hover:bg-white/[0.08] hover:text-white pressable"
          >
            <svg viewBox="0 0 16 16" className="w-3.5 h-3.5" fill="none" aria-hidden="true">
              <path d="M3.5 8.5h9" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" />
            </svg>
          </button>

          <button
            type="button"
            onClick={handleClose}
            aria-label={t.close}
            className="flex h-7 w-7 items-center justify-center rounded-lg text-slate-400 hover:bg-rose-500/20 hover:text-rose-300 pressable"
          >
            <svg viewBox="0 0 16 16" className="w-3.5 h-3.5" fill="none" aria-hidden="true">
              <path
                d="M4 4l8 8M12 4l-8 8"
                stroke="currentColor"
                strokeWidth="1.6"
                strokeLinecap="round"
              />
            </svg>
          </button>
        </div>
      </header>

      {/* Main Split Stage */}
      <div className="relative z-10 flex min-h-0 flex-1">
        {/* Sidebar Progress Rail */}
        <aside className="flex w-[204px] shrink-0 flex-col justify-between border-e border-white/[0.07] bg-[#0A0C13] p-5">
          <div>
            <div className="mb-7 flex items-center gap-2.5">
              <PeekabooMark className="h-9 w-9 shrink-0" />
              <div className="min-w-0">
                <p className="truncate text-sm font-bold text-white">{t.brand}</p>
                <p className="truncate text-[11px] text-[#F5C569] tabular-nums">
                  {env.targetVersion ? `v${env.targetVersion}` : null}
                </p>
              </div>
            </div>

            <div className="relative flex flex-col gap-5">
              <div
                className="pointer-events-none absolute top-3 bottom-3 w-[2px] rounded-full bg-white/[0.08]"
                style={{ insetInlineStart: "11px" }}
              />
              <div
                className="pointer-events-none absolute top-3 bottom-3 w-[2px] origin-top rounded-full bg-[#F0B44C] rail-scale"
                style={{
                  insetInlineStart: "11px",
                  transform: `scaleY(${railScale})`,
                }}
              />

              {STEP_ORDER.map((s, idx) => {
                const done = idx < currentIdx || step === "complete";
                const active = idx === currentIdx;
                return (
                  <div key={s} className="relative flex items-center gap-3">
                    <span
                      className={`z-10 flex h-6 w-6 shrink-0 items-center justify-center rounded-full border text-[11px] font-bold tabular-nums ${
                        done
                          ? "bg-[#F0B44C] border-[#F6C86F] text-[#141008]"
                          : active
                            ? "bg-[#151822] border-[#F0B44C] text-[#F5C569]"
                            : "bg-[#0D1017] border-white/[0.14] text-white/40"
                      }`}
                    >
                      {done ? "✓" : idx + 1}
                    </span>
                    <span
                      className={`text-xs font-medium ${
                        active || done ? "text-white" : "text-[#8B95A5]"
                      }`}
                    >
                      {t.steps[s]}
                    </span>
                  </div>
                );
              })}
            </div>
          </div>

          <p className="text-[10.5px] leading-relaxed text-[#7E8796]">
            {t.zeroUacNote}
          </p>
        </aside>

        {/* Step Content Panel */}
        <main className="flex flex-1 flex-col justify-between gap-4 overflow-y-auto p-7 min-w-0">
          {step === "welcome" ? (
            <>
              <div className="flex flex-col gap-5">
                <div>
                  {env.isUpgrade && env.installedVersion ? (
                    <span className="inline-block mb-2 rounded-full border border-[#F0B44C]/35 bg-[#F0B44C]/12 px-2.5 py-0.5 text-[11px] font-semibold text-[#F7CF75] tabular-nums">
                      v{env.installedVersion} → v{env.targetVersion}
                    </span>
                  ) : null}
                  <h1 className="text-2xl font-bold tracking-tight text-white">
                    {env.isUpgrade ? t.upgradeTitle : t.welcomeTitle}
                  </h1>
                  <p className="mt-2 text-xs leading-relaxed text-[#A1ABB8]">
                    {env.isUpgrade ? t.upgradeSubtitle : t.welcomeSubtitle}
                  </p>
                </div>

                <div className="grid grid-cols-1 gap-2.5">
                  {t.highlights.map((item) => (
                    <div
                      key={item.title}
                      className="rounded-xl border border-white/[0.08] bg-[#10131B] px-4 py-3"
                    >
                      <p className="text-xs font-semibold text-white">{item.title}</p>
                      <p className="mt-0.5 text-[11.5px] text-[#98A2B3]">{item.desc}</p>
                    </div>
                  ))}
                </div>
              </div>

              <div className="flex items-center justify-between gap-3 pt-4 border-t border-white/[0.07]">
                <button
                  type="button"
                  onClick={() => setStep("options")}
                  className="h-10 px-4 rounded-xl border border-white/[0.12] bg-white/[0.04] text-xs font-semibold text-slate-200 hover:bg-white/[0.09] pressable"
                >
                  {t.customize}
                </button>
                <button
                  type="button"
                  onClick={() => handleStartInstall(false)}
                  className="h-10 px-6 rounded-xl bg-[#F0B44C] text-xs font-bold text-[#141008] hover:bg-[#F5C166] pressable"
                >
                  {env.isUpgrade ? t.expressUpgrade : t.expressInstall}
                </button>
              </div>
            </>
          ) : null}

          {step === "options" ? (
            <>
              <div className="flex flex-col gap-4">
                <h1 className="text-xl font-bold tracking-tight text-white">
                  {t.optionsTitle}
                </h1>

                {/* Install Directory */}
                <div className="rounded-xl border border-white/[0.08] bg-[#10131B] p-3.5">
                  <div className="flex items-center justify-between text-[11.5px] mb-2">
                    <span className="font-medium text-white">{t.installFolder}</span>
                    <span className="text-[#98A2B3] tabular-nums">
                      {t.freeSpace}: {freeGb} · {t.requiredSpace}
                    </span>
                  </div>
                  <div className="flex items-center gap-2">
                    <input
                      type="text"
                      value={destDir}
                      onChange={(e) => setDestDir(e.target.value)}
                      dir="ltr"
                      className="flex-1 h-9 rounded-lg border border-white/[0.10] bg-[#080A0F] px-3 text-xs text-slate-100"
                    />
                    <button
                      type="button"
                      onClick={handleBrowse}
                      className="h-9 px-3.5 rounded-lg border border-white/[0.12] bg-white/[0.05] text-xs font-semibold text-slate-200 hover:bg-white/[0.10] pressable"
                    >
                      {t.browse}
                    </button>
                  </div>
                </div>

                {/* Shortcut & Startup Toggles */}
                <div className="flex flex-col gap-2.5 rounded-xl border border-white/[0.08] bg-[#10131B] p-3.5">
                  <div className="flex items-center justify-between gap-3">
                    <span className="text-xs text-slate-200">{t.desktopShortcut}</span>
                    <Toggle
                      checked={desktopShortcut}
                      onChange={setDesktopShortcut}
                      label={t.desktopShortcut}
                    />
                  </div>
                  <div className="h-px bg-white/[0.06]" />
                  <div className="flex items-center justify-between gap-3">
                    <span className="text-xs text-slate-200">{t.startMenuShortcut}</span>
                    <Toggle
                      checked={startMenuShortcut}
                      onChange={setStartMenuShortcut}
                      label={t.startMenuShortcut}
                    />
                  </div>
                  <div className="h-px bg-white/[0.06]" />
                  <div className="flex items-center justify-between gap-3">
                    <span className="text-xs text-slate-200">{t.launchStartup}</span>
                    <Toggle
                      checked={launchStartup}
                      onChange={setLaunchStartup}
                      label={t.launchStartup}
                    />
                  </div>
                </div>

                {/* Clean install vs Preserve badge */}
                {env.hasUserData ? (
                  <div className="rounded-xl border border-white/[0.08] bg-[#10131B] p-3.5 flex items-center justify-between gap-3">
                    <div className="min-w-0">
                      <p className="text-xs font-medium text-slate-200">
                        {t.cleanInstallTitle}
                      </p>
                      <p className="text-[11px] text-[#98A2B3] mt-0.5">
                        {cleanInstall ? t.cleanInstallDesc : t.preserveBadge}
                      </p>
                    </div>
                    <Toggle
                      checked={cleanInstall}
                      onChange={setCleanInstall}
                      label={t.cleanInstallTitle}
                      danger
                    />
                  </div>
                ) : null}
              </div>

              <div className="flex items-center justify-between gap-3 pt-4 border-t border-white/[0.07]">
                <button
                  type="button"
                  onClick={() => setStep("welcome")}
                  className="h-10 px-4 rounded-xl border border-white/[0.12] bg-white/[0.04] text-xs font-semibold text-slate-200 hover:bg-white/[0.09] pressable"
                >
                  {t.back}
                </button>
                <button
                  type="button"
                  onClick={() => handleStartInstall(cleanInstall)}
                  className="h-10 px-6 rounded-xl bg-[#F0B44C] text-xs font-bold text-[#141008] hover:bg-[#F5C166] pressable"
                >
                  {t.installNow}
                </button>
              </div>
            </>
          ) : null}

          {step === "installing" ? (
            <>
              <div className="flex flex-1 flex-col items-center justify-center gap-5 text-center">
                <PeekabooMark className="h-14 w-14" />
                <div>
                  <h1 className="text-xl font-bold text-white">{t.installingTitle}</h1>
                  <p className="mt-1 text-xs text-[#98A2B3]">{t.installingSubtitle}</p>
                </div>

                <div className="w-full max-w-md">
                  <div className="flex items-center justify-between text-xs mb-2">
                    <span className="truncate text-[#A1ABB8] max-w-[260px]" dir="ltr">
                      {progress.stepKey || "Peekaboo.exe"}
                    </span>
                    <span className="font-bold text-[#F5C569] tabular-nums">
                      {progress.percent}%
                    </span>
                  </div>
                  <div className="h-2 w-full rounded-full bg-white/[0.10] overflow-hidden">
                    <div
                      className="h-full w-full rounded-full bg-[#F0B44C] origin-left rtl:origin-right rail-scale"
                      style={{ transform: `scaleX(${Math.min(100, progress.percent) / 100})` }}
                    />
                  </div>
                </div>

                {installError !== null ? (
                  <div
                    role="alert"
                    className="w-full max-w-md rounded-xl border border-rose-500/35 bg-rose-500/10 p-3 text-xs text-rose-200"
                  >
                    <p className="font-semibold">{t.installFailed}</p>
                    {installError !== "" ? (
                      <p dir="auto" className="mt-1 break-words">
                        {installError}
                      </p>
                    ) : null}
                  </div>
                ) : null}
              </div>

              <div className="flex items-center justify-end gap-3 pt-4 border-t border-white/[0.07]">
                {installError !== null ? (
                  <>
                    <button
                      type="button"
                      onClick={() => setStep("options")}
                      className="h-10 px-4 rounded-xl border border-white/[0.12] bg-white/[0.04] text-xs font-semibold text-slate-200 pressable"
                    >
                      {t.back}
                    </button>
                    <button
                      type="button"
                      onClick={() => handleStartInstall(cleanInstall)}
                      className="h-10 px-5 rounded-xl bg-[#F0B44C] text-xs font-bold text-[#141008] pressable"
                    >
                      {t.retry}
                    </button>
                  </>
                ) : (
                  <button
                    type="button"
                    onClick={handleCancel}
                    disabled={cancelling}
                    className="h-10 px-4 rounded-xl border border-white/[0.12] bg-white/[0.04] text-xs font-semibold text-slate-200 disabled:opacity-50 pressable"
                  >
                    {cancelling ? t.cancelling : t.cancel}
                  </button>
                )}
              </div>
            </>
          ) : null}

          {step === "complete" ? (
            <>
              <div className="flex flex-1 flex-col items-center justify-center gap-4 text-center">
                <div className="flex h-16 w-16 items-center justify-center rounded-2xl border border-[#F0B44C]/40 bg-[#F0B44C]/15 text-2xl font-bold text-[#F5C569]">
                  ✓
                </div>
                <h1 className="text-2xl font-bold text-white">{t.completeTitle}</h1>
                <p className="max-w-md text-xs leading-relaxed text-[#A1ABB8]">
                  {t.completeSubtitle}
                </p>
                <div
                  dir="ltr"
                  className="rounded-lg border border-white/[0.08] bg-[#10131B] px-3 py-1.5 text-[11px] text-[#98A2B3]"
                >
                  {destDir}
                </div>
                {installError !== null ? (
                  <p role="alert" className="text-xs text-rose-200">
                    {t.launchFailed}: <bdi>{installError}</bdi>
                  </p>
                ) : null}
              </div>

              <div className="flex items-center justify-between gap-3 pt-4 border-t border-white/[0.07]">
                <button
                  type="button"
                  onClick={handleClose}
                  className="h-10 px-5 rounded-xl border border-white/[0.12] bg-white/[0.04] text-xs font-semibold text-slate-200 hover:bg-white/[0.09] pressable"
                >
                  {t.finish}
                </button>
                <button
                  type="button"
                  onClick={handleLaunchApp}
                  className="h-10 px-6 rounded-xl bg-[#F0B44C] text-xs font-bold text-[#141008] hover:bg-[#F5C166] pressable"
                >
                  {t.launchApp}
                </button>
              </div>
            </>
          ) : null}
        </main>
      </div>
    </div>
  );
}
