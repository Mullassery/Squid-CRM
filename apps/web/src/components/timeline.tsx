"use client";

import { useState, type FormEvent } from "react";
import Link from "next/link";
import { createLinked, crm, formatDuration, formatWhen, localInput, recordHref, relativeTime, type RecordRef, type TimelineItem } from "@/lib/crm";
import { formatApiError } from "@/lib/api";
import type { JsonObject } from "@/lib/types";
import { humanize } from "@/lib/format";
import { useAsyncData } from "@/hooks/useAsyncData";
import { useCrm } from "@/hooks/useCrm";
import { useMemberOptions } from "./fields";
import { Alert, Badge, Button, EmptyState, LoadingBlock, Modal, Spinner } from "./ui";
import { Icon, type IconName } from "./icons";

const KINDS: Record<string, { icon: IconName; label: string }> = {
  NOTE: { icon: "note", label: "Note" },
  TASK: { icon: "check", label: "Task" },
  TASK_COMPLETED: { icon: "check", label: "Task completed" },
  CALL: { icon: "phone", label: "Call" },
  MEETING: { icon: "calendar", label: "Meeting" },
  EMAIL: { icon: "mail", label: "Email" },
  MESSAGE: { icon: "mail", label: "Message" },
  EVENT: { icon: "webhook", label: "External event" },
  STAGE_CHANGED: { icon: "target", label: "Stage changed" },
  LEAD_CONVERTED: { icon: "spark", label: "Lead converted" },
  RECORD_CREATED: { icon: "plus", label: "Created" },
  RECORD_UPDATED: { icon: "edit", label: "Updated" },
  RECORD_ARCHIVED: { icon: "trash", label: "Archived" },
  RECORD_RESTORED: { icon: "refresh", label: "Restored" },
};
const FILTERS: [string, string][] = [
  ["", "Everything"],
  ["NOTE", "Notes"],
  ["CALL,MEETING", "Calls and meetings"],
  ["EMAIL,MESSAGE", "Emails and messages"],
  ["TASK,TASK_COMPLETED", "Tasks"],
  ["RECORD_CREATED,RECORD_UPDATED,RECORD_ARCHIVED,RECORD_RESTORED,STAGE_CHANGED,LEAD_CONVERTED", "Record changes"],
  ["EVENT", "External events"],
];
const EDITABLE = ["CALL", "MEETING", "EMAIL", "MESSAGE"];
const SOURCES: Record<string, string> = { APP: "Squid-CRM", API: "API", SYSTEM: "System", PYOUTREACH: "PyOutreach", VOXORA: "Voxora-Studio", AUTOMATION: "Automation", FORM: "Web form" };
const CHANNELS: Record<string, string> = { whatsapp: "WhatsApp", push: "Push", sms: "SMS" };
const sourceName = (source: string) => SOURCES[source] ?? (source.startsWith("CHANNEL:") ? "Phone or messaging provider" : source);

function plain(value: unknown): string {
  if (value === null || value === undefined || value === "") return "empty";
  if (typeof value === "object") {
    const parts = Object.values(value as Record<string, unknown>).filter((v) => v !== null && v !== "" && typeof v !== "object");
    return parts.length ? parts.join(", ") : "empty";
  }
  return String(value);
}

function Changes({ changes }: { changes: Record<string, { from?: unknown; to?: unknown }> }) {
  return (
    <ul className="change-list">
      {Object.entries(changes).map(([key, change]) => {
        const money = (v: unknown) => v && typeof v === "object" && "amountMicros" in v
          ? ((v as { amountMicros: number | null }).amountMicros === null ? "empty" : `${(v as { amountMicros: number }).amountMicros / 1e6} ${(v as { currencyCode?: string }).currencyCode ?? ""}`)
          : plain(v);
        const id = /_id$/.test(key);
        return (
          <li key={key}>
            <strong>{humanize(key.replace(/_id$/, "").replace(/^custom_/, ""))}</strong>{" "}
            {"to" in change && !id ? <><span className="muted">{money(change.from)}</span> → {money(change.to)}</> : <span className="muted">changed</span>}
          </li>
        );
      })}
    </ul>
  );
}

