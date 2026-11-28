import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

import { Flyout } from "./components/Flyout";
import { TaskbarBar } from "./components/TaskbarBar";
import type { UiSnapshot } from "./types";

function detectView(): "bar" | "flyout" {
  const params = new URLSearchParams(window.location.search);
  return params.get("view") === "bar" ? "bar" : "flyout";
}

export function App() {
  const [view] = useState<"bar" | "flyout">(detectView);
  const [snapshot, setSnapshot] = useState<UiSnapshot | null>(null);

  useEffect(() => {
    let active = true;

    invoke<UiSnapshot>("get_state")
      .then((initial) => {
        if (active) setSnapshot(initial);
      })
      .catch(() => {});

    const unlistenPromise = listen<UiSnapshot>("peekaboo://state", (event) => {
      if (active) setSnapshot(event.payload);
    });

    return () => {
      active = false;
      unlistenPromise.then((unlisten) => unlisten()).catch(() => {});
    };
  }, []);

  // Synchronize HTML lang, dir (RTL/LTR), and bundled font family with active language
  const lang = snapshot?.settings.language ?? "ar";
  useEffect(() => {
    const html = document.documentElement;
    html.lang = lang;
    html.dir = lang === "ar" ? "rtl" : "ltr";
  }, [lang]);

  if (!snapshot) {
    return null;
  }

  return view === "bar" ? (
    <TaskbarBar snapshot={snapshot} onUpdate={setSnapshot} />
  ) : (
    <Flyout snapshot={snapshot} onUpdate={setSnapshot} />
  );
}
