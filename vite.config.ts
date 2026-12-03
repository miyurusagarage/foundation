import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: {
    host: "127.0.0.1",
    // A fixed port that src-tauri/tauri.conf.json points at; strictPort fails fast instead of drifting.
    port: 5287,
    strictPort: true
  },
  envPrefix: ["VITE_", "TAURI_ENV_"]
});
