import { expect, test } from "@playwright/test";
import type { Snapshot } from "../../packages/contracts";

test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => {
    const state: Snapshot = {
      status: "idle",
      remote: null,
      error: null,
      muted: false,
      preparing: false,
      sharing: false,
      receiving: false,
      stats: [],
      samples: 0,
    };
    Object.assign(window, {
      __TAURI_INTERNALS__: {
        async invoke(command: string, args: Record<string, unknown>) {
          switch (command) {
            case "interfaces":
              return [{ ip: "192.168.1.4", name: "Wi-Fi", prefix: 24 }];
            case "snapshot":
              return structuredClone(state);
            case "connect":
              if (!args.consent) throw new Error("Missing consent");
              state.remote = args.remote as string | null;
              state.status = state.remote ? "connected" : "listening";
              state.samples = state.remote ? 1 : 0;
              if (state.remote) state.stats = ["RTT 3 ms"];
              return;
            case "save_report":
              return "talkin-macos-123.json";
            case "mute":
              state.muted = Boolean(args.muted);
              return;
            case "monitors":
              return [
                { id: "1", name: "Built-in display" },
                { id: "2", name: "External display" },
              ];
            case "share":
              state.sharing = args.id === "2";
              return;
            case "leave":
              state.status = "idle";
              state.receiving = false;
              state.stats = [];
              return;
            case "viewport":
              document.body.dataset.width = String(args.width);
              return;
            default:
              throw new Error("Unexpected request " + command);
          }
        },
      },
      receive: () => {
        state.receiving = true;
      },
    });
  });
  await page.goto("/");
});

test("host can cancel before a peer arrives", async ({ page }) => {
  const start = page.getByRole("button", { name: "Start hosting" });
  await expect(start).toBeDisabled();
  await page.getByRole("checkbox").check();
  await start.click();
  await expect(page.getByText("Waiting for a peer")).toBeVisible();
  await page.getByText("Stop hosting").click();
  await expect(start).toBeDisabled();
});

test("join, mute, choose a display, receive video, leave", async ({ page }) => {
  await page.setViewportSize({ width: 900, height: 640 });
  await page.getByRole("button", { name: "Join" }).click();
  await page.getByLabel("Host IPv4 address").fill("192.168.1.43");
  await page.getByRole("checkbox").check();
  await page.getByRole("button", { name: "Join call" }).click();
  await expect(page.getByText("RTT 3 ms")).toBeVisible();
  await page.getByRole("button", { name: "Save report" }).click();
  await expect(
    page.getByText("Saved to Downloads · talkin-macos-123.json"),
  ).toBeVisible();
  await page.getByRole("button", { name: "Mute" }).click();
  await page.getByRole("button", { name: "Unmute" }).click();
  await page.getByRole("button", { name: "Share screen" }).click();
  await page.getByText("External display").click();
  await expect(page.getByText("Sharing your screen")).toBeVisible();
  await page.getByText("Stop sharing").click();
  await page.evaluate(() =>
    (window as unknown as { receive: () => void }).receive(),
  );
  const width = () => page.evaluate(() => Number(document.body.dataset.width));
  await expect.poll(width).toBeGreaterThan(0);
  await expect(
    page.getByRole("button", { name: "Share screen" }),
  ).toBeDisabled();
  const initial = await width();
  await page.setViewportSize({ width: 1152, height: 780 });
  await expect.poll(width).toBeGreaterThan(initial);
  await page.getByText("Leave call").click();
  await expect.poll(width).toBe(0);
  await expect(page.getByRole("checkbox")).not.toBeChecked();
  await expect(
    page.getByText("Saved to Downloads · talkin-macos-123.json"),
  ).toHaveCount(0);
  await expect(
    page.getByRole("button", { name: "Save last report" }),
  ).toBeVisible();
  await page.getByRole("checkbox").check();
  await page.getByRole("button", { name: "Start hosting" }).click();
  await expect(page.getByText("Waiting for a peer")).toBeVisible();
  await expect(
    page.getByRole("button", { name: "Save last report" }),
  ).toHaveCount(0);
});
