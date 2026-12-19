import { invoke } from "@tauri-apps/api/core";
import type { Interface } from "@talkin/contracts";
import {
  ArrowRight,
  ChevronDown,
  RefreshCw,
  Router,
  LogIn,
} from "lucide-react";
import { useState, useEffect } from "react";
import type { FormEvent } from "react";

type Settings = {
  local: string;
  remote: string | null;
  ptime: number;
  consent: boolean;
};

export default function Setup({
  start,
  disabled,
}: {
  start: (options: Settings) => void;
  disabled: boolean;
}) {
  const [hosting, setHosting] = useState(true);
  const [networks, setNetworks] = useState<Interface[]>([]);
  const [local, setLocal] = useState("");
  const [remote, setRemote] = useState("");
  const [ptime, setPtime] = useState(20);
  const [consent, setConsent] = useState(false);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");

  async function load() {
    setLoading(true);
    setConsent(false);
    setError("");
    try {
      const data = await invoke<Interface[]>("interfaces");
      setNetworks(data);
      setLocal(data[0]?.ip ?? "");
      if (!data.length)
        setError("Connect to a LAN, then refresh the network list.");
    } catch (reason) {
      setNetworks([]);
      setLocal("");
      setError(String(reason));
    } finally {
      setLoading(false);
    }
  }
  useEffect(() => {
    void load();
  }, []);

  function submit(e: FormEvent) {
    e.preventDefault();
    if (disabled || !consent || !local || (!hosting && !remote.trim())) return;
    start({ local, remote: hosting ? null : remote.trim(), ptime, consent });
    setConsent(false);
  }

  return (
    <form onSubmit={submit}>
      <h1>Set up a call</h1>
      <div className="segment modes" role="group" aria-label="Call mode">
        <button
          type="button"
          aria-pressed={hosting}
          onClick={() => setHosting(true)}
        >
          <Router size={17} /> Host
        </button>
        <button
          type="button"
          aria-pressed={!hosting}
          onClick={() => setHosting(false)}
        >
          <LogIn size={17} /> Join
        </button>
      </div>
      <div className="row">
        <label htmlFor="network">Local network</label>
        <button
          type="button"
          className="icon"
          aria-label="Refresh networks"
          disabled={loading}
          onClick={load}
        >
          <RefreshCw size={15} />
        </button>
      </div>
      <div className="select">
        <select
          id="network"
          disabled={loading || !networks.length}
          value={local}
          onChange={(e) => {
            setLocal(e.target.value);
            setConsent(false);
          }}
        >
          {!networks.length && (
            <option>{loading ? "Checking…" : "No networks"}</option>
          )}
          {networks.map((n) => (
            <option key={n.ip} value={n.ip}>
              {n.name} · {n.ip}/{n.prefix}
            </option>
          ))}
        </select>
        <ChevronDown size={16} />
      </div>
      {error && <p role="alert">{error}</p>}
      {!hosting && (
        <div className="field">
          <label htmlFor="peer">Host IPv4 address</label>
          <input
            id="peer"
            placeholder="192.168.1.24"
            autoComplete="off"
            value={remote}
            onChange={(e) => setRemote(e.target.value)}
            required
          />
        </div>
      )}
      <div className="field">
        <span className="label">Opus packet duration</span>
        <div className="segment" role="group" aria-label="Opus packet duration">
          {[10, 20].map((ms) => (
            <button
              type="button"
              key={ms}
              aria-pressed={ptime === ms}
              onClick={() => setPtime(ms)}
            >
              {ms} ms
            </button>
          ))}
        </div>
      </div>
      <div className="bottom">
        <label className="consent">
          <input
            type="checkbox"
            disabled={!local || loading}
            checked={consent}
            onChange={(e) => setConsent(e.target.checked)}
          />
          <span>
            I trust this network.
            <small>
              Anyone on this subnet can join and hear my microphone or see a
              shared screen.
            </small>
          </span>
        </label>
        <button
          className="primary"
          disabled={
            !consent || loading || disabled || (!hosting && !remote.trim())
          }
        >
          {hosting ? "Start hosting" : "Join call"} <ArrowRight size={17} />
        </button>
      </div>
    </form>
  );
}
