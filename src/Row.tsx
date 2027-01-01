import type { ReactNode } from "react";
import { api, type Download, scheduledFor, trouble } from "./api";
import { Channel } from "./Channel";
import { safetyText, totalText } from "./Details";
import { bytes, duration } from "./format";
import { Icon } from "./Icon";
import { startText } from "./schedule";

interface Props {
  download: Download;
  /** Runs an action and shows its error, if any. */
  run: (action: Promise<unknown>) => void;
  onOpen: (download: Download) => void;
  onRemove: (download: Download) => void;
  onNewLink: (download: Download) => void;
}

export function Row({ download: d, run, onOpen, onRemove, onNewLink }: Props) {
  const action = (name: string, icon: ReactNode, onClick: () => void, disabled = false) => (
    <button className="icon" title={name} aria-label={`${name}: ${d.filename}`} disabled={disabled} onClick={onClick}>
      {icon}
    </button>
  );
  return (
    <li className={`row ${d.status}`} onDoubleClick={() => run(api.openDetails(d.id))}>
      <div className="name" title={d.url}>
        {d.filename}
      </div>
      <div className="actions" onDoubleClick={(e) => e.stopPropagation()}>
        {(d.status === "downloading" || d.status === "queued") &&
          action("Pause", <Icon name="pause" />, () => run(api.pause(d.id)))}
        {scheduledFor(d) !== null && action("Start now", <Icon name="resume" />, () => run(api.resume(d.id)))}
        {trouble(d) && action("Try now", <Icon name="retry" />, () => run(api.resume(d.id)))}
        {(d.status === "paused" || d.status === "failed") &&
          action("Download on schedule", <Icon name="schedule" />, () => run(api.schedule(d.id)))}
        {d.status === "failed" && action("Continue with a new link", <Icon name="link" />, () => onNewLink(d))}
        {d.status === "paused" && action("Resume", <Icon name="resume" />, () => run(api.resume(d.id)))}
        {d.status === "failed" && action("Try again", <Icon name="retry" />, () => run(api.resume(d.id)))}
        {d.status === "completed" && (
          <>
            {action("Open", <Icon name="open" />, () => onOpen(d), d.safety === null)}
            {action("Show in folder", <Icon name="folder" />, () => run(api.showInFolder(d.id)))}
          </>
        )}
        {action("Details", <Icon name="details" />, () => run(api.openDetails(d.id)))}
        {action("Remove from list", <Icon name="remove" />, () => onRemove(d))}
      </div>
      {d.status !== "completed" && <Channel download={d} />}
      <div className="detail">{detail(d)}</div>
    </li>
  );
}

function detail(d: Download): string {
  const amount =
    d.total === null
      ? d.downloaded > 0
        ? bytes(d.downloaded)
        : ""
      : `${bytes(d.downloaded)} of ${totalText(d)}`;
  const join = (...parts: (string | false)[]) => parts.filter(Boolean).join(" · ");
  const working = d.connections.filter((c) => c.state !== "finished").length;
  const start = scheduledFor(d);
  switch (d.status) {
    case "queued":
      if (start !== null) return join(`Starts ${startText(start)}`, amount);
      return trouble(d) ?? join("Waiting", amount);
    case "paused":
      return join("Paused", amount);
    case "failed":
      return d.error ?? "Failed.";
    case "completed":
      return join(bytes(d.downloaded), safetyText(d), d.dir);
    case "downloading":
      if (d.combining) return "Combining into one video file…";
      if (d.downloaded === 0 && d.speed === 0) return "Connecting…";
      return join(
        amount,
        `${bytes(d.speed)}/s`,
        d.total !== null && d.speed > 0 && `${duration((d.total - d.downloaded) / d.speed)} left`,
        working > 0 && `${working} ${working === 1 ? "connection" : "connections"}`,
      );
  }
}
