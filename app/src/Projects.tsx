import { useMemo, useState } from "react";
import { api, daysSince, formatBytes, lastUsedText, tildify, type Finding, type Item, type Selection } from "./api";
import { RuleText, SafetyBadge } from "./Findings";

const IDLE: [number, string][] = [
  [0, "any time"],
  [14, "over 2 weeks ago"],
  [30, "over a month ago"],
  [90, "over 3 months ago"],
  [180, "over 6 months ago"],
];

interface Row {
  item: Item;
  finding: Finding;
}

interface Project {
  path: string;
  lastUsed: number | null;
  total: number;
  rows: Row[];
}

interface Props {
  home: string;
  fileManager: string;
  pathSep: string;
  /** Findings of the "projects" category only. */
  findings: Finding[];
  selected: Map<string, Selection>;
  onChange: (next: Map<string, Selection>) => void;
}

/** Installed packages and builds inside projects, one card per project. */
export function Projects({ home, fileManager, pathSep, findings, selected, onChange }: Props) {
  const [idleDays, setIdleDays] = useState(30);
  const [open, setOpen] = useState<Set<string>>(new Set());

  const all = useMemo(() => {
    const byPath = new Map<string, Project>();
    for (const finding of findings) {
      for (const item of finding.items) {
        const path = item.project ?? item.path;
        const p = byPath.get(path) ?? { path, lastUsed: item.last_used, total: 0, rows: [] };
        p.total += item.bytes;
        p.rows.push({ item, finding });
        byPath.set(path, p);
      }
    }
    for (const p of byPath.values()) p.rows.sort((a, b) => b.item.bytes - a.item.bytes);
    return [...byPath.values()].sort((a, b) => b.total - a.total);
  }, [findings]);

  const shown = useMemo(
    // An unknown date never counts as unused.
    () => all.filter((p) => idleDays === 0 || (daysSince(p.lastUsed) ?? -1) >= idleDays),
    [all, idleDays],
  );
  const rows = shown.flatMap((p) => p.rows);
  const allSelected = rows.length > 0 && rows.every((r) => selected.has(r.item.path));

  const toggle = (rows: Row[], on: boolean) => {
    const next = new Map(selected);
    for (const { item, finding } of rows) {
      if (on) next.set(item.path, { rule_id: finding.rule_id, path: item.path, bytes: item.bytes });
      else next.delete(item.path);
    }
    onChange(next);
  };

  const changeIdle = (days: number) => {
    // Never keep something selected that the filter hides.
    const inProjects = new Set(all.flatMap((p) => p.rows.map((r) => r.item.path)));
    onChange(new Map([...selected].filter(([path]) => !inProjects.has(path))));
    setIdleDays(days);
  };

  if (all.length === 0) {
    return <p className="empty">No installed packages or builds were found inside your projects.</p>;
  }

  return (
    <div className="projects">
      <div className="large-controls">
        <label>
          Projects last used{" "}
          <select value={idleDays} onChange={(e) => changeIdle(Number(e.target.value))}>
            {IDLE.map(([days, label]) => (
              <option key={days} value={days}>
                {label}
              </option>
            ))}
          </select>
        </label>
        <span className="muted">
          {shown.length} of {all.length} projects · {formatBytes(shown.reduce((s, p) => s + p.total, 0))} of{" "}
          {formatBytes(all.reduce((s, p) => s + p.total, 0))}
        </span>
        {rows.length > 0 && (
          <button onClick={() => toggle(rows, !allSelected)}>{allSelected ? "Deselect these" : "Select these"}</button>
        )}
      </div>
      <p className="small muted">
        Packages and builds your tools can create again: your code is never listed, nor any folder with files committed
        to git. The date is the last change to the project&apos;s files, git history, packages or builds.
      </p>

      {shown.length === 0 && <p className="empty">You have used every project more recently than that.</p>}

      {shown.map((p) => {
        const count = p.rows.filter((r) => selected.has(r.item.path)).length;
        const isOpen = open.has(p.path);
        return (
          <div key={p.path} className={`finding${count > 0 ? " has-selection" : ""}`}>
            <div className="finding-head">
              <input
                type="checkbox"
                aria-label={`Select ${p.path}`}
                checked={count === p.rows.length}
                ref={(el) => {
                  if (el) el.indeterminate = count > 0 && count < p.rows.length;
                }}
                onChange={(e) => toggle(p.rows, e.target.checked)}
              />
              <button
                className="finding-title"
                aria-expanded={isOpen}
                onClick={() => {
                  const next = new Set(open);
                  if (isOpen) next.delete(p.path);
                  else next.add(p.path);
                  setOpen(next);
                }}
              >
                <span className="chev">{isOpen ? "▾" : "▸"}</span>
                <strong className="project-path" title={p.path}>
                  {tildify(p.path, home, pathSep)}
                </strong>
                <span className="muted nowrap">{lastUsedText(p.lastUsed)}</span>
              </button>
              <button className="ghost small" onClick={() => api.revealPath(p.path)}>
                Show in {fileManager}
              </button>
              <span className="size">{formatBytes(p.total)}</span>
            </div>
            {isOpen && (
              <ul className="items">
                {p.rows.map(({ item, finding }) => (
                  <li key={item.path}>
                    <label>
                      <input
                        type="checkbox"
                        checked={selected.has(item.path)}
                        onChange={(e) => toggle([{ item, finding }], e.target.checked)}
                      />
                      <span className="project-item">
                        <span className="path" title={item.path}>
                          {item.path.startsWith(p.path + pathSep) ? item.path.slice(p.path.length + 1) : item.path}
                        </span>
                        <span className="small muted">
                          <RuleText text={finding.explanation} />
                        </span>
                      </span>
                    </label>
                    <SafetyBadge safety={finding.safety} />
                    <span className="size">{formatBytes(item.bytes)}</span>
                  </li>
                ))}
              </ul>
            )}
          </div>
        );
      })}
    </div>
  );
}
