export function formatCompactTokens(n?: number | null): string {
  const val = Number(n || 0);
  if (val >= 1_000_000) return `${(val / 1_000_000).toFixed(2)}M`;
  if (val >= 10_000) return `${(val / 1_000).toFixed(1)}k`;
  if (val >= 1_000) return `${(val / 1_000).toFixed(2)}k`;
  return String(val);
}

export function formatProcessDuration(ms: number): string {
  const safeMs = Math.max(0, Math.floor(ms));
  if (safeMs < 1_000) return `${safeMs}ms`;
  const totalSecs = safeMs / 1_000;
  if (totalSecs < 10) return `${totalSecs.toFixed(1)}s`;
  const wholeSecs = Math.floor(totalSecs);
  if (wholeSecs < 60) return `${wholeSecs}s`;
  const mins = Math.floor(wholeSecs / 60);
  const secs = wholeSecs % 60;
  if (mins < 60) return `${mins}m ${String(secs).padStart(2, '0')}s`;
  const hours = Math.floor(mins / 60);
  const remMins = mins % 60;
  return `${hours}h ${String(remMins).padStart(2, '0')}m ${String(secs).padStart(2, '0')}s`;
}

export function extractPartArrayText(val: unknown): string {
  if (!val) return '';
  if (typeof val === 'string') return val;
  if (Array.isArray(val)) {
    return val
      .map((part) => {
        if (typeof part === 'string') return part;
        if (part && typeof part === 'object' && 'text' in part) {
          return String((part as { text?: unknown }).text || '');
        }
        return JSON.stringify(part);
      })
      .filter(Boolean)
      .join('\n');
  }
  if (typeof val === 'object' && 'text' in (val as Record<string, unknown>)) {
    return String((val as { text?: unknown }).text || '');
  }
  return JSON.stringify(val);
}

export function formatValueAsYaml(val: unknown, indent = 0): string {
  const pad = '  '.repeat(indent);
  if (val === null || val === undefined) return 'null';
  if (typeof val === 'boolean' || typeof val === 'number') return String(val);
  if (typeof val === 'string') {
    if (val === '') return '""';
    const normalized = val.replace(/\r\n/g, '\n');
    if (normalized.includes('\n')) {
      const childPad = '  '.repeat(indent + 1);
      return (
        '|\n' +
        normalized
          .split('\n')
          .map((line) => `${childPad}${line}`)
          .join('\n')
      );
    }
    return normalized;
  }
  if (Array.isArray(val)) {
    if (val.length === 0) return '[]';
    return val
      .map((entry) => {
        if (
          entry === null ||
          entry === undefined ||
          typeof entry === 'boolean' ||
          typeof entry === 'number'
        ) {
          return `${pad}- ${String(entry)}`;
        }
        if (typeof entry === 'string') {
          const norm = entry.replace(/\r\n/g, '\n');
          if (!norm.includes('\n')) {
            return `${pad}- ${norm === '' ? '""' : norm}`;
          }
          const childPad = '  '.repeat(indent + 1);
          return (
            `${pad}- |\n` +
            norm
              .split('\n')
              .map((l) => `${childPad}${l}`)
              .join('\n')
          );
        }
        const nested = formatValueAsYaml(entry, indent + 1);
        return `${pad}-\n${nested}`;
      })
      .join('\n');
  }
  if (typeof val === 'object') {
    const entries = Object.entries(val as Record<string, unknown>);
    if (entries.length === 0) return '{}';
    return entries
      .map(([k, v]) => {
        if (
          v === null ||
          v === undefined ||
          typeof v === 'boolean' ||
          typeof v === 'number'
        ) {
          return `${pad}${k}: ${String(v)}`;
        }
        if (typeof v === 'string') {
          const norm = v.replace(/\r\n/g, '\n');
          if (!norm.includes('\n')) {
            return `${pad}${k}: ${norm === '' ? '""' : norm}`;
          }
          const childPad = '  '.repeat(indent + 1);
          return (
            `${pad}${k}: |\n` +
            norm
              .split('\n')
              .map((l) => `${childPad}${l}`)
              .join('\n')
          );
        }
        if (Array.isArray(v) && v.length === 0) {
          return `${pad}${k}: []`;
        }
        if (
          typeof v === 'object' &&
          !Array.isArray(v) &&
          Object.keys(v as Record<string, unknown>).length === 0
        ) {
          return `${pad}${k}: {}`;
        }
        return `${pad}${k}:\n${formatValueAsYaml(v, indent + 1)}`;
      })
      .join('\n');
  }
  return String(val);
}

export function formatItemTimestamp(iso: string): { short: string; full: string } | null {
  if (!iso) return null;
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return null;
  const short = d.toLocaleTimeString([], {
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
    hour12: false,
  });
  const full = d.toLocaleString([], {
    year: 'numeric',
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
    hour12: false,
  });
  return { short, full };
}

