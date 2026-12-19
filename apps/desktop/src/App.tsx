import { useState } from "react";
import { Settings, X } from "lucide-react";
import { useSession } from "./session";
import Call from "./Call";
import Setup from "./Setup";
import Stage from "./Stage";

import { copy, issue } from "./i18n";
import Preferences from "./Preferences";

export default function App() {
  const { session, error, pending, run } = useSession();
  const [settings, setSettings] = useState(false);
  const t = copy(session?.settings.language);
  const brand = (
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
  );
  const alert = error ? <p role="alert">{issue(t, error)}</p> : null;
  if (!session || session.status !== "inRoom")
    return (
      <div className="entry">
        {brand}
        <Setup
          key={session?.networks[0]?.token}
          session={session}
          t={t}
          run={run}
          pending={pending}
        />
        {alert}
      </div>
    );
  const props = { session, run, pending, t };
  return (
    <>
      <header>
        {brand}
        <div className="connection">
          <span className="network">{session.network?.name}</span>
          <span className="connected" role="status">
            LAN
          </span>
          <button
            className="icon"
            aria-label={settings ? t.close : t.settings}
            onClick={() => setSettings(!settings)}
          >
            {settings ? <X /> : <Settings />}
          </button>
        </div>
      </header>
      <aside>
        {alert}
        {settings ? (
          <Preferences {...props} close={() => setSettings(false)} />
        ) : (
          <Call key={session.network?.token} {...props} />
        )}
      </aside>
      <Stage {...props} />
    </>
  );
}
