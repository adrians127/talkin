import { invoke } from "@tauri-apps/api/core";
import type { Snapshot, Monitor } from "@talkin/contracts";
import { Mic, MicOff, MonitorUp, MonitorStop, PhoneOff } from "lucide-react";
import { useState } from "react";

type Props = {
  session: Snapshot;
  pending: boolean;
  local: string;
  run: (action: () => Promise<void>) => void;
};

export default function Call({ session, pending, local, run }: Props) {
  const [monitors, setMonitors] = useState<Monitor[]>([]);
  const { status, remote, muted, preparing } = session;
  const sharing = session.sharing || preparing;
  const connected = status === "connected";
  const waiting = status === "listening";

  function share(id: string | null) {
    setMonitors([]);
    return invoke<void>("share", { id });
  }
  async function chooseMonitor() {
    if (sharing) return share(null);
    const screens = await invoke<Monitor[]>("monitors");
    if (screens.length === 0)
      throw new Error("No displays found. Check screen recording permissions.");
    if (screens.length === 1 && screens[0]) return share(screens[0].id);
    setMonitors(screens);
  }
  return (
    <section className="call">
      <h1>
        {waiting ? "Hosting a call" : connected ? "In a call" : "Connecting…"}
      </h1>
      {local && (
        <div className="field">
          <span className="label">Your IPv4 address</span>
          <code>{local}</code>
          {waiting && (
            <p>Ask your peer to choose Join and enter this address.</p>
          )}
        </div>
      )}
      {remote && (
        <div className="field">
          <span className="label">Peer address</span>
          <code>{remote}</code>
        </div>
      )}
      <div className="bottom">
        {connected && (
          <>
            <button
              disabled={pending}
              onClick={() => run(() => invoke("mute", { muted: !muted }))}
            >
              {muted ? (
                <>
                  <MicOff size={18} />
                  Unmute
                </>
              ) : (
                <>
                  <Mic size={18} />
                  Mute
                </>
              )}
            </button>
            {monitors.length > 0 && !sharing && !session.receiving ? (
              <div className="picker">
                <span className="label">Select a display</span>
                {monitors.map((m) => (
                  <button
                    key={m.id}
                    disabled={pending}
                    onClick={() => run(() => share(m.id))}
                  >
                    {m.name}
                  </button>
                ))}
                <button onClick={() => setMonitors([])}>Cancel</button>
              </div>
            ) : (
              <button
                className="primary"
                disabled={pending || session.receiving}
                onClick={() => run(chooseMonitor)}
              >
                {sharing ? (
                  <>
                    <MonitorStop size={18} />
                    {preparing ? "Cancel sharing" : "Stop sharing"}
                  </>
                ) : (
                  <>
                    <MonitorUp size={18} />
                    Share screen
                  </>
                )}
              </button>
            )}
          </>
        )}
        <button
          className="danger"
          disabled={pending}
          onClick={() => run(() => invoke("leave"))}
        >
          <PhoneOff size={17} />
          {connected ? "Leave call" : waiting ? "Stop hosting" : "Cancel"}
        </button>
      </div>
    </section>
  );
}
