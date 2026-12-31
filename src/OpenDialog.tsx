import type { Download } from "./api";
import { Dialog } from "./Dialog";
import { site } from "./format";
import { riskText } from "./SaveFields";

interface Props {
  download: Download;
  onClose: () => void;
  onOpen: () => void;
}

/** Asks before opening something that can do harm. */
export function OpenDialog({ download: d, onClose, onOpen }: Props) {
  return (
    <Dialog
      title="Open this file?"
      onClose={onClose}
      onSubmit={() => {
        onOpen();
        onClose();
      }}
    >
      <p className="wrap">
        <b>{d.filename}</b> came from <b>{site(d.url)}</b>.
      </p>
      {d.risk && <p>{riskText(d.risk)}</p>}
      <p className="hint">
        {d.safety === "noThreats"
          ? "Your antivirus found no threats, but it can miss new ones."
          : "This file wasn't checked by an antivirus."}
      </p>
      <div className="buttons">
        <button type="button" autoFocus onClick={onClose}>
          Cancel
        </button>
        <button className="danger">Open anyway</button>
      </div>
    </Dialog>
  );
}
