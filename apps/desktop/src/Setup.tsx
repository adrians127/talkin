import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Network } from "lucide-react";
import type { Props } from "./session";

export default function Setup({
  session,
  t,
  run,
  pending,
}: Omit<Props, "session"> & { session?: Props["session"] }) {
  const [token, setToken] = useState("");
  const networks = session?.networks ?? [];
  const selected = networks.find((n) => n.token === token) ?? networks[0];
  const trust = session?.status === "awaitingTrust" && selected;
  return (
    <section className="trust">
      <Network size={32} />
      <h1>{t[session?.status ?? "starting"]}</h1>
      {trust && (
        <>
          {networks.length > 1 ? (
            <select
              aria-label={t.lan}
              value={selected.token}
              onChange={(e) => setToken(e.target.value)}
            >
              {networks.map((n) => (
                <option key={n.token} value={n.token}>
                  {n.name}
                </option>
              ))}
            </select>
          ) : (
            <strong>{selected.name}</strong>
          )}
          <p>{t.warning}</p>
          <p>{selected.remember ? t.remember : t.temporary}</p>
        </>
      )}
      {session?.status === "reconnecting" && <p>{t.hint}</p>}
      <div className="row">
        <button disabled={pending} onClick={() => run(() => invoke("leave"))}>
          {trust ? t.no : t.quit}
        </button>
        {trust && (
          <button
            className="primary"
            disabled={pending}
            onClick={() =>
              run(() => invoke("approve", { token: selected.token }))
            }
          >
            {t.yes}
          </button>
        )}
      </div>
    </section>
  );
}
