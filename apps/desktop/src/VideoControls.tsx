import { invoke } from "@tauri-apps/api/core";
import type {
  OutgoingVideo,
  VideoCodec,
  VideoQuality,
  VideoPreferences,
} from "@talkin/contracts";
import type { Props } from "./session";

const codecs: Record<VideoCodec, string> = {
  Auto: "Auto",
  Av1: "AV1",
  Vp9: "VP9",
  H264: "H.264",
  H265: "H.265",
};
export function videoSummary(video: Omit<OutgoingVideo, "bps">) {
  return [
    video.width + "×" + video.height,
    (video.fps === null ? "–" : Math.round(video.fps)) + " FPS",
    video.codec ? codecs[video.codec] : "–",
  ].join(" · ");
}

export function OutgoingStats({ session, t }: Pick<Props, "session" | "t">) {
  const viewers = session.participants.slice(1).filter((p) => p.connected);
  if (!viewers.length) return null;
  return (
    <dl className="outgoing" aria-label={t.outgoing}>
      {viewers.map(({ id, name, outgoing }) => (
        <div key={id}>
          <dt>
            <bdi title={name}>{name}</bdi>
          </dt>
          <dd>
            {outgoing ? videoSummary(outgoing) : t.measuring}
            {outgoing && outgoing.bps !== null && (
              <>
                {" "}
                ·{" "}
                {outgoing.bps >= 1000000
                  ? (outgoing.bps / 1000000).toFixed(1) + " Mbps"
                  : Math.round(outgoing.bps / 1000) + " kbps"}
              </>
            )}
          </dd>
        </div>
      ))}
    </dl>
  );
}

export function VideoControls({ session, run, pending, t }: Props) {
  const video = session.playback;
  if (!video) return null;
  const qualities: Record<VideoQuality, string> = {
    Readability: t.detail,
    Motion: t.motion,
    P1440x120: "1440p120",
    P1440x60: "1440p60",
    P1080x120: "1080p120",
    P1080x60: "1080p60",
    P1080x30: "1080p30",
    P720x60: "720p60",
  };
  const update = (patch: Partial<VideoPreferences>) =>
    void run(() =>
      invoke("set_video_preferences", {
        stream: video.stream,
        preferences: { ...video.preferences, ...patch },
      }),
    );
  return (
    <>
      <select
        aria-label={t.videoQuality}
        disabled={pending || video.pending}
        value={video.preferences.quality}
        onChange={(e) => update({ quality: e.target.value as VideoQuality })}
      >
        {Object.entries(qualities).map(([id, label]) => (
          <option key={id} value={id}>
            {label}
          </option>
        ))}
      </select>
      <select
        aria-label={t.codec}
        disabled={pending || video.pending}
        value={video.preferences.codec}
        onChange={(e) =>
          update({
            codec:
              e.target.value === "retry"
                ? "Auto"
                : (e.target.value as VideoCodec),
          })
        }
      >
        {video.preferences.codec === "Auto" &&
          video.applied &&
          video.applied.codec !== video.available[0] && (
            <option value="retry">{t.retryCodec}</option>
          )}
        {Object.entries(codecs).map(([id, label]) => {
          const disabled =
            id !== "Auto" && !video.available.includes(id as VideoCodec);
          return (
            <option key={id} value={id} disabled={disabled}>
              {label}
              {disabled ? " — " + t.unsupported : ""}
            </option>
          );
        })}
      </select>
      {video.pending && <span role="status">{t.switching}</span>}
      {video.failed && <span role="alert">{t.quality}</span>}
      {video.width > 0 && video.height > 0 && (
        <span className="receiver">{videoSummary(video)}</span>
      )}
    </>
  );
}
