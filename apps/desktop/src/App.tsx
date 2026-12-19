import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Network } from "lucide-react";
import { useSession } from "./session";
import Call from "./Call";
import Setup from "./Setup";
import Stage from "./Stage";

const statusNames = {
  idle: "Disconnected",
  listening: "Listening",
  connecting: "Connecting",
  connected: "Connected",
  error: "Connection failed",
};

export default function App() {
  const { session, error, pending, run } = useSession();
  const [local, setLocal] = useState("");
  const [videoError, setVideoError] = useState("");
  const active =
    session && session.status !== "idle" && session.status !== "error";
  const issue = error || (session?.receiving && videoError);
  return (
    <>
      <header>
        <div className="brand">
          <svg
            width="35"
            height="34"
            viewBox="0 0 35 34"
            fill="none"
            aria-hidden="true"
          >
            <path
              d="M3 15v4M10 10v14M17 4v26M24 10v11M31 13v4"
              stroke="currentColor"
              strokeWidth="4.5"
              strokeLinecap="round"
            />
          </svg>
          talkin
        </div>
        <div className="connection">
          <span className="network">
            <Network size={16} /> LAN only
          </span>
          <span role="status" className={session?.status}>
            {session ? statusNames[session.status] : "Starting…"}
          </span>
        </div>
      </header>
      <aside>
        {issue && <p role="alert">{issue}</p>}
        {active ? (
          <Call session={session} pending={pending} run={run} local={local} />
        ) : (
          <Setup
            disabled={pending || !session}
            start={(options) => {
              setLocal(options.local);
              setVideoError("");
              void run(() => invoke("connect", options));
            }}
          />
        )}
      </aside>
      <Stage session={session} report={setVideoError} />
    </>
  );
}
