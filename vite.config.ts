import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

export default defineConfig({
  plugins: [
    react(),
    tailwindcss(),
    {
      // WebView2 reads woff2, so the older copy of every font would only make the program bigger
      name: "drop-woff",
      generateBundle(_, bundle) {
        for (const file in bundle) if (file.endsWith(".woff")) delete bundle[file];
      },
    },
  ],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    watch: {
      ignored: ["**/src-tauri/**"],
    },
  },
  build: {
    target: "es2022",
    sourcemap: false,
    minify: "esbuild",
  },
});
