import { invoke } from "@tauri-apps/api/core";
import type { Monitor } from "@talkin/contracts";
import {
  Mic,
  MicOff,
  MonitorUp,
  MonitorStop,
  PhoneOff,
  AudioLines,
  Loader,
} from "lucide-react";
import { useState } from "react";
import type { Props } from "./session";

export function Mute({ session, t, pending, run }: Props) {
  return (
    <button
      disabled={pending}
      onClick={() => run(() => invoke("mute", { muted: !session.muted }))}
    >
      {session.muted ? (
        <>
          <MicOff size={18} />
          {t.unmute}
        </>
      ) : (
        <>
          <Mic size={18} />
          {t.mute}
        </>
      )}
    </button>
  );
}
export function hasPeer(session: Props["session"]) {
  return session.participants.slice(1).some((p) => p.connected);
}

export function Recovery({ session, t, run, pending }: Props) {
  const token = session.recovery;
  if (!token) return null;
  const decide = (allow: boolean) =>
    run(() => invoke("decide_video", { token, allow }));
  return (
    <div role="alert">
      <p>{session.sharing ? t.encode : t.decode}</p>
      <button disabled={pending} onClick={() => decide(true)}>
        {t.allowCpu}
      </button>
      <button disabled={pending} onClick={() => decide(false)}>
        {t.voiceOnly}
      </button>
    </div>
  );
}

export default function Call(props: Props) {
  const { session, t, run, pending } = props;
  const [screens, setScreens] = useState<Monitor[]>([]);
  const sharing = session.sharing || session.preparing;
  function share(id: string | null) {
    setScreens([]);
    return invoke<void>("share", { id, token: session.network?.token });
  }
  async function choose() {
    if (sharing) return share(null);
    const displays = await invoke<Monitor[]>("monitors");
    if (!displays[0]) throw "capture";
    if (displays.length === 1) return share(displays[0].id);
    setScreens(displays);
  }
  return (
    <section className="call">
      <h1>
        {t.people} · {session.participants.length}
      </h1>
      <ul>
        {session.participants.map((p, i) => (
          <li className={p.speaking ? "speaking" : ""} key={p.id}>
            {!p.connected ? (
              <Loader size={18} aria-label={t.connecting} />
            ) : p.speaking ? (
              <AudioLines size={18} aria-label={t.speaking} />
            ) : (
              <span className="dot" />
            )}
            <bdi title={p.name}>{p.name}</bdi>
            {i === 0 && <small>({t.you})</small>}
            {p.muted && <MicOff aria-label={t.muted} size={16} />}
            {p.sharing && <MonitorUp aria-label={t.video} size={17} />}
          </li>
        ))}
      </ul>
      <div className="bottom">
        <Recovery {...props} />
        {session.microphone === "unavailable" && (
          <>
            <p role="alert">{t.mic}</p>
            <button
              disabled={pending}
              onClick={() => run(() => invoke("retry"))}
            >
              {t.retry}
            </button>
          </>
        )}
        {session.microphone === "requesting" && <small>{t.requesting}</small>}
        <Mute {...props} />
        {screens.length > 0 && !sharing && !session.receiving ? (
          <div className="picker">
            <span>{t.choose}</span>
            {screens.map((d) => (
              <button
                key={d.id}
                disabled={pending}
                onClick={() => run(() => share(d.id))}
              >
                {t.display} {d.name}
              </button>
            ))}
            <button onClick={() => setScreens([])}>{t.cancel}</button>
          </div>
        ) : (
          <button
            className="primary"
            disabled={pending || session.receiving}
            onClick={() => run(choose)}
          >
            {sharing ? (
              <>
                <MonitorStop size={18} />
                {session.preparing ? t.cancel : t.stop}
              </>
            ) : (
              <>
                <MonitorUp size={18} />
                {t.share}
              </>
            )}
          </button>
        )}
        <button
          className="danger"
          disabled={pending}
          onClick={() => run(() => invoke("leave"))}
        >
          <PhoneOff size={17} />
          {t.leave}
        </button>
      </div>
    </section>
  );
}
