import { useEffect, useState } from "react";
import * as ipc from "./ipc";

type Transfer = { id: string; done: number; busy: boolean; error?: string };

/** Keep the optional download running across page changes. The selected
 * model's download and progress always belong to the cleanup supervisor. */
export function useCleanupModels(
  visible: boolean,
  status: ipc.CleanupStatus | undefined,
  notice: (message: string) => void,
) {
  const [models, setModels] = useState<ipc.CleanupModel[]>([]);
  const [transfer, setTransfer] = useState<Transfer>();
  useEffect(() => {
    if (!visible) return;
    let active = true;
    ipc
      .listCleanupModels()
      .then((rows) => active && setModels(rows))
      .catch((e) => active && notice(String(e)));
    return () => {
      active = false;
    };
  }, [visible, status?.model, status?.state, transfer?.busy, notice]);

  async function download(model: ipc.CleanupModel) {
    const id = model.id;
    setTransfer({ id, done: 0, busy: true });
    try {
      await ipc.downloadCleanupModel(id, (done) =>
        setTransfer((t) => (t?.id === id && t.busy ? { ...t, done } : t)),
      );
      setTransfer(undefined);
    } catch (e) {
      setTransfer({ id, done: 0, busy: false, error: String(e) });
    }
  }
  return { models, transfer, download };
}
