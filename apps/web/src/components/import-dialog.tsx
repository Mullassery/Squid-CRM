"use client";

import { useState } from "react";
import { api, formatApiError } from "@/lib/api";
import type { CrmField } from "@/lib/crm";
import { Alert, Button, Modal, Spinner } from "./ui";

interface Result {
  dryRun: boolean;
  created: number;
  updated: number;
  errors: { row: number; message: string }[];
  ignoredColumns: string[];
}

/** Column names of a CSV file. */
function header(csv: string): string[] {
  const out: string[] = [];
  let value = "";
  let quoted = false;
  for (const c of csv.replace(/^\uFEFF/, "")) {
    if (c === '"') quoted = !quoted;
    else if (!quoted && (c === "," || c === "\n")) {
      out.push(value.trim());
      value = "";
      if (c === "\n") return out.filter(Boolean);
    } else if (c !== "\r") value += c;
  }
  return [...out, value.trim()].filter(Boolean);
}

const plain = (text: string) => text.toLowerCase().replace(/[^a-z0-9]/g, "");

export function ImportDialog({ object, plural, fields, onClose, onDone }: {
  object: string; plural: string; fields: CrmField[]; onClose: () => void; onDone: () => void;
}) {
  const [csv, setCsv] = useState("");
  const [mapping, setMapping] = useState<Record<string, string>>({});
  const [matchBy, setMatchBy] = useState("");
  const [result, setResult] = useState<Result | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const targets: { key: string; label: string }[] = [
    { key: "id", label: "Record ID" },
    ...fields.filter((f) => f.editable && !f.group).flatMap((f) => [
      { key: f.key, label: f.label },
      ...(f.kind === "money" ? [{ key: `${f.key}Currency`, label: `${f.label}: currency` }] : []),
    ]),
  ];
  const columns = header(csv);

  async function choose(file: File | undefined) {
    if (!file) return;
    setError(null);
    setResult(null);
    if (file.size > 1_800_000) {
      setError("The file is larger than 1.8 MB. Split it and import the parts.");
      return;
    }
    const text = await file.text();
    setCsv(text);
    const next: Record<string, string> = {};
    for (const column of header(text)) {
      const match = targets.find((t) => t.key === column) ?? targets.find((t) => plain(t.key) === plain(column) || plain(t.label) === plain(column));
      next[column] = match && !Object.values(next).includes(match.key) ? match.key : "";
    }
    setMapping(next);
    setMatchBy(Object.values(next).includes("id") ? "id" : "");
  }
  async function run(dryRun: boolean) {
    setBusy(true);
    setError(null);
    try {
      setResult(await api.post<Result>(`/rest/crm/import/${object}`, { csv, mapping, dryRun, ...(matchBy ? { matchBy } : {}) }));
      if (!dryRun) onDone();
    } catch (cause) {
      setError(formatApiError(cause));
    } finally {
      setBusy(false);
    }
  }
  const finished = result && !result.dryRun;
  const matches = ["id", "email", "name"].filter((key) => Object.values(mapping).includes(key));
  return (
    <Modal open onClose={onClose} wide title={`Import ${plural.toLowerCase()}`} description="CSV with a header row, up to 2,000 rows. Custom fields can be imported; related records are found by ID or name."
      footer={finished ? <Button variant="primary" onClick={onClose}>Done</Button> : (
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button disabled={!columns.length || busy} onClick={() => void run(true)}>Check file</Button>
          <Button variant="primary" disabled={!result || busy || result.created + result.updated === 0} onClick={() => void run(false)}>{busy ? <Spinner /> : null} Import</Button>
        </>
      )}>
      <div className="stack">
        {error ? <Alert tone="error">{error}</Alert> : null}
        {!finished ? <input type="file" accept=".csv,text/csv" aria-label="CSV file" onChange={(e) => void choose(e.target.files?.[0])} /> : null}
        {columns.length && !finished ? (
          <>
            <table className="table">
              <thead><tr><th>Column in the file</th><th>Field</th></tr></thead>
              <tbody>
                {columns.map((column) => (
                  <tr key={column}>
                    <td>{column}</td>
                    <td>
                      <select className="select" aria-label={`Field for ${column}`} value={mapping[column] ?? ""} onChange={(e) => { setMapping({ ...mapping, [column]: e.target.value }); setResult(null); }}>
                        <option value="">Do not import</option>
                        {targets.map((t) => <option key={t.key} value={t.key} disabled={t.key !== mapping[column] && Object.values(mapping).includes(t.key)}>{t.label}</option>)}
                      </select>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
            <div className="field">
              <label className="label" htmlFor="match-by">Existing records</label>
              <select id="match-by" className="select" value={matchBy} onChange={(e) => { setMatchBy(e.target.value); setResult(null); }}>
                <option value="">Add every row as a new record</option>
                {matches.map((key) => <option key={key} value={key}>Update records with the same {key === "id" ? "record ID" : key}</option>)}
              </select>
            </div>
          </>
        ) : null}
        {result ? (
          <>
            <Alert tone={result.errors.length ? "warning" : "success"}>
              {result.dryRun ? "This will create" : "Created"} {result.created} and {result.dryRun ? "update" : "updated"} {result.updated}.
              {result.errors.length ? ` ${result.errors.length} row${result.errors.length === 1 ? "" : "s"} ${result.dryRun ? "will be" : "were"} skipped.` : ""}
            </Alert>
            {result.errors.length ? <ul className="plain-list small">{result.errors.slice(0, 20).map((e) => <li key={`${e.row}${e.message}`}>Row {e.row}: {e.message}</li>)}{result.errors.length > 20 ? <li>… and {result.errors.length - 20} more</li> : null}</ul> : null}
          </>
        ) : null}
      </div>
    </Modal>
  );
}
