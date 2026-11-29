import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

import { Flyout } from "./components/Flyout";
import type { UiSnapshot } from "./types";

export function App() {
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

  const lang = snapshot?.settings.language ?? "ar";
  useEffect(() => {
    const html = document.documentElement;
    html.lang = lang;
    html.dir = lang === "ar" ? "rtl" : "ltr";
  }, [lang]);

  if (!snapshot) {
    return null;
  }

  return <Flyout snapshot={snapshot} onUpdate={setSnapshot} />;
}
