import assert from "node:assert/strict";
import { after, test } from "node:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { createServer } from "vite";

const vite = await createServer({
  server: { middlewareMode: true, watch: null, hmr: false, ws: false },
  appType: "custom",
  logLevel: "error",
  optimizeDeps: { noDiscovery: true },
});
after(() => vite.close());

const { COPY, buildPhysicalHotkey, formatHotkeyDisplay } = await vite.ssrLoadModule("/src/i18n.ts");
const { Flyout } = await vite.ssrLoadModule("/src/components/Flyout.tsx");
const setup = await vite.ssrLoadModule("/installer/src/i18n.ts");

const press = (code, ...mods) =>
  buildPhysicalHotkey({
    code,
    ctrlKey: mods.includes("ctrl"),
    altKey: mods.includes("alt"),
    shiftKey: mods.includes("shift"),
    metaKey: mods.includes("win"),
  });

const monitor = (id, extra = {}) => ({
  id,
  device_name: id,
  friendly_name: `Screen ${id}`,
  width: 1920,
  height: 1080,
  dpi_scale: 1,
  bounds: { x: 0, y: 0, width: 1920, height: 1080 },
  is_primary: false,
  supports_ddc: true,
  current_hardware_brightness: 50,
  baseline_brightness: 80,
  ...extra,
});

const render = ({ settings, ...rest } = {}) =>
  renderToStaticMarkup(
    createElement(Flyout, {
      onUpdate() {},
      snapshot: {
        monitors: [monitor("A", { is_primary: true }), monitor("B")],
        launch_on_startup: false,
        effective_baseline_pct: 80,
        hotkey_error: null,
        ...rest,
        settings: {
          enabled: true,
          blackout_pct: 85,
          hardware_brightness_pct: 20,
          hardware_brightness_enabled: true,
          linked: true,
          target_monitors: ["B"],
          targets_initialized: true,
          show_taskbar_bar: true,
          bar_offset_x: null,
          hotkey: "Control+Alt+KeyD",
          language: "en",
          ...settings,
        },
      },
    })
  );

/** What React writes into the page for `text`. */
const html = (text) => renderToStaticMarkup(text);

for (const [name, copy] of [
  ["app", COPY],
  ["setup", setup.COPY],
]) {
  test(`${name}: every text exists in Arabic and English`, () => {
    const flat = (value, path = "") =>
      typeof value === "string"
        ? [[path, value]]
        : Object.entries(value).flatMap(([key, child]) => flat(child, `${path}/${key}`));
    const [ar, en] = [flat(copy.ar), flat(copy.en)];
    assert.deepEqual(ar.map(([key]) => key), en.map(([key]) => key));
    for (const [key, text] of [...ar, ...en]) assert.ok(text.trim(), `${key} is empty`);
    for (const [key, text] of ar) {
      assert.ok(/[\u0600-\u06FF]/.test(text) || text === "DDC", `${key} is not Arabic: ${text}`);
    }
  });
}

test("hotkeys use the physical key, so they work on an Arabic keyboard", () => {
  assert.equal(press("KeyD", "ctrl", "alt"), "Control+Alt+KeyD");
  assert.equal(press("Digit1", "ctrl", "shift"), "Control+Shift+Digit1");
  assert.equal(press("F9", "shift"), "Shift+F9");
  assert.equal(press("Space", "win"), "Meta+Space");
});

test("keys that would break normal typing are refused as hotkeys", () => {
  for (const [code, ...mods] of [
    ["KeyD"],
    ["F9"],
    ["KeyD", "shift"],
    ["Digit1", "shift"],
    ["Space", "shift"],
    ["ControlLeft", "ctrl"],
    ["Tab", "alt"],
    ["Delete", "ctrl", "alt"],
    ["F13", "ctrl"],
  ]) {
    assert.equal(press(code, ...mods), null, `accepted ${mods.join("+")}+${code}`);
  }
});

test("hotkeys are shown the way keyboards label them", () => {
  assert.equal(formatHotkeyDisplay("Control+Alt+KeyD"), "Ctrl + Alt + D");
  assert.equal(formatHotkeyDisplay("Meta+Digit5"), "Win + 5");
  assert.equal(formatHotkeyDisplay("Control+Minus"), "Ctrl + -");
  assert.equal(formatHotkeyDisplay("Control+Equal"), "Ctrl + =");
  assert.equal(formatHotkeyDisplay("Control+Backquote"), "Ctrl + `");
});

test("the flyout shows the current levels to screen readers too", () => {
  const page = render();
  assert.match(page, /id="blackout-slider"[^>]*aria-valuetext="85%"/);
  assert.match(page, /id="brightness-slider"[^>]*aria-valuetext="20%"/);
  assert.match(page, /Ctrl \+ Alt \+ D/);
});

test("resolutions stay left to right in Arabic", () => {
  const page = render({ settings: { language: "ar" } });
  assert.match(page, /<span dir="ltr"[^>]*>1920×1080<\/span>/);
});

test("the flyout says why dimming does nothing or stops early", () => {
  const none = render({ settings: { target_monitors: [] } });
  assert.ok(none.includes(html(COPY.en.noMonitorSelected)));

  const all = render({ settings: { target_monitors: ["A", "B"] } });
  assert.ok(all.includes(html(COPY.en.allMonitorsSelected)));

  const some = render();
  assert.ok(!some.includes(html(COPY.en.noMonitorSelected)));
  assert.ok(!some.includes(html(COPY.en.allMonitorsSelected)));
});

test("a monitor without DDC/CI keeps the blackout and loses only the brightness slider", () => {
  const page = render({
    monitors: [monitor("A", { is_primary: true }), monitor("B", { supports_ddc: false })],
  });
  assert.ok(page.includes(html(COPY.en.ddcUnsupported)));
  assert.match(page, /<input[^>]*id="brightness-slider"[^>]* disabled=""/);
  assert.doesNotMatch(page, /<input[^>]*id="blackout-slider"[^>]* disabled=""/);
});

test("a failed hotkey is explained in the user's language, not with the system's text", () => {
  const page = render({
    settings: { language: "ar" },
    hotkey_error: "HotKey already registered: HotKey { mods: CONTROL }",
  });
  assert.ok(page.includes(COPY.ar.hotkeyFailed));
  // The original text is only in the tooltip
  assert.ok(!page.replace(/ title="[^"]*"/g, "").includes("already registered"));
});

test("markup in a monitor name is shown as text", () => {
  const page = render({ monitors: [monitor("B", { friendly_name: "<img src=x onerror=alert(1)>" })] });
  assert.ok(!page.includes("<img"));
  assert.ok(page.includes("&lt;img"));
});
