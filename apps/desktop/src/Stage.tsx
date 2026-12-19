import { useLayoutEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  Activity,
  AudioLines,
  CircleAlert,
  Download,
  MicOff,
  MonitorUp,
} from "lucide-react";
import type { Snapshot } from "@talkin/contracts";

const copy = {
  idle: [
    "Talk over your LAN",
    "Host a call or join someone on the same network.",
  ],
  listening: [
    "Waiting for a peer",
    "Your microphone will turn on when the call connects.",
  ],
  connecting: [
    "Setting up audio",
    "Negotiating a direct connection with your peer.",
  ],
  connected: ["Voice connected", "Share your display while you talk."],
  error: ["Call interrupted", "Check your connection and try again."],
};

function Signal() {
  return (
    <svg className="signal" viewBox="0 0 536 206" aria-hidden="true">
      <defs>
        <linearGradient id="pulse">
          <stop stopColor="#52e1bd" stopOpacity="0" />
          <stop offset=".35" stopColor="#52e1bd" />
          <stop offset=".65" stopColor="#93f3ea" />
          <stop offset="1" stopColor="#93f3ea" stopOpacity="0" />
        </linearGradient>
      </defs>
      {[102, 82, 62].map((r, i) => (
        <circle
          cx={268}
          cy={103}
          key={r}
          r={r}
          stroke="currentColor"
          opacity={0.075 + i * 0.05}
          fill="none"
        />
      ))}
      <g stroke="url(#pulse)" strokeWidth="4" strokeLinecap="round">
        <path
          d={Array.from({ length: 67 }, (_, i) => {
            const x = i - 33;
            const height =
              [
                29, 41, 20, 12, 23, 9, 3, 2, 4, 8, 18, 23, 9, 5, 2, 4, 7, 10, 5,
                3, 5, 16, 24, 17, 6, 4, 2, 6, 10, 5, 3, 3, 2, 1,
              ][Math.abs(x)] ?? 0;
            return (
              "M" + (268 + x * 8) + " " + (103 - height) + "v" + height * 2
            );
          }).join(" ")}
        />
      </g>
    </svg>
  );
}

function RemoteVideo({ report }: { report: (message: string) => void }) {
  const area = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const element = area.current!;
    function position() {
      const rect = element.getBoundingClientRect();
      const { x, y, width, height } = rect;
      invoke("viewport", { x, y, width, height }).catch((reason) =>
        report(String(reason)),
      );
    }
    const observer = new ResizeObserver(position);
    observer.observe(element);
    window.addEventListener("resize", position);
    position();
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", position);
      invoke("viewport", { x: 0, y: 0, width: 0, height: 0 }).catch((reason) =>
        report(String(reason)),
      );
    };
  }, [report]);
  return (
    <div ref={area} className="video" aria-label="Peer's shared display" />
  );
}

function ReportButton({ ended }: { ended: boolean }) {
  const [saving, setSaving] = useState(false);
  const [message, setMessage] = useState("");
  const [error, setError] = useState("");

  async function save() {
    setSaving(true);
    setError("");
    setMessage("");
    try {
      const file = await invoke<string>("save_report");
      setMessage("Saved to Downloads · " + file);
    } catch (reason) {
      setError("Could not save report. " + String(reason));
    } finally {
      setSaving(false);
    }
  }

  return (
    <div className="export">
      <button
        type="button"
        onClick={save}
        disabled={saving}
        title="Save up to 900 recent samples to Downloads. No recordings, screen images or IP addresses."
      >
        <Download size={15} />
        {saving ? "Saving…" : ended ? "Save last report" : "Save report"}
      </button>
      {message && <small aria-live="polite">{message}</small>}
      {error && <small role="alert">{error}</small>}
    </div>
  );
}

export default function Stage({
  session,
  report,
}: {
  session?: Snapshot;
  report: (message: string) => void;
}) {
  const {
    status = "idle",
    stats = [],
    muted,
    preparing,
    sharing,
    receiving,
  } = session ?? {};
  const [title, subtitle] = preparing
    ? ["Starting screen capture…", "Allow screen recording if prompted."]
    : copy[status];
  return (
    <main>
      <div className="stage">
        <div className="badges">
          {muted && (
            <span>
              <MicOff size={16} />
              Muted
            </span>
          )}
          {sharing && (
            <span>
              <MonitorUp size={16} />
              Sharing your screen
            </span>
          )}
        </div>
        {receiving ? (
          <RemoteVideo report={report} />
        ) : (
          <div className="message">
            {status === "error" ? (
              <CircleAlert className="failure" size={58} />
            ) : (
              <Signal />
            )}
            <h2>{sharing ? "Screen sharing is on" : title}</h2>
            <p>
              {sharing ? "Your peer can see the selected display." : subtitle}
            </p>
          </div>
        )}
      </div>
      <section className="metrics" aria-label="Session details">
        <div className="row">
          <span>
            <Activity size={17} />{" "}
            {status === "connected" ? "Live statistics" : "Session details"}
          </span>
          <span>
            <AudioLines size={17} /> Opus · 48 kHz
          </span>
        </div>
        {stats.length > 0 && (
          <div className="stats">
            {stats.map((text, i) => (
              <div key={i}>{text}</div>
            ))}
          </div>
        )}
        {(session?.samples ?? 0) > 0 && (
          <ReportButton key={status} ended={status !== "connected"} />
        )}
      </section>
    </main>
  );
}
