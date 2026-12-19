import { invoke } from "@tauri-apps/api/core";
import { useCallback, useEffect, useRef, useState } from "react";
import type { Snapshot } from "@talkin/contracts";

export function useSession() {
  const [session, setSession] = useState<Snapshot>();
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  const [pollError, setPollError] = useState("");
  const request = useRef(0);
  const refresh = useCallback(async () => {
    const id = ++request.current;
    try {
      const current = await invoke<Snapshot>("snapshot");
      if (id === request.current) {
        setSession(current);
        setPollError("");
      }
    } catch (reason) {
      if (id === request.current) setPollError(String(reason));
    }
  }, []);
  useEffect(() => {
    let stopped = false;
    let timer: number;
    async function poll() {
      await refresh();
      if (!stopped) timer = window.setTimeout(poll, 250);
    }
    void poll();
    return () => {
      stopped = true;
      window.clearTimeout(timer);
    };
  }, [refresh]);

  async function run(action: () => Promise<void>) {
    setError("");
    setPending(true);
    try {
      await action();
      await refresh();
    } catch (reason) {
      setError(String(reason));
    } finally {
      setPending(false);
    }
  }
  return { session, pending, error: pollError || error || session?.error, run };
}

export type Props = {
  session: Snapshot;
  pending: boolean;
  run: ReturnType<typeof useSession>["run"];
  t: import("./i18n").Copy;
};