export function TimelineEntry({ item, subject, onChanged }: { item: TimelineItem; subject?: RecordRef; onChanged?: () => void }) {
  const { config, attempt } = useCrm();
  const [open, setOpen] = useState(false);
  const [editing, setEditing] = useState(false);
  const kind = KINDS[item.kind] ?? { icon: "pulse" as IconName, label: humanize(item.kind.toLowerCase()) };
  const p = item.properties ?? {};
  const others = item.targets.filter((t) => t.title && t.id !== subject?.id);
  const long = (item.body?.length ?? 0) > 280;
  const own = item.kind === "NOTE" || item.kind === "TASK";
  const events = (p.events as { verb: string; at?: string; reason?: string }[] | undefined) ?? [];
  const outreach = item.source === "PYOUTREACH" && item.kind === "MESSAGE";
  const channel = outreach ? (CHANNELS[String(p.channel)] ?? humanize(String(p.channel ?? "message"))) : null;
  const label = channel ? `${channel} ${p.direction === "in" ? "message from them" : "message"}` : kind.label;
  return (
    <li className="timeline-item" data-kind={item.kind}>
      <span className="timeline-icon"><Icon name={kind.icon} size={15} /></span>
      <div className="timeline-main">
        <div className="timeline-head">
          <span>
            <strong>{own ? <Link className="text-link" href={recordHref(item.kind.toLowerCase(), item.id)}>{item.title || kind.label}</Link> : item.title || label}</strong>
            {item.title ? <span className="muted"> · {label}</span> : null}
            {outreach && p.author ? <span className="muted"> · by {String(p.author)}</span> : null}
            {item.kind === "STAGE_CHANGED" ? <> {plain(p.from)} → <strong>{plain(p.to)}</strong></> : null}
          </span>
          <time dateTime={item.occurredAt} title={formatWhen(item.occurredAt)}>{relativeTime(item.occurredAt)}</time>
        </div>
        {item.kind === "TASK" ? (
          <div className="inline-actions small">
            <Badge tone={p.status === "DONE" ? "success" : "accent"}>{humanize(String(p.status ?? "TODO").toLowerCase())}</Badge>
            {p.dueAt ? <span className="muted">Due {formatWhen(p.dueAt)}</span> : null}
          </div>
        ) : null}
        {item.source.startsWith("CHANNEL:") || item.source === "VOXORA" ? (
          <div className="inline-actions small">
            {p.status ? <Badge>{humanize(String(p.status))}</Badge> : null}
            {p.durationSeconds ? <span className="muted">{formatDuration(Number(p.durationSeconds))}</span> : null}
            <span className="muted">{[p.from, p.to].filter(Boolean).map(String).join(" → ")}</span>
            {/^https:\/\//i.test(String(p.recordingUrl ?? "")) ? <a className="text-link" href={String(p.recordingUrl)} target="_blank" rel="noreferrer noopener">Recording</a> : null}
          </div>
        ) : null}
        {p.changes ? <Changes changes={p.changes as Record<string, { from?: unknown; to?: unknown }>} /> : null}
        {events.length ? (
          <div className="inline-actions small" aria-label="Delivery">
            {events.map((e, i) => <Badge key={i} title={e.reason} tone={["bounced", "failed", "complained", "unsubscribed"].includes(e.verb) ? "danger" : ["opened", "clicked", "replied", "received"].includes(e.verb) ? "success" : undefined}>{humanize(e.verb)}</Badge>)}
          </div>
        ) : null}
        {item.body ? <p className="timeline-body">{long && !open ? `${item.body.slice(0, 280)}…` : item.body}</p> : null}
        {long ? <button type="button" className="text-link small" onClick={() => setOpen(!open)}>{open ? "Show less" : "Show more"}</button> : null}
        <div className="timeline-foot">
          <span>{item.actor?.name || (item.actor?.type === "USER" ? "Former member" : "System")} · {sourceName(item.source)} · {formatWhen(item.occurredAt)}{item.endsAt ? `–${new Date(item.endsAt).toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" })}` : ""}</span>
          {others.length ? <span>{others.map((t) => <Link key={t.id} className="relation-pill" href={recordHref(t.object, t.id)}>{t.title}</Link>)}</span> : null}
          {onChanged && EDITABLE.includes(item.kind) && item.source === "APP" ? (
            <span className="inline-actions">
              {config.can.update ? <button type="button" className="text-link" onClick={() => setEditing(true)}>Edit</button> : null}
              {config.can.archive ? <button type="button" className="text-link" onClick={() => void attempt(() => crm.deleteActivity(item.id), `${kind.label} removed.`).then((done) => done && onChanged())}>Remove</button> : null}
            </span>
          ) : null}
        </div>
        {editing ? <Modal open title={`Edit ${kind.label.toLowerCase()}`} onClose={() => setEditing(false)}>
          <ActivityForm kind={item.kind} item={item} targets={[]} onDone={() => { setEditing(false); onChanged?.(); }} onCancel={() => setEditing(false)} />
        </Modal> : null}
      </div>
    </li>
  );
}

/** Log a call, meeting or email, or write a note or task. */
export function ActivityForm({ kind, targets, item, onDone, onCancel, at }: {
  kind: string; targets: RecordRef[]; item?: TimelineItem; onDone: () => void; onCancel?: () => void; at?: string;
}) {
  const { config } = useCrm();
  const members = useMemberOptions();
  const [title, setTitle] = useState(item?.title ?? "");
  const [body, setBody] = useState(item?.body ?? "");
  const [when, setWhen] = useState(localInput(item?.occurredAt ?? at ?? new Date().toISOString()));
  const [end, setEnd] = useState(localInput(item?.endsAt));
  const [due, setDue] = useState("");
  const [assignee, setAssignee] = useState(config.memberId ?? "");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const record = kind === "NOTE" || kind === "TASK";
  const iso = (value: string) => (value ? new Date(value).toISOString() : null);

  async function submit(event: FormEvent) {
    event.preventDefault();
    setBusy(true);
    setError(null);
    try {
      if (record) {
        const values: JsonObject = { title: title.trim() || body.trim().split("\n")[0].slice(0, 80), ...(body.trim() ? { body } : {}) };
        if (kind === "TASK") Object.assign(values, { ...(due ? { dueAt: iso(due) } : {}), ...(assignee ? { assigneeId: assignee } : {}) });
        await createLinked(kind === "NOTE" ? "note" : "task", values, targets[0]);
      } else if (item) {
        await crm.updateActivity(item.id, { title, body, occurredAt: iso(when), ...(end ? { endsAt: iso(end) } : {}) });
      } else {
        await crm.createActivity({
          kind, title: title.trim() || null, body: body.trim() || null, occurredAt: iso(when), ...(end ? { endsAt: iso(end) } : {}),
          targets: targets.map((t) => ({ object: t.object, id: t.id })),
        });
      }
      setTitle("");
      setBody("");
      setDue("");
      setEnd("");
      onDone();
    } catch (cause) {
      setError(formatApiError(cause));
    } finally {
      setBusy(false);
    }
  }
  return (
    <form className="composer-form" onSubmit={(e) => void submit(e)}>
      {error ? <Alert tone="error">{error}</Alert> : null}
      <input className="input" aria-label={kind === "EMAIL" ? "Subject" : "Title"} placeholder={kind === "TASK" ? "What needs doing?" : kind === "EMAIL" ? "Subject" : "Title"} value={title} onChange={(e) => setTitle(e.target.value)} />
      <textarea className="textarea short" aria-label="Details" placeholder={kind === "NOTE" ? "Write a note…" : "Details"} value={body} onChange={(e) => setBody(e.target.value)} />
      <div className="composer-row">
        {kind === "TASK" ? (
          <>
            <label className="compact-field">Due <input type="datetime-local" className="input" value={due} onChange={(e) => setDue(e.target.value)} /></label>
            <label className="compact-field">For <select className="select" value={assignee} onChange={(e) => setAssignee(e.target.value)}><option value="">Nobody</option>{members.map((m) => <option key={m.value} value={m.value}>{m.label}</option>)}</select></label>
          </>
        ) : !record ? (
          <>
            <label className="compact-field">When <input type="datetime-local" required className="input" value={when} onChange={(e) => setWhen(e.target.value)} /></label>
            {kind !== "EMAIL" ? <label className="compact-field">Until <input type="datetime-local" className="input" value={end} onChange={(e) => setEnd(e.target.value)} /></label> : null}
          </>
        ) : null}
        <span className="spacer" />
        {onCancel ? <Button type="button" size="sm" onClick={onCancel}>Cancel</Button> : null}
        <Button type="submit" size="sm" variant="primary" disabled={busy || (!title.trim() && !body.trim())}>
          {busy ? <Spinner /> : null} {item ? "Save" : kind === "NOTE" ? "Save note" : kind === "TASK" ? "Create task" : `Log ${KINDS[kind].label.toLowerCase()}`}
        </Button>
      </div>
      {kind === "EMAIL" && !item ? <p className="muted small">This records an email you already sent. Squid-CRM does not send mail.</p> : null}
    </form>
  );
}

export function Composer({ target, onDone }: { target: RecordRef; onDone: () => void }) {
  const [kind, setKind] = useState("NOTE");
  return (
    <div className="card composer">
      <div className="tabs" role="tablist" aria-label="Add to the timeline">
        {["NOTE", "CALL", "MEETING", "EMAIL", "TASK"].map((k) => (
          <button key={k} type="button" role="tab" aria-selected={kind === k} className={`tab${kind === k ? " active" : ""}`} onClick={() => setKind(k)}>
            <Icon name={KINDS[k].icon} size={14} /> {KINDS[k].label}
          </button>
        ))}
      </div>
      <ActivityForm key={kind} kind={kind} targets={[target]} onDone={onDone} />
    </div>
  );
}

/** Timeline of one record, or of the whole workspace without `target`. */
export function Timeline({ target, version = 0, kinds: fixed, onChanged }: { target?: RecordRef; version?: number; kinds?: string; onChanged?: () => void }) {
  const [kinds, setKinds] = useState("");
  const [extra, setExtra] = useState<{ key: string; items: TimelineItem[]; cursor: string | null } | null>(null);
  const [more, setMore] = useState(false);
  const { attempt } = useCrm();
  const path = target ? `/rest/crm/records/${target.object}/${target.id}/timeline` : "/rest/crm/activities";
  const wanted = fixed ?? kinds;
  const { data, error, loading, reload } = useAsyncData(() => crm.timeline(path, { kinds: wanted || undefined, limit: 30 }), [path, wanted, version]);
  // Older pages belong to the list they were loaded for.
  const key = `${path}|${wanted}|${data?.items[0]?.id}|${version}`;
  const older = extra?.key === key ? extra : null;
  const items = [...(data?.items ?? []), ...(older?.items ?? [])];
  const cursor = older ? older.cursor : data?.nextCursor;
  const refresh = () => { setExtra(null); reload(); onChanged?.(); };
  return (
    <section aria-label="Timeline" className="card">
      {fixed === undefined ? (
        <div className="card-header">
          <h2>Timeline</h2>
          <select className="select narrow" aria-label="Show" value={kinds} onChange={(e) => setKinds(e.target.value)}>
            {FILTERS.map(([value, label]) => <option key={value} value={value}>{label}</option>)}
          </select>
        </div>
      ) : null}
      {error ? <div className="card-body"><Alert tone="error">{error}</Alert></div> : null}
      {!data && loading ? <LoadingBlock label="Loading timeline…" /> : null}
      {data && !items.length ? <EmptyState icon="pulse" title="Nothing here yet" description={target ? "Notes, calls, emails, tasks and changes to this record will appear here." : "Activity across the workspace will appear here."} /> : null}
      <ol className="timeline">{items.map((item) => <TimelineEntry key={item.id + item.kind} item={item} subject={target} onChanged={refresh} />)}</ol>
      {cursor ? (
        <div className="card-body">
          <Button size="sm" disabled={more} onClick={() => {
            setMore(true);
            void attempt(() => crm.timeline(path, { kinds: wanted || undefined, limit: 30, cursor }))
              .then((page) => page && setExtra({ key, items: [...(older?.items ?? []), ...page.items], cursor: page.nextCursor }))
              .finally(() => setMore(false));
          }}>{more ? <Spinner /> : null} Show older</Button>
        </div>
      ) : null}
    </section>
  );
}

export { KINDS };
