import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

export default defineConfig({
  plugins: [react()],
  // relative asset paths so the built app also works from file:// / Tauri / Android
  base: "./",
  build: { outDir: "dist", emptyOutDir: true },
});
