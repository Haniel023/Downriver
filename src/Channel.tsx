import type { Download } from "./api";

/** Each connection fills its own stretch of the file, drawn where it belongs. */
export function Channel({ download: d }: { download: Download }) {
  const total = d.total ?? 0;
  const known = total > 0;
  const pieces = d.segments.length > 0 ? d.segments : [{ start: 0, pos: d.downloaded, end: total }];
  const waiting = d.status === "downloading" && !known;
  return (
    <div
      className={waiting ? `channel unknown ${d.status}` : `channel ${d.status}`}
      role="progressbar"
      aria-label={d.filename}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={percent(d)}
    >
      {known &&
        pieces.map((s) => (
          <span
            key={s.start}
            style={{ left: `${(s.start / total) * 100}%`, width: `${((s.pos - s.start) / total) * 100}%` }}
          />
        ))}
    </div>
  );
}

export function percent(d: Download): number | undefined {
  return d.total ? Math.floor((d.downloaded / d.total) * 100) : undefined;
}
