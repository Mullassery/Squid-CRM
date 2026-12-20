"use client";

import { useState } from "react";

export interface Bar {
  label: string;
  value: number;
  /** A second value on the same scale, e.g. weighted beside total. */
  second?: number;
  href?: string;
}

/** Horizontal bars on one scale, with the figures also available as a table. */
export function BarChart({ bars, format, name, secondName, caption }: {
  bars: Bar[]; format: (value: number) => string; name: string; secondName?: string; caption: string;
}) {
  const [table, setTable] = useState(false);
  const max = Math.max(...bars.flatMap((b) => [b.value, b.second ?? 0]), 0);
  const width = (value: number) => `${max ? Math.max((value / max) * 100, value ? 0.6 : 0) : 0}%`;
  return (
    <figure className="chart" aria-label={caption}>
      <div className="chart-head">
        {secondName ? <div className="legend"><span><i className="s1" />{name}</span><span><i className="s2" />{secondName}</span></div> : <span />}
        <button type="button" className="text-link small" aria-pressed={table} onClick={() => setTable(!table)}>{table ? "Show chart" : "Show table"}</button>
      </div>
      {table ? (
        <table className="table">
          <thead><tr><th /><th>{name}</th>{secondName ? <th>{secondName}</th> : null}</tr></thead>
          <tbody>{bars.map((b) => <tr key={b.label}><td>{b.label}</td><td className="numeric">{format(b.value)}</td>{secondName ? <td className="numeric">{format(b.second ?? 0)}</td> : null}</tr>)}</tbody>
        </table>
      ) : (
        <div className="bars">
          {bars.map((b) => (
            <div key={b.label} className="bar-row" tabIndex={0} aria-label={`${b.label}: ${name} ${format(b.value)}${secondName ? `, ${secondName} ${format(b.second ?? 0)}` : ""}`}>
              <span className="bar-label" title={b.label}>{b.label}</span>
              <span className="bar-track">
                <span className="bar-line"><span className="bar s1" style={{ width: width(b.value) }} /><span className="bar-value">{format(b.value)}</span></span>
                {secondName ? <span className="bar-line"><span className="bar s2" style={{ width: width(b.second ?? 0) }} /><span className="bar-value">{format(b.second ?? 0)}</span></span> : null}
              </span>
              <span className="bar-tip" aria-hidden="true"><strong>{b.label}</strong><span><i className="s1" />{name}: {format(b.value)}</span>{secondName ? <span><i className="s2" />{secondName}: {format(b.second ?? 0)}</span> : null}</span>
            </div>
          ))}
        </div>
      )}
    </figure>
  );
}
