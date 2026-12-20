"use client";

import { useState } from "react";
import Link from "next/link";
import { api, apiUrl } from "@/lib/api";
import { formatWhen, recordHref } from "@/lib/crm";
import { formatEmail, formatFullName } from "@/lib/format";
import type { JsonObject, JsonValue } from "@/lib/types";
import { useAsyncData } from "@/hooks/useAsyncData";
import { useCrm } from "@/hooks/useCrm";
import { Alert, Badge, Button, ConfirmDialog, Drawer, EmptyState, IconButton, LoadingBlock, Modal, PageHeader } from "@/components/ui";
import { Icon } from "@/components/icons";

interface Audience { id: string; name: string; description: string | null; version: number; updated_at: string }
interface Export { id: string; format: string; row_count: number; restricted_excluded: number; created_at: string }
interface Member { id: string; name: { firstName?: string; lastName?: string }; emails: { primaryEmail?: string }; processingRestricted: boolean }

const FIELDS: [string, string][] = [["PrimaryEmail", "Email"], ["FirstName", "First name"], ["LastName", "Last name"], ["JobTitle", "Job title"], ["CompanyName", "Company name"]];
const OPS: [string, string][] = [["contains", "contains"], ["Eq", "is"], ["Neq", "is not"], ["StartsWith", "starts with"], ["EndsWith", "ends with"], ["empty", "is empty"], ["filled", "is not empty"]];
interface Rule { field: string; op: string; value: string }

function expression(rule: Rule): JsonValue {
  const escaped = rule.value.replace(/[\\%_]/g, "\\$&");
  const op: JsonObject = rule.op === "contains" ? { ILike: `%${escaped}%` } : rule.op === "empty" ? { IsNull: true } : rule.op === "filled" ? { IsNull: false } : { [rule.op]: rule.value };
  return { [rule.field]: op };
}

export default function AudiencesPage() {
  const { config, attempt } = useCrm();
  const { data, error, reload } = useAsyncData(() => api.get<{ data: Audience[]; totalCount: number }>("/api/v1/audiences", { limit: 100 }), []);
  const [creating, setCreating] = useState(false);
  const [open, setOpen] = useState<Audience | null>(null);
  const [removing, setRemoving] = useState<Audience | null>(null);
  return (
    <>
      <PageHeader title="Audiences" description="Groups of people defined by rules and evaluated live, to review or export as a snapshot. Audiences for journeys are defined in PyCustomerHub."
        actions={config.can.update ? <Button size="sm" variant="primary" onClick={() => setCreating(true)}><Icon name="plus" size={15} /> New audience</Button> : undefined} />
      {error ? <Alert tone="error">{error}</Alert> : !data ? <LoadingBlock /> : !data.data.length ? <EmptyState icon="filter" title="No audiences yet" description="Define one by email, name, job title or company." /> : (
        <div className="card"><ul className="task-list">{data.data.map((a) => (
          <li key={a.id}><div><button type="button" className="text-link cell-title" onClick={() => setOpen(a)}>{a.name}</button><div className="muted small">{a.description || "No description"} · version {a.version} · changed {formatWhen(a.updated_at)}</div></div><span className="spacer" />
            <Button size="sm" onClick={() => setOpen(a)}>Members</Button>{config.can.archive ? <IconButton icon="trash" label={`Delete ${a.name}`} onClick={() => setRemoving(a)} /> : null}</li>
        ))}</ul></div>
      )}
      {creating ? <NewAudience onClose={() => setCreating(false)} onDone={() => { setCreating(false); reload(); }} /> : null}
      {open ? <AudienceDrawer audience={open} onClose={() => setOpen(null)} /> : null}
      <ConfirmDialog open={Boolean(removing)} title={`Delete ${removing?.name ?? ""}?`} description="The people in it are not affected." onClose={() => setRemoving(null)}
        onConfirm={() => void attempt(async () => { await api.delete(`/api/v1/audiences/${removing?.id}`); return true; }, "Audience deleted.").then(() => { setRemoving(null); reload(); })} />
    </>
  );
}

