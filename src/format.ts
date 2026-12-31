/** Uses the same units as File Explorer, where 1 KB is 1,024 bytes. */
export function bytes(n: number): string {
  const units = ["bytes", "KB", "MB", "GB", "TB"];
  let i = 0;
  // 1023.5 and up would round to 1024.
  while (n >= 1023.5 && i < units.length - 1) {
    n /= 1024;
    i++;
  }
  const digits = i === 0 || n >= 100 ? 0 : n >= 10 ? 1 : 2;
  return `${n.toFixed(digits)} ${units[i]}`;
}

/** What to say about a size before downloading. Videos only have an estimate. */
export function sizeText(total: number | null, video: { size: number | null } | null): string {
  if (video?.size) return `About ${bytes(video.size)}`;
  return total === null ? "Size unknown" : bytes(total);
}

export function duration(seconds: number): string {
  if (seconds < 60) return `${Math.max(1, Math.round(seconds))} sec`;
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return `${minutes} min`;
  const hours = Math.floor(minutes / 60);
  return hours < 48 ? `${hours} hr ${minutes % 60} min` : `${Math.round(hours / 24)} days`;
}

export function site(url: string): string {
  return new URL(url).hostname;
}
