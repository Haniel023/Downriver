import type { Settings } from "./api";

const clock = (date: Date) => date.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });

/** Minutes since midnight, the way people here write the time. */
export function timeText(minutes: number): string {
  return clock(new Date(2000, 0, 1, 0, minutes));
}

/** When a scheduled download starts, such as "tomorrow at 12:00 AM". */
export function startText(at: number): string {
  const start = new Date(at);
  const day = (offset: number) => {
    const date = new Date();
    date.setDate(date.getDate() + offset);
    return date.toDateString();
  };
  if (start.toDateString() === day(0)) return `today at ${clock(start)}`;
  if (start.toDateString() === day(1)) return `tomorrow at ${clock(start)}`;
  return `${start.toLocaleDateString([], { weekday: "long" })} at ${clock(start)}`;
}

interface Props {
  settings: Settings;
  checked: boolean;
  onChange: (checked: boolean) => void;
}

export function ScheduleCheck({ settings, checked, onChange }: Props) {
  const { scheduleFrom: from, scheduleUntil: until } = settings;
  const when = until === null ? `at ${timeText(from)}` : `between ${timeText(from)} and ${timeText(until)}`;
  return (
    <label className="check">
      <input type="checkbox" checked={checked} onChange={(e) => onChange(e.target.checked)} />
      Download on schedule, {when}
    </label>
  );
}