function NewAudience({ onClose, onDone }: { onClose: () => void; onDone: () => void }) {
  const { attempt } = useCrm();
  const [name, setName] = useState("");
  const [description, setDescription] = useState("");
  const [join, setJoin] = useState("And");
  const [rules, setRules] = useState<Rule[]>([{ field: "PrimaryEmail", op: "contains", value: "" }]);
  const set = (i: number, patch: Partial<Rule>) => setRules(rules.map((r, n) => (n === i ? { ...r, ...patch } : r)));
  const complete = name.trim() && rules.length && rules.every((r) => ["empty", "filled"].includes(r.op) || r.value.trim());
  return (
    <Modal open wide onClose={onClose} title="New audience">
      <form className="stack" onSubmit={(e) => {
        e.preventDefault();
        void attempt(() => api.post("/api/v1/audiences", { name: name.trim(), description: description.trim() || null, filter: { [join]: rules.map(expression) } }), "Audience created.").then((ok) => ok && onDone());
      }}>
        <div className="form-grid">
          <div className="field"><label className="label" htmlFor="audience-name">Name</label><input id="audience-name" className="input" autoFocus value={name} onChange={(e) => setName(e.target.value)} /></div>
          <div className="field"><label className="label" htmlFor="audience-about">Description</label><input id="audience-about" className="input" value={description} onChange={(e) => setDescription(e.target.value)} /></div>
        </div>
        <div className="filter-group">
          <div className="filter-op">People matching <select className="select" aria-label="Match all or any" value={join} onChange={(e) => setJoin(e.target.value)}><option value="And">all</option><option value="Or">any</option></select> of these</div>
          {rules.map((rule, i) => (
            <div key={i} className="filter-rule">
              <select className="select" aria-label="Field" value={rule.field} onChange={(e) => set(i, { field: e.target.value })}>{FIELDS.map(([k, l]) => <option key={k} value={k}>{l}</option>)}</select>
              <select className="select" aria-label="Condition" value={rule.op} onChange={(e) => set(i, { op: e.target.value })}>{OPS.map(([k, l]) => <option key={k} value={k}>{l}</option>)}</select>
              {["empty", "filled"].includes(rule.op) ? null : <input className="input" aria-label="Value" value={rule.value} onChange={(e) => set(i, { value: e.target.value })} />}
              <IconButton type="button" icon="close" label="Remove condition" disabled={rules.length === 1} onClick={() => setRules(rules.filter((_, n) => n !== i))} />
            </div>
          ))}
          <div><Button type="button" size="sm" variant="ghost" onClick={() => setRules([...rules, { field: "JobTitle", op: "contains", value: "" }])}><Icon name="plus" size={14} /> Add condition</Button></div>
        </div>
        <div className="form-actions"><Button type="button" onClick={onClose}>Cancel</Button><Button type="submit" variant="primary" disabled={!complete}>Create audience</Button></div>
      </form>
    </Modal>
  );
}

function AudienceDrawer({ audience, onClose }: { audience: Audience; onClose: () => void }) {
  const { attempt } = useCrm();
  const path = `/api/v1/audiences/${audience.id}`;
  const { data, error } = useAsyncData(() => api.get<{ data: { people: Member[] }; totalCount: number }>(`${path}/members`, { limit: 50 }), [path]);
  const exports = useAsyncData(() => api.get<{ data: Export[] }>(`${path}/exports`), [path]);
  return (
    <Drawer title={audience.name} onClose={onClose} actions={<Button size="sm" onClick={() => void attempt(() => api.post(`${path}/exports`, { format: "csv" }), "Snapshot created.").then((ok) => ok && exports.reload())}>Create CSV snapshot</Button>}>
      {error ? <Alert tone="error">{error}</Alert> : !data ? <LoadingBlock /> : (
        <section><h3>{data.totalCount.toLocaleString()} {data.totalCount === 1 ? "member" : "members"}</h3>
          <ul className="plain-list">{data.data.people.map((p) => <li key={p.id} className="association"><div><Link className="text-link" href={recordHref("person", p.id)}>{formatFullName(p.name)}</Link><div className="muted small">{formatEmail(p.emails)}</div></div>{p.processingRestricted ? <Badge tone="warning">Not exported</Badge> : null}</li>)}</ul>
          {data.totalCount > data.data.people.length ? <p className="muted small">The first {data.data.people.length} are shown.</p> : null}</section>
      )}
      <section><h3>Snapshots</h3>{exports.error ? <Alert tone="error">{exports.error}</Alert> : null}
        <ul className="plain-list">{exports.data?.data.map((x) => <li key={x.id} className="association"><div>{formatWhen(x.created_at)}<div className="muted small">{x.row_count} people{x.restricted_excluded ? `, ${x.restricted_excluded} left out because their processing is restricted` : ""}</div></div><a className="text-link" href={apiUrl(`${path}/exports/${x.id}`)} download>Download</a></li>)}</ul>
        {exports.data && !exports.data.data.length ? <p className="muted small">None yet.</p> : null}</section>
    </Drawer>
  );
}
