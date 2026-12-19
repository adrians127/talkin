import { afterEach, expect, test, vi } from "vitest";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { mockIPC, clearMocks } from "@tauri-apps/api/mocks";
import App from "./App";

afterEach(() => {
  cleanup();
  clearMocks();
});

function setup(fail = false) {
  const connect = vi.fn();
  mockIPC((cmd, args) => {
    if (cmd === "interfaces")
      return [
        { ip: "192.168.1.1", name: "Wi-Fi", prefix: 24 },
        { ip: "10.0.0.4", name: "Ethernet", prefix: 24 },
      ];
    if (cmd === "snapshot") return { status: "idle", stats: [] };
    if (cmd === "connect") {
      connect(args);
      if (fail) throw new Error("Outside approved subnet");
    }
  });
  render(<App />);
  return { user: userEvent.setup(), connect };
}

test("hosting requires fresh trust after changing networks", async () => {
  const { user, connect } = setup();
  await screen.findByText("Disconnected");
  const host = screen.getByRole("button", { name: "Start hosting" });
  const consent = screen.getByRole("checkbox");
  await user.click(host);
  expect(connect).not.toHaveBeenCalled();
  await user.click(consent);
  await user.selectOptions(screen.getByLabelText("Local network"), "10.0.0.4");
  expect((consent as HTMLInputElement).checked).toBe(false);
  await user.click(consent);
  await user.click(host);
  await waitFor(() =>
    expect(connect).toHaveBeenCalledWith({
      local: "10.0.0.4",
      remote: null,
      ptime: 20,
      consent: true,
    }),
  );
});

test("joining submits the selected packet duration and displays native errors", async () => {
  const { user, connect } = setup(true);
  await user.click(await screen.findByRole("button", { name: "Join" }));
  await user.click(screen.getByRole("button", { name: "10 ms" }));
  await user.type(screen.getByLabelText("Host IPv4 address"), " 10.1.0.8 ");
  await user.click(screen.getByRole("checkbox"));
  await user.click(screen.getByRole("button", { name: "Join call" }));
  expect((await screen.findByRole("alert")).textContent).toContain(
    "Outside approved subnet",
  );
  expect(connect).toHaveBeenCalledWith({
    local: "192.168.1.1",
    remote: "10.1.0.8",
    ptime: 10,
    consent: true,
  });
});

test("no LAN keeps consent disabled and offers a refresh", async () => {
  mockIPC((cmd) => (cmd === "interfaces" ? [] : { status: "idle" }));
  render(<App />);
  expect((await screen.findByRole("alert")).textContent).toContain(
    "Connect to a LAN",
  );
  expect((screen.getByRole("checkbox") as HTMLInputElement).disabled).toBe(
    true,
  );
  expect(
    screen.getByRole("button", { name: "Refresh networks" }),
  ).toBeDefined();
});

test("failed export can be retried after leaving a call", async () => {
  const user = userEvent.setup();
  let attempts = 0;
  mockIPC((cmd) => {
    if (cmd === "interfaces")
      return [{ ip: "192.168.1.1", name: "LAN", prefix: 24 }];
    if (cmd === "snapshot") return { status: "idle", samples: 10, stats: [] };
    if (cmd === "save_report") {
      if (++attempts === 1) throw new Error("Permission denied");
      return "talkin-windows-123.json";
    }
  });
  render(<App />);
  const button = await screen.findByRole("button", {
    name: "Save last report",
  });
  await user.click(button);
  expect((await screen.findByRole("alert")).textContent).toContain(
    "Permission denied",
  );
  await user.click(button);
  expect(
    await screen.findByText("Saved to Downloads · talkin-windows-123.json"),
  ).toBeDefined();
  expect(screen.queryByRole("alert")).toBeNull();
});
