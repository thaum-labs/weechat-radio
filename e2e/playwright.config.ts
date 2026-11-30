import { defineConfig } from "@playwright/test";
import fs from "node:fs";
import path from "node:path";

// The map pages load maplibre-gl from unpkg.com. Serve the copy in
// node_modules instead, so a slow CDN cannot time the map tests out.
const maplibre = path.join(__dirname, "node_modules", "maplibre-gl");
if (!process.env.MAPLIBRE_DIR && fs.existsSync(maplibre)) {
  process.env.MAPLIBRE_DIR = maplibre;
}

export default defineConfig({
  testDir: ".",
  timeout: 60_000,
  use: {
    baseURL: process.env.PLAYWRIGHT_BASE_URL ?? "http://127.0.0.1:4173",
    trace: "on-first-retry",
  },
  webServer: process.env.PLAYWRIGHT_BASE_URL
    ? undefined
    : {
        command: "npx serve ../web -l 4173",
        url: "http://127.0.0.1:4173",
        reuseExistingServer: !process.env.CI,
        timeout: 120_000,
      },
});
