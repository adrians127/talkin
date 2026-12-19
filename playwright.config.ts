import { defineConfig } from "@playwright/test";

const baseURL = "http://127.0.0.1:1421";
export default defineConfig({
  testDir: "tests/e2e",
  use: {
    baseURL,
    channel: process.env.PLAYWRIGHT_CHANNEL ?? "chrome",
    viewport: { width: 1152, height: 780 },
  },
  webServer: {
    command: "pnpm desktop dev --host 127.0.0.1 --port 1421",
    url: baseURL,
  },
});
