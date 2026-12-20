"use client";

import { useState } from "react";
import Link from "next/link";
import {
  createLinked, crm, formatMoney, formatWhen, objectInfo, recordHref,
  type Association, type CrmField, type CrmRecord, type RecordRef,
} from "@/lib/crm";
import { formatApiError } from "@/lib/api";
import type { JsonValue } from "@/lib/types";
import { useAsyncData } from "@/hooks/useAsyncData";
import { useCrm } from "@/hooks/useCrm";
import { FieldInput, FieldValue, RecordPicker } from "./fields";
import { RecordDialog } from "./record-dialog";
import { Alert, Button, IconButton, LoadingBlock, Modal, Spinner } from "./ui";
import { Icon } from "./icons";

/** Properties of a record, each edited in place. */
export function Properties({ record, fields, readOnly, onSaved, only }: {
  record: CrmRecord; fields: CrmField[]; readOnly?: boolean; onSaved: (record: CrmRecord) => void; only?: string[];
}) {
  const [showEmpty, setShowEmpty] = useState(false);
  const own = fields.filter((f) => !f.group && !(only && !only.includes(f.key)) && !["body"].includes(f.key));
  const empty = (f: CrmField) => {
    const value = record.fields[f.key];
    return value === null || value === undefined || value === "" || (f.kind === "money" && (value as { amountMicros: unknown }).amountMicros === null);
  };
  // Fields that can be filled in are always offered; empty figures are noise.
  const shown = own.filter((f) => f.editable || !empty(f) || showEmpty);
  return (
    <div>
      <dl className="properties">
        {shown.map((field) => <Property key={field.key} field={field} record={record} readOnly={readOnly || !field.editable} onSaved={onSaved} />)}
      </dl>
      {!only && own.length > shown.length ? <button type="button" className="text-link small" onClick={() => setShowEmpty(true)}>Show {own.length - shown.length} empty fields</button> : null}
    </div>
  );
}

