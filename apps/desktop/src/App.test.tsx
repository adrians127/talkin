import { afterEach, expect, test, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { mockIPC, clearMocks } from "@tauri-apps/api/mocks";
import App from "./App";

afterEach(() => {
  cleanup();
  clearMocks();
});
function setup(status = "awaitingTrust") {
  const command = vi.fn();
  let attempts = 0;
  mockIPC((cmd, args) => {
    if (cmd === "snapshot")
      return {
        status,
        settings: {
          language: "en",
          sounds: true,
          nickname: "",
          autostart: false,
        },
        participants: [],
        networks: [
          { token: "a", name: "Ethernet", remember: true },
          { token: "b", name: "Wi-Fi", remember: false },
        ],
        samples: 1,
        stats: [],
      };
    command(cmd, args);
    if (cmd === "approve") throw "network";
    if (cmd === "save_report") {
      if (++attempts === 1) throw "denied";
      return "test.json";
    }
  });
  render(<App />);
  return { command, user: userEvent.setup() };
}

test("only sends the current consent token and reports stale approval", async () => {
  const { command, user } = setup();
  await user.selectOptions(await screen.findByLabelText("Local network"), "b");
  expect(screen.getByText(/reliably identify/)).toBeDefined();
  expect(command).not.toHaveBeenCalled();
  await user.click(screen.getByText("Yes, join"));
  expect(command).toHaveBeenCalledWith("approve", { token: "b" });
  expect((await screen.findByRole("alert")).textContent).toContain(
    "network changed",
  );
});
test("denial only requests exit", async () => {
  const { command, user } = setup();
  await user.click(await screen.findByText("No, quit"));
  expect(command.mock.calls.map((c) => c[0])).toEqual(["leave"]);
});
test("no LAN waits without a join button", async () => {
  setup("noNetwork");
  await screen.findByText("Waiting for a local network");
  expect(screen.queryByText("Yes, join")).toBeNull();
});
test("diagnostic export can be retried", async () => {
  const { user } = setup("inRoom");
  await user.click(await screen.findByLabelText("Settings"));
  await user.click(screen.getByText("Diagnostics"));
  await user.click(screen.getByText("Save report"));
  await screen.findByRole("alert");
  await user.click(screen.getByText("Save report"));
  await screen.findByText(/test.json/);
  expect(screen.queryByRole("alert")).toBeNull();
});
