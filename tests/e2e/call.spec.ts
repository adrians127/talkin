import { expect, test } from "@playwright/test";
import type { Snapshot, Settings } from "../../packages/contracts";

declare global {
  interface Window {
    update: (patch: Partial<Snapshot>) => void;
  }
}
const person = {
  id: "me",
  name: "Laptop",
  connected: true,
  muted: false,
  speaking: false,
  sharing: false,
  outgoing: null,
};
const participants = [person, { ...person, id: "peer", speaking: true }];
test.beforeEach(async ({ page }) => {
  await page.addInitScript((me) => {
    const network = { token: "current", name: "Home", remember: true };
    const state: Snapshot = {
      status: "awaitingTrust",
      networks: [network],
      network: null,
      participants: [me],
      presenter: null,
      microphone: "idle",
      settings: {
        language: "en",
        nickname: "",
        sounds: true,
        autostart: false,
      },
      error: null,
      muted: false,
      preparing: false,
      receiving: false,
      source: null,
      playback: null,
      recovery: null,
      sharing: false,
      stats: [],
      samples: 0,
    };
    window.update = (patch) => Object.assign(state, patch);
    Object.assign(window, {
      __TAURI_INTERNALS__: {
        async invoke(command: string, args: Record<string, unknown>) {
          switch (command) {
            case "snapshot":
              return structuredClone(state);
            case "approve":
              if (args.token !== "current") throw "network";
              state.status = "inRoom";
              state.network = network;
              return;
            case "forget":
              state.status = "awaitingTrust";
              return;
            case "mute":
              state.muted = Boolean(args.muted);
              return;
            case "retry":
              state.microphone = "live";
              return;
            case "decide_video":
              if (args.token === state.recovery) {
                state.recovery = null;
                document.body.dataset.cpu = String(args.allow);
              }
              return;
            case "share":
              state.sharing = args.id === "2";
              return;
            case "monitors":
              return [
                { id: "1", name: "1" },
                { id: "2", name: "2" },
              ];
            case "preferences":
              state.settings = args.settings as Settings;
              return;
            case "set_video_preferences":
              if (state.playback && args.stream === state.playback.stream)
                state.playback.preferences =
                  args.preferences as typeof state.playback.preferences;
              return;
            case "viewport":
              document.body.dataset.width = String(args.width);
              return;
            case "fullscreen":
              document.body.dataset.full = String(args.enabled);
              return;
            case "leave":
              document.body.dataset.exit = "yes";
              return;
            default:
              throw new Error(command);
          }
        },
      },
    });
  }, person);
  await page.goto("/");
  await page.getByText("Yes, join").click();
});

test("start and stop sharing alone, then share with a late arrival", async ({
  page,
}) => {
  await page.getByText("Share screen").click();
  await page.getByText("Display 2").click();
  await expect(page.getByText(/Anyone who joins/)).toBeVisible();
  const preview = page.getByLabel("Your screen preview");
  const width = () => page.evaluate(() => Number(document.body.dataset.width));
  await expect(preview).toBeVisible();
  await expect.poll(width).toBeGreaterThan(0);
  await expect(page.getByLabel("Video quality")).toHaveCount(0);
  await page.getByText("Stop sharing").click();
  await expect(page.getByText("You’re alone in the room")).toBeVisible();
  await expect(preview).toHaveCount(0);
  await expect.poll(width).toBe(0);
  await page.getByText("Share screen").click();
  await page.getByText("Display 2").click();
  await expect(page.getByText("Sharing your screen")).toBeVisible();
  await page.evaluate((p) => window.update({ participants: p }), participants);
  await expect(page.getByText(/Anyone who joins/)).toBeHidden();
  await expect(preview).toBeVisible();
  await expect.poll(width).toBeGreaterThan(0);
  await expect(page.getByText("Sharing your screen")).toBeVisible();
});

test("presenter sees source and independent outgoing measurements", async ({
  page,
}) => {
  await page.evaluate(() =>
    window.update({ sharing: true, source: [2560, 1440] }),
  );
  await expect(page.getByText("Source · 2560×1440")).toBeVisible();
  const stats = page.getByLabel("Outgoing video");
  await expect(stats).toHaveCount(0);
  await page.evaluate(
    (people) => window.update({ participants: people }),
    participants,
  );
  await expect(stats).toContainText("Waiting for video stats");
  await page.evaluate(
    (me) =>
      window.update({
        participants: [
          me,
          {
            ...me,
            id: "a",
            name: "Alice",
            outgoing: {
              width: 1920,
              height: 1080,
              fps: 59.8,
              codec: "H264",
              bps: 3200000,
            },
          },
          {
            ...me,
            id: "b",
            name: "Bob",
            outgoing: {
              width: 1280,
              height: 720,
              fps: 30,
              codec: "Vp9",
              bps: 820000,
            },
          },
        ],
      }),
    person,
  );
  await expect(stats.locator("div").filter({ hasText: "Alice" })).toContainText(
    "1920×1080 · 60 FPS · H.264 · 3.2 Mbps",
  );
  await expect(stats.locator("div").filter({ hasText: "Bob" })).toContainText(
    "1280×720 · 30 FPS · VP9 · 820 kbps",
  );
  await page.getByText("Stop sharing").click();
  await expect(stats).toHaveCount(0);
});