function Property({ field, record, readOnly, onSaved }: { field: CrmField; record: CrmRecord; readOnly?: boolean; onSaved: (record: CrmRecord) => void }) {
  const [draft, setDraft] = useState<{ value: JsonValue } | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const value = record.fields[field.key];
  const id = `prop-${field.key}`;
  async function save() {
    setBusy(true);
    setError(null);
    try {
      const next = await crm.update(record.object, record.id, { [field.key]: draft?.value ?? null });
      setDraft(null);
      onSaved({ ...next, object: record.object });
    } catch (cause) {
      setError(formatApiError(cause));
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className="property">
      <dt><label htmlFor={draft ? id : undefined}>{field.label}</label></dt>
      <dd>
        {draft ? (
          <form onSubmit={(e) => { e.preventDefault(); void save(); }} onKeyDown={(e) => e.key === "Escape" && setDraft(null)}>
            <FieldInput id={id} field={field} autoFocus value={draft.value} label={record.labels[field.relation ?? ""]?.[String(value)]} onChange={(next) => setDraft({ value: next })} />
            <div className="inline-actions">
              <Button size="sm" variant="primary" type="submit" disabled={busy}>{busy ? <Spinner /> : null} Save</Button>
              <Button size="sm" type="button" onClick={() => setDraft(null)}>Cancel</Button>
            </div>
            {error ? <div className="cell-error" role="alert">{error}</div> : null}
          </form>
        ) : (
          <>
            <FieldValue field={field} value={value} labels={record.labels} />
            {readOnly ? null : <button type="button" className="cell-edit" aria-label={`Edit ${field.label}`} onClick={() => setDraft({ value: (value ?? null) as JsonValue })}><Icon name="edit" size={13} /></button>}
          </>
        )}
      </dd>
    </div>
  );
}

/** Records this one is connected to, by object. */
export function Associations({ record, version, onChanged }: { record: RecordRef; version: number; onChanged: () => void }) {
  const { config, customObjects, attempt } = useCrm();
  const { data, error } = useAsyncData(() => crm.associations(record.object, record.id), [record.object, record.id, version]);
  const [linking, setLinking] = useState<string | null>(null);
  const [creating, setCreating] = useState<string | null>(null);
  if (error) return <Alert tone="error">{error}</Alert>;
  if (!data) return <LoadingBlock />;
  const main = (["person", "company", "opportunity"] as const).filter((o) => o !== record.object || data.some((a) => a.object === o));
  const others = [...new Set(data.map((a) => a.object))].filter((o) => !main.includes(o as never) && !["task", "note"].includes(o));
  const name = (object: string) => objectInfo(object)?.labelPlural ?? customObjects.find((c) => c.nameSingular === object)?.labelPlural ?? object;
  return (
    <>
      {[...main, ...others].map((object) => {
        const items = data.filter((a) => a.object === object);
        return (
          <section key={object} className="side-section" aria-label={name(object)}>
            <div className="side-head">
              <h3>{name(object)} <span className="badge">{items.length}</span></h3>
              {config.can.update ? (
                <span className="inline-actions">
                  <IconButton icon="link" label={`Link ${name(object).toLowerCase()}`} onClick={() => setLinking(object)} />
                  {Object.keys(initialFor(object, record)).length ? <IconButton icon="plus" label={`New ${objectInfo(object)?.label.toLowerCase()}`} onClick={() => setCreating(object)} /> : null}
                </span>
              ) : null}
            </div>
            {items.length ? <ul className="plain-list">{items.map((item) => <AssociationRow key={item.id + item.label + item.kind} item={item} onRemove={item.associationId && config.can.update ? () => void attempt(() => crm.dissociate(item.associationId ?? ""), "Link removed.").then((ok) => ok && onChanged()) : undefined} />)}</ul> : <p className="muted small">None linked.</p>}
          </section>
        );
      })}
      {config.can.update ? <Button size="sm" variant="ghost" onClick={() => setLinking("")}><Icon name="link" size={14} /> Link another record</Button> : null}
      {linking !== null ? <LinkDialog record={record} object={linking} onClose={() => setLinking(null)} onDone={() => { setLinking(null); onChanged(); }} /> : null}
      {creating ? <RecordDialog object={creating} open stay initial={initialFor(creating, record)} onClose={() => setCreating(null)} onCreated={onChanged} /> : null}
    </>
  );
}

/** A new deal or person starts out connected to this record. */
function initialFor(object: string, record: RecordRef): Record<string, string> {
  if (object === "opportunity" && record.object === "company") return { companyId: record.id };
  if (object === "opportunity" && record.object === "person") return { pointOfContactId: record.id };
  if (object === "person" && record.object === "company") return { companyId: record.id };
  return {};
}

function AssociationRow({ item, onRemove }: { item: Association; onRemove?: () => void }) {
  return (
    <li className="association">
      <div>
        <Link className="text-link" href={recordHref(item.object, item.id)}>{item.title}</Link>
        <div className="muted small">{[item.label, item.detail, item.amount?.amountMicros != null ? formatMoney(item.amount) : null].filter(Boolean).join(" · ")}</div>
      </div>
      {onRemove ? <IconButton icon="close" label={`Unlink ${item.title}`} onClick={onRemove} /> : null}
    </li>
  );
}

function LinkDialog({ record, object: first, onClose, onDone }: { record: RecordRef; object: string; onClose: () => void; onDone: () => void }) {
  const { config, customObjects, attempt } = useCrm();
  const [object, setObject] = useState(first || "person");
  const [id, setId] = useState("");
  const [label, setLabel] = useState("");
  const choices = [
    ...["person", "company", "opportunity", ...(config.leads ? ["lead"] : [])].map((o) => ({ value: o, label: objectInfo(o)?.label ?? o })),
    ...customObjects.map((o) => ({ value: o.nameSingular, label: o.labelSingular })),
  ];
  return (
    <Modal open onClose={onClose} title="Link a record">
      <form className="stack" onSubmit={(e) => {
        e.preventDefault();
        void attempt(() => crm.associate(record, { object, id }, label.trim()), "Linked.").then((ok) => ok && onDone());
      }}>
        <div className="field"><label className="label" htmlFor="link-object">Type</label>
          <select id="link-object" className="select" value={object} onChange={(e) => { setObject(e.target.value); setId(""); }}>{choices.map((c) => <option key={c.value} value={c.value}>{c.label}</option>)}</select></div>
        <div className="field"><label className="label" htmlFor="link-record">Record</label><RecordPicker key={object} id="link-record" object={object} value={id} onChange={setId} /></div>
        <div className="field"><label className="label" htmlFor="link-label">Relationship</label><input id="link-label" className="input" maxLength={100} placeholder="Optional, e.g. Decision maker" value={label} onChange={(e) => setLabel(e.target.value)} /></div>
        <div className="form-actions"><Button type="button" onClick={onClose}>Cancel</Button><Button type="submit" variant="primary" disabled={!id}>Link</Button></div>
      </form>
    </Modal>
  );
}

/** Open tasks about a record, which can be ticked off. */
export function RecordTasks({ record, version, onChanged }: { record: RecordRef; version: number; onChanged: () => void }) {
  const { config, attempt } = useCrm();
  const [title, setTitle] = useState("");
  const { data, error } = useAsyncData(
    () => crm.timeline(`/rest/crm/records/${record.object}/${record.id}/timeline`, { kinds: "TASK", limit: 100 }),
    [record.object, record.id, version],
  );
  const open = (data?.items ?? []).filter((t) => t.properties.status !== "DONE")
    .sort((a, b) => String(a.properties.dueAt ?? "9").localeCompare(String(b.properties.dueAt ?? "9")));
  return (
    <section className="side-section" aria-label="Open tasks">
      <div className="side-head"><h3>Open tasks <span className="badge">{open.length}</span></h3></div>
      {error ? <Alert tone="error">{error}</Alert> : null}
      <ul className="plain-list">
        {open.map((task) => {
          const due = task.properties.dueAt as string | null;
          return (
            <li key={task.id} className="association">
              <label className="check-label"><input type="checkbox" checked={false} disabled={!config.can.update} aria-label={`Complete ${task.title}`}
                onChange={() => void attempt(() => crm.update("task", task.id, { status: "DONE" }), "Task completed.").then((ok) => ok && onChanged())} /></label>
              <div style={{ flex: 1 }}>
                <Link className="text-link" href={recordHref("task", task.id)}>{task.title || "Untitled task"}</Link>
                {due ? <div className={`small ${new Date(due) < new Date() ? "overdue" : "muted"}`}>Due {formatWhen(due)}</div> : null}
              </div>
            </li>
          );
        })}
      </ul>
      {config.can.update ? (
        <form className="quick-add" onSubmit={(e) => {
          e.preventDefault();
          void attempt(() => createLinked("task", { title: title.trim(), ...(config.memberId ? { assigneeId: config.memberId } : {}) }, record), "Task added.").then((ok) => { if (ok) { setTitle(""); onChanged(); } });
        }}>
          <input className="input" aria-label="New task" placeholder="Add a task…" value={title} onChange={(e) => setTitle(e.target.value)} />
          <Button size="sm" type="submit" disabled={!title.trim()}>Add</Button>
        </form>
      ) : null}
    </section>
  );
}
