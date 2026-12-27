<div align="center">
<a name="readme-top"></a>

[English](README.md) &middot; **العربية**

<br/>

<img src="src-tauri/icons/icon.png" width="88" height="88" alt="أيقونة بيكابو">

<br/>

# بيكابو (Peekaboo)

### تعتيم الشاشات الثانوية وخفض سطوع الإضاءة الخلفية الحقيقي عبر DDC/CI بضغطة واحدة.

أداة سطح مكتب خفيفة جدًا لويندوز 10 و11 مبنية بلغة **Rust** وإطار **Tauri v2**، مع طبقات Win32 أصلية لا تعيق النقر، وتحكم حقيقي في إضاءة الشاشة عبر **DDC/CI**، ووحدة شفافة مدمجة داخل شريط المهام، ودعم كامل للغتين **العربية RTL والإنجليزية LTR**.

<br/>

[![Download Peekaboo-Setup.exe][badge-download]][releases-latest]

<br/>

[![Latest Release][badge-version]][releases-latest] &nbsp;
[![Windows 10/11 x64][badge-windows]][releases-latest] &nbsp;
[![Rust + Tauri v2][badge-stack]][tauri] &nbsp;
[![Zero-UAC Installer][badge-uac]](#التثبيت-والتحقق-من-sha-256) &nbsp;
[![Bilingual AR RTL / EN LTR][badge-bilingual]](#أبرز-المزايا)

<br/>

[أبرز المزايا](#أبرز-المزايا) &middot; [التثبيت والتحقق](#التثبيت-والتحقق-من-sha-256) &middot; [الأمان والخصوصية](#الأمان-والخصوصية) &middot; [البنية والتطوير](#البنية-والتطوير-المحلي) &middot; [الرخصة](#الرخصة)

</div>

<div dir="rtl">

> [!NOTE]
> يعمل **بيكابو** **أوفلاين بالكامل (100%)** بدون أي تتبع، ويستعيد السطوع الأصلي لكل شاشة تلقائيًا عند الإيقاف أو الخروج أو `Ctrl+C` (وبعد أي تعطل أو انقطاع كهرباء يعيد السطوع عند التشغيل التالي). لأنه أداة مجانية مفتوحة المصدر بدون شهادة توقيع تجارية، قد يظهر تنبيه SmartScreen مرة واحدة عند أول تشغيل — تحقق من بصمة `Peekaboo-Setup.exe` عبر `SHA256SUMS.txt` أو ابنِه من المصدر خلال دقائق.

---

## أبرز المزايا

| الميزة | الوظيفة |
| :--- | :--- |
| **تعتيم برمجي مزدوج (`0–100%`)** | ينشئ طبقات Win32 سوداء (`#000000`) لا تعيق النقر ولا تسرق التركيز وتغطي الشاشات الثانوية بما فيها شريط المهام، وتُخفى تمامًا عند `0%` بدون أي عبء على DWM. إذا اختيرت كل الشاشات يتوقف التعتيم عند `75%` حتى تظل عناصر التحكم مرئية. |
| **سطوع شاشة حقيقي (DDC/CI)** | يتصل بـ `dxva2.dll` عبر خيط Rust مخصص ومؤقّت (`45ms`) لخفض **الإضاءة الخلفية الفعلية** لشاشات IPS/VA وإزالة التوهج في الغرف المظلمة. |
| **زر «مع بعض» (الربط المشترك)** | يزامن التعتيم (`0% ← 100%`) وسطوع العتاد (`القيمة الأساسية ← 0%`) بشكل متناسب، أو يفصل بينهما للتحكم بكل شريط وحده. |
| **ودجت شريط المهام الشفاف** | مؤشر شفاف مدمج **داخل** شريط المهام بجانب سهم أيقونات النظام (`^`)، يُظهر شريط تحكم زجاجيًا عند التمرير ويدعم التعتيم الفوري **±5% بعجلة الفأرة**. |
| **دعم 4K والـ DPI المختلط (`PerMonitorV2`)** | يفعّل الوعي الكامل بـ DPI لكل شاشة مع إعادة ضبط الموضع عبر `SetWindowPos` ومعالجة `WM_DPICHANGED` واكتشاف تلقائي لجهة شريط المهام العربي RTL والإنجليزي LTR. |
| **اختصار عام واستعادة آمنة** | اختصار قابل لإعادة التخصيص (الافتراضي `Ctrl + Alt + D` ويعمل مع لوحة المفاتيح العربية والإنجليزية)، مع خيار التشغيل التلقائي واستعادة مضمونة للسطوع عند الخروج. |

<p align="left"><a href="#readme-top">&#9650; العودة للأعلى</a></p>

---

## التثبيت والتحقق من SHA-256

### 1. التنزيل
نزّل **`Peekaboo-Setup.exe`** و**`SHA256SUMS.txt`** من [آخر إصدار على GitHub][releases-latest].

### 2. التحقق من بصمة SHA-256 (PowerShell)

</div>

```powershell
Get-FileHash .\Peekaboo-Setup.exe -Algorithm SHA256
Get-Content .\SHA256SUMS.txt
```

<div dir="rtl">

تأكد من تطابق البصمة المطبوعة مع محتوى `SHA256SUMS.txt` بالكامل.

### 3. تثبيت بدون صلاحيات مسؤول وترقية سريعة
شغّل **`Peekaboo-Setup.exe`** (ويندوز 10 / 11 بمعمارية x64):
- يثبّت التطبيق لكل مستخدم داخل `%LOCALAPPDATA%\Peekaboo` (**دون الحاجة لصلاحيات مسؤول UAC**).
- التحديثات القادمة تكتشف التثبيت السابق تلقائيًا لـ **ترقية سريعة بنقرة واحدة** مع حفظ إعداداتك في `%APPDATA%\Peekaboo\settings.json`.
- لإلغاء التثبيت استخدم **إعدادات ويندوز ← التطبيقات المثبتة** أو `Uninstall-Peekaboo.cmd`. تبقى إعداداتك في `%APPDATA%\Peekaboo` ويمكنك حذف المجلد يدويًا إن أردت.

<p align="left"><a href="#readme-top">&#9650; العودة للأعلى</a></p>

---

## الأمان والخصوصية

| إجراء الحماية | الحالة | التحقق |
| :--- | :---: | :--- |
| **ASLR و64-bit High-Entropy VA** | `مفعّل` | `DYNAMICBASE` + `HIGHENTROPYVA` على `peekaboo.exe` و`Peekaboo-Setup.exe` |
| **حماية الذاكرة DEP / NX** | `مفعّل` | `NXCOMPAT` مفعّل في جميع ملفات الإصدار |
| **Control Flow Guard (CFG)** | `مفعّل` | مبني بـ `-C control-flow-guard` (`IMAGE_GUARD_CF_INSTRUMENTED`) |
| **منع تسريب مسارات الجهاز وPDB** | `نظيف` | يزيل `npm run release` كل مسارات `C:\Users\` ومجلد المشروع عبر `--remap-path-prefix` و`/PDBALTPATH` |
| **سياسة Tauri v2 CSP وصلاحيات صارمة** | `مطبّق` | `default-src 'self'`، بدون أذونات شاملة للصدفة أو الملفات |
| **حماية ZIP-Slip وعزل AppData** | `مطبّق` | فحص `enclosed_name()` ورفض التداخل مع `%APPDATA%\Peekaboo` |
| **أوفلاين 100% وبدون تتبع** | `مضمون` | صفر طلبات شبكة، صفر تحليلات، صفر بيانات اعتماد مضمّنة |

<p align="left"><a href="#readme-top">&#9650; العودة للأعلى</a></p>

---

## البنية والتطوير المحلي

</div>

```text
peekaboo/
├── src-tauri/           # نواة Rust: طبقات Win32 (dimmer.rs)، محرك DDC/CI (brightness.rs)،
│                        # اكتشاف الشاشات (monitors.rs)، ودعم شريط المهام RTL/LTR (window_fx.rs)
├── src/                 # واجهة React 19 + TypeScript + Tailwind v4 ثنائية اللغة + ودجت شريط المهام
├── installer/           # مثبّت Tauri v2 SFX مخصص بالوضع الداكن (Peekaboo-Setup.exe, PKBOSFX1)
├── tests/               # اختبارات الواجهة (النصوص، الاختصارات، النافذة) مع اختبارات Rust بجانب الكود
└── scripts/             # بناء الإصدار وتوليد الأيقونات الهندسية
```

<div dir="rtl">

**المتطلبات:** Rust 1.92+ (`x86_64-pc-windows-msvc`) وNode.js 22+ وnpm 10+ على ويندوز 10/11 x64.

</div>

```powershell
# Install dependencies
npm ci
npm --prefix installer ci

# Build both UIs and run all tests. They use fake monitors and temporary folders,
# so they never change your brightness, startup entry or installed copy.
npm test

# Lint & Clippy (zero warnings)
npm run lint
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo clippy --manifest-path installer/src-tauri/Cargo.toml --all-targets -- -D warnings

# Build release/Peekaboo-Setup.exe + release/SHA256SUMS.txt
npm run release
```

<div dir="rtl">

<p align="left"><a href="#readme-top">&#9650; العودة للأعلى</a></p>

---

## الرخصة

[MIT](./LICENSE) &copy; 2026 مساهمو Peekaboo (`ds1s1s1`).

</div>

<br/>

<div align="center">
<img src="src-tauri/icons/icon.png" width="44" height="44" alt="شعار بيكابو">
<br/><br/>
<sub>مبني بلغة Rust للتركيز في الغرف المظلمة. <a href="#readme-top">&#9650; العودة للأعلى</a></sub>
</div>

<!-- reference links -->

[releases-latest]: https://github.com/ds1s1s1/peekaboo/releases/latest
[tauri]: https://v2.tauri.app/

<!-- badges -->

[badge-download]: https://img.shields.io/badge/Download_Latest-Peekaboo--Setup.exe-F0B44C?style=for-the-badge&logo=windows&logoColor=141008&labelColor=14161D
[badge-version]: https://img.shields.io/badge/release-v1.0.1-F0B44C?style=for-the-badge&labelColor=14161D
[badge-windows]: https://img.shields.io/badge/Windows-10%20%7C%2011%20x64-F0B44C?style=for-the-badge&logo=windows&logoColor=white&labelColor=14161D
[badge-stack]: https://img.shields.io/badge/Rust-Tauri%20v2-7EC8E3?style=for-the-badge&logo=rust&logoColor=white&labelColor=14161D
[badge-uac]: https://img.shields.io/badge/Installer-Zero--UAC%20SFX-22C55E?style=for-the-badge&logo=shield&logoColor=white&labelColor=14161D
[badge-bilingual]: https://img.shields.io/badge/Bilingual-AR%20RTL%20%7C%20EN%20LTR-D9A441?style=for-the-badge&labelColor=14161D
