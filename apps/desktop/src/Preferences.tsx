import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { Language } from "@talkin/contracts";
import type { Props } from "./session";

export default function Preferences({
  session,
  t,
  pending,
  run,
  close,
}: Props & { close: () => void }) {
  const [settings, set] = useState(session.settings);
  const [saved, setSaved] = useState("");
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        void run(async () => {
          await invoke("preferences", { settings });
          close();
        });
      }}
    >
      <h1>{t.settings}</h1>
      <label>
        {t.nickname}
        <input
          maxLength={40}
          placeholder={session.participants[0]?.name}
          value={settings.nickname}
          onChange={(e) => set({ ...settings, nickname: e.target.value })}
        />
      </label>
      <label className="field">
        {t.language}
        <select
          value={settings.language}
          onChange={(e) =>
            set({ ...settings, language: e.target.value as Language })
          }
        >
          <option value="system">{t.system}</option>
          <option value="pl">Polski</option>
          <option value="en">English</option>
          <option value="ja">日本語</option>
        </select>
      </label>
      <label className="consent field">
        <input
          type="checkbox"
          checked={settings.sounds}
          onChange={(e) => set({ ...settings, sounds: e.target.checked })}
        />
        {t.sounds}
      </label>
      <label className="consent">
        <input
          type="checkbox"
          checked={settings.autostart}
          onChange={(e) => set({ ...settings, autostart: e.target.checked })}
        />
        {t.auto}
      </label>
      <button className="primary" disabled={pending}>
        {t.save}
      </button>
      <details className="field">
        <summary>{t.diagnostics}</summary>
        <small>Opus · 48 kHz · 10 ms</small>
        {session.stats.map((line, i) => (
          <div className="stats" key={i}>
            {line}
          </div>
        ))}
        <p>{t.hint}</p>
        <button
          type="button"
          disabled={pending || !session.samples}
          onClick={() =>
            run(async () => setSaved(await invoke<string>("save_report")))
          }
        >
          {t.report}
        </button>
        {saved && (
          <small aria-live="polite">
            {t.saved} · {saved}
          </small>
        )}
      </details>
      <div className="bottom">
        <button
          type="button"
          className="danger"
          disabled={pending}
          onClick={() =>
            run(async () => {
              await invoke("forget", { token: session.network?.token });
              close();
            })
          }
        >
          {t.forget}
        </button>
      </div>
    </form>
  );
}
