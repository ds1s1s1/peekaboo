export type Lang = "ar" | "en";

export interface InstallerCopy {
  brand: string;
  setupLabel: string;
  splashTagline: string;
  steps: {
    welcome: string;
    options: string;
    installing: string;
    complete: string;
  };
  welcomeTitle: string;
  upgradeTitle: string;
  welcomeSubtitle: string;
  upgradeSubtitle: string;
  expressInstall: string;
  expressUpgrade: string;
  customize: string;
  highlights: { title: string; desc: string }[];
  optionsTitle: string;
  installFolder: string;
  browse: string;
  freeSpace: string;
  requiredSpace: string;
  desktopShortcut: string;
  startMenuShortcut: string;
  launchStartup: string;
  cleanInstallTitle: string;
  cleanInstallDesc: string;
  preserveBadge: string;
  back: string;
  installNow: string;
  installingTitle: string;
  installingSubtitle: string;
  cancel: string;
  cancelling: string;
  retry: string;
  installFailed: string;
  launchFailed: string;
  skipIntro: string;
  minimize: string;
  close: string;
  completeTitle: string;
  completeSubtitle: string;
  launchApp: string;
  finish: string;
  zeroUacNote: string;
}

// \u2066 and \u2069 keep a path or a size left to right inside Arabic text
export const COPY: Record<Lang, InstallerCopy> = {
  ar: {
    brand: "بيكابو",
    setupLabel: "مثبّت ويندوز",
    splashTagline: "تعتيم الشاشات الثانوية وسطوع الإضاءة الحقيقي",
    steps: {
      welcome: "الترحيب",
      options: "الخيارات",
      installing: "التثبيت",
      complete: "اكتمل",
    },
    welcomeTitle: "تثبيت بيكابو",
    upgradeTitle: "ترقية بيكابو السريعة",
    welcomeSubtitle:
      "أداة ويندوز فائقة الخفّة بلغة Rust لتعتيم الشاشات الثانوية وخفض سطوع الإضاءة الخلفية الحقيقي عبر DDC/CI بضغطة واحدة.",
    upgradeSubtitle:
      "تم اكتشاف تثبيت سابق — الترقية تحفظ جميع إعداداتك واختصاراتك في \u2066%APPDATA%\\Peekaboo\u2069 تلقائياً.",
    expressInstall: "تثبيت سريع",
    expressUpgrade: "ترقية سريعة",
    customize: "تخصيص الخيارات",
    highlights: [
      {
        title: "تعتيم + سطوع حقيقي مع بعض",
        desc: "طبقة تعتيم سوداء غير معيقة للنقر مع تحكم حقيقي بإضاءة الشاشة عبر DDC/CI.",
      },
      {
        title: "شريط مهام زجاجي مدمج",
        desc: "ودجت شفاف داخل شريط المهام مع تمرير العجلة للتعتيم الفوري ±5%.",
      },
      {
        title: "استعادة تلقائية آمنة",
        desc: "يعيد سطوع شاشاتك الأصلي عند الإيقاف أو الخروج، وعند التشغيل التالي بعد أي إغلاق مفاجئ.",
      },
    ],
    optionsTitle: "خيارات التثبيت",
    installFolder: "مجلد التثبيت",
    browse: "استعراض",
    freeSpace: "المساحة المتوفرة",
    requiredSpace: "المطلوب \u2066~10 MB\u2069",
    desktopShortcut: "إنشاء اختصار على سطح المكتب",
    startMenuShortcut: "إضافة إلى قائمة ابدأ",
    launchStartup: "تشغيل بيكابو تلقائياً مع ويندوز",
    cleanInstallTitle: "تثبيت نظيف (حذف الإعدادات السابقة)",
    cleanInstallDesc: "يمسح \u2066%APPDATA%\\Peekaboo\\settings.json\u2069 ويعيد الإعدادات الافتراضية.",
    preserveBadge: "إعداداتك في \u2066%APPDATA%\\Peekaboo\u2069 محفوظة",
    back: "رجوع",
    installNow: "تثبيت الآن",
    installingTitle: "جارٍ تثبيت بيكابو…",
    installingSubtitle: "فك الملفات وتهيئة الاختصارات بدون الحاجة لصلاحيات المسؤول.",
    cancel: "إلغاء",
    cancelling: "جارٍ الإلغاء…",
    retry: "إعادة المحاولة",
    installFailed: "تعذّر إكمال التثبيت",
    launchFailed: "تعذّر تشغيل بيكابو",
    skipIntro: "تخطّي المقدمة",
    minimize: "تصغير",
    close: "إغلاق",
    completeTitle: "اكتمل التثبيت بنجاح",
    completeSubtitle:
      "بيكابو جاهز الآن. استخدم الاختصار العام Ctrl + Alt + D أو الشريط المدمج في شريط المهام في أي وقت.",
    launchApp: "تشغيل بيكابو الآن",
    finish: "إنهاء",
    zeroUacNote: "تثبيت للمستخدم الحالي — بدون UAC · بدون إضافات",
  },
  en: {
    brand: "Peekaboo",
    setupLabel: "Windows Setup",
    splashTagline: "Secondary-monitor blackout & true hardware backlight dimming",
    steps: {
      welcome: "Welcome",
      options: "Options",
      installing: "Installing",
      complete: "Complete",
    },
    welcomeTitle: "Install Peekaboo",
    upgradeTitle: "Express Upgrade Ready",
    welcomeSubtitle:
      "Ultra-lightweight Rust desktop utility for click-through secondary monitor blackout and real DDC/CI hardware backlight dimming.",
    upgradeSubtitle:
      "Existing installation detected — Express Upgrade keeps your settings in %APPDATA%\\Peekaboo completely intact.",
    expressInstall: "Express Install",
    expressUpgrade: "Express Upgrade",
    customize: "Customize",
    highlights: [
      {
        title: "Blackout + True DDC/CI Linked",
        desc: "Click-through Win32 blackout overlays synced with physical monitor backlight control.",
      },
      {
        title: "Inline Taskbar Widget",
        desc: "Frameless transparent indicator inside the taskbar with instant ±5% mouse-wheel control.",
      },
      {
        title: "Guaranteed Auto-Restore",
        desc: "Remembers the original hardware brightness and restores it on off or quit, or at the next start after a crash.",
      },
    ],
    optionsTitle: "Installation Options",
    installFolder: "Destination Folder",
    browse: "Browse",
    freeSpace: "Available space",
    requiredSpace: "Requires ~10 MB",
    desktopShortcut: "Create Desktop shortcut",
    startMenuShortcut: "Add Start Menu shortcut",
    launchStartup: "Launch Peekaboo on Windows startup",
    cleanInstallTitle: "Clean install (reset saved settings)",
    cleanInstallDesc: "Removes %APPDATA%\\Peekaboo\\settings.json and starts fresh.",
    preserveBadge: "Your settings in %APPDATA%\\Peekaboo will be preserved",
    back: "Back",
    installNow: "Install Now",
    installingTitle: "Installing Peekaboo…",
    installingSubtitle: "Extracting native binary and creating per-user shortcuts without UAC.",
    cancel: "Cancel",
    cancelling: "Cancelling…",
    retry: "Try Again",
    installFailed: "Setup couldn't finish",
    launchFailed: "Couldn't start Peekaboo",
    skipIntro: "Skip intro",
    minimize: "Minimize",
    close: "Close",
    completeTitle: "Peekaboo is Ready",
    completeSubtitle:
      "Installation finished cleanly. Use Ctrl + Alt + D or the inline taskbar widget anytime.",
    launchApp: "Launch Peekaboo",
    finish: "Finish",
    zeroUacNote: "Per-user install · Zero UAC · Zero telemetry",
  },
};
