import { useLayoutEffect, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Maximize, Minimize, MicOff } from "lucide-react";
import { Mute, hasPeer, Recovery } from "./Call";
import type { Props } from "./session";

import { OutgoingStats, VideoControls } from "./VideoControls";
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

function useViewport() {
  const area = useRef<HTMLDivElement>(null);
  const [failed, setFailed] = useState(false);
  useLayoutEffect(() => {
    const element = area.current!;
    function position() {
      const { x, y, width, height } = element.getBoundingClientRect();
      invoke("viewport", { x, y, width, height }).catch(() => setFailed(true));
    }
    const observer = new ResizeObserver(position);
    observer.observe(element);
    window.addEventListener("resize", position);
    position();
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", position);
      void invoke("viewport", { x: 0, y: 0, width: 0, height: 0 }).catch(
        () => {},
      );
    };
  }, []);
  return { area, failed, setFailed };
}

function LocalPreview({ session, t }: Props) {
  const { area, failed } = useViewport();
  return (
    <main>
      <div ref={area} className="video" aria-label={t.preview} />
      <div className="preview-status">
        <strong>{t.sharing}</strong>
        {session.muted && <MicOff size={16} aria-label={t.muted} />}
        {session.source && (
          <div>
            {t.source} · {session.source.join("×")}
          </div>
        )}
        <OutgoingStats session={session} t={t} />
        {!hasPeer(session) && <span>{t.waitingShare}</span>}
        {failed && <span role="alert">{t.failure}</span>}
      </div>
    </main>
  );
}

function RemoteVideo(props: Props) {
  const { session, run, t } = props;
  const { area, failed, setFailed } = useViewport();
  const [full, setFull] = useState(false);
  const [panel, setPanel] = useState(true);

  const presenter = session.participants.find(
    (p) => p.id === session.presenter,
  );
  function toggle() {
    void run(async () => {
      await invoke("fullscreen", { enabled: !full });
      setFull(!full);
    });
  }
  useEffect(() => {
    if (!full) return;
    let timer: number;
    function move() {
      setPanel(true);
      window.clearTimeout(timer);
      timer = window.setTimeout(
        () => setPanel(!!document.querySelector(".controls select:focus")),
        3000,
      );
    }
    function escape(event: KeyboardEvent) {
      move();
      if (event.target instanceof HTMLSelectElement) return;
      if (event.key === "Escape")
        void invoke("fullscreen", { enabled: false })
          .then(() => setFull(false))
          .catch(() => setFailed(true));
    }
    let sync: number;
    function resize() {
      window.clearTimeout(sync);
      sync = window.setTimeout(
        () =>
          void invoke<boolean>("is_fullscreen")
            .then((active) => {
              if (!active) setFull(false);
            })
            .catch(() => setFailed(true)),
        600,
      );
    }
    move();
    window.addEventListener("resize", resize);
    window.addEventListener("mousemove", move);
    window.addEventListener("keydown", escape);
    window.addEventListener("focusout", move);
    return () => {
      window.clearTimeout(timer);
      window.clearTimeout(sync);
      window.removeEventListener("resize", resize);
      window.removeEventListener("mousemove", move);
      window.removeEventListener("keydown", escape);
      window.removeEventListener("focusout", move);
      void invoke("fullscreen", { enabled: false }).catch(() => {});
    };
  }, [full, setFailed]);
  return (
    <main className={full ? "full" : ""}>
      <div
        ref={area}
        className="video"
        aria-label={t.video}
        onDoubleClick={toggle}
      />

      <div className="controls" hidden={full && !panel && !session.recovery}>
        <bdi>{presenter?.name}</bdi>
        <VideoControls {...props} />
        {failed && <span role="alert">{t.failure}</span>}
        {full && <Recovery {...props} />}
        {full && <Mute {...props} />}
        <button onClick={toggle} aria-label={full ? t.exitFull : t.full}>
          {full ? <Minimize /> : <Maximize />}
        </button>
      </div>
    </main>
  );
}

export default function Stage(props: Props) {
  const { session, t } = props;
  if (session.receiving) return <RemoteVideo {...props} />;
  if (session.sharing) return <LocalPreview {...props} />;
  const connected = hasPeer(session);
  return (
    <main>
      <div className="stage">
        <div className="badges">
          {session.muted && (
            <span>
              <MicOff size={16} />
              {t.muted}
            </span>
          )}
        </div>
        <div className="message">
          <Signal />
          <h2>
            {session.preparing
              ? t.startingShare
              : connected
                ? t.voice
                : t.alone}
          </h2>
          {!connected && (
            <p>{session.preparing ? t.waitingShare : t.waiting}</p>
          )}
        </div>
      </div>
    </main>
  );
}