test("solo mute, duplicate names, microphone retry and monitor selection", async ({
  page,
}) => {
  await page.getByText("Mute", { exact: true }).click();
  await page.evaluate(
    (p) => window.update({ participants: p, microphone: "unavailable" }),
    participants,
  );
  await expect(page.getByText("Laptop")).toHaveCount(2);
  await page.getByText("Unmute").click();
  await page.getByText("Retry microphone").click();
  await page.getByText("Share screen").click();
  await page.getByText("Display 2").click();
  await expect(page.getByText("Sharing your screen")).toBeVisible();
  await page.getByText("Stop sharing").click();
  await page.getByText("Leave call").click();
  await expect(page.locator("body")).toHaveAttribute("data-exit", "yes");
});
test("native viewport, fullscreen panel, Escape and automatic exit", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  await page.evaluate(
    (p) =>
      window.update({
        participants: p,
        presenter: "peer",
        receiving: true,
        playback: {
          stream: "share",
          preferences: { quality: "Readability", codec: "Auto" },
          available: ["Vp9", "Av1"],
          applied: null,
          pending: false,
          failed: false,
          width: 1920,
          height: 1080,
          fps: 59.8,
          codec: "Vp9",
        },
      }),
    participants,
  );
  const video = page.getByLabel("Shared screen");
  const width = () => page.evaluate(() => Number(document.body.dataset.width));
  await expect.poll(width).toBeGreaterThan(0);
  await expect(page.getByText("1920×1080 · 60 FPS · VP9")).toBeVisible();
  await page.getByLabel("Video quality").selectOption("P1440x120");
  await expect(page.getByLabel("Video quality")).toHaveValue("P1440x120");
  await expect(page.locator("option[value=H265]")).toBeDisabled();
  const initial = await width();
  await page.getByLabel("Full screen", { exact: true }).click();
  await expect.poll(width).toBeGreaterThan(initial);
  const exit = page.getByLabel("Exit full screen");
  await expect(exit).toBeVisible();
  await page.getByLabel("Codec").selectOption("Av1");
  await expect(page.getByLabel("Codec")).toHaveValue("Av1");
  await page.getByLabel("Codec").focus();
  await page.waitForTimeout(3200);
  await expect(exit).toBeVisible();
  await page.getByLabel("Codec").blur();
  await expect(exit).toBeHidden({ timeout: 5000 });
  await page.mouse.move(150, 160);
  await expect(exit).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.locator("body")).toHaveAttribute("data-full", "false");
  await video.dblclick();
  await exit.click();
  await video.dblclick();
  await expect(page.locator("body")).toHaveAttribute("data-full", "true");
  await page.evaluate(() =>
    window.update({ receiving: false, presenter: null }),
  );
  await expect.poll(width).toBe(0);
  await expect(page.locator("body")).toHaveAttribute("data-full", "false");
});
test("language changes and forget at minimum size", async ({ page }) => {
  await page.setViewportSize({ width: 900, height: 640 });
  await page.getByLabel("Settings").click();
  await page.getByLabel("Language").selectOption("pl");
  await page.getByText("Save", { exact: true }).click();
  await page.getByLabel("Ustawienia").click();
  await page.getByLabel("Język").selectOption("ja");
  await page.getByText("Zapisz", { exact: true }).click();
  await page.getByLabel("設定", { exact: true }).click();
  await page.getByText("ネットワークを削除").click();
  await expect(page.getByText("信頼して参加")).toBeVisible();
  await expect(page.locator("body")).toHaveJSProperty("scrollWidth", 900);
});

test("CPU decisions require local confirmation for the current share", async ({
  page,
}) => {
  await page.evaluate(() =>
    window.update({ sharing: true, recovery: "local-choice" }),
  );
  await expect(page.getByText(/Hardware encoding failed/)).toBeVisible();
  await expect(page.locator("body")).not.toHaveAttribute("data-cpu", "true");
  await page.getByText("Voice only", { exact: true }).click();
  await expect(page.locator("body")).toHaveAttribute("data-cpu", "false");
  await page.evaluate(() => window.update({ recovery: "another-choice" }));
  await page.getByText("Use CPU", { exact: true }).click();
  await expect(page.locator("body")).toHaveAttribute("data-cpu", "true");
});
