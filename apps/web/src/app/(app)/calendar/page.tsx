"use client";

import { useState } from "react";
import Link from "next/link";
import { crm, formatWhen, recordHref, type RecordRef } from "@/lib/crm";
import { useAsyncData } from "@/hooks/useAsyncData";
import { useCrm } from "@/hooks/useCrm";
import { RecordPicker } from "@/components/fields";
import { ActivityForm } from "@/components/timeline";
import { Alert, Button, IconButton, Modal, PageHeader } from "@/components/ui";
import { Icon } from "@/components/icons";

interface Entry {
  id: string;
  kind: "meeting" | "task" | "close";
  title: string;
  at: Date;
  href: string;
  time: string;
}

const KINDS = { meeting: "Meetings and calls", task: "Tasks due", close: "Expected close dates" };
const key = (d: Date) => `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;

/** A day stored without a time belongs to that day in every time zone. */
function day(value: string): Date {
  const date = new Date(value);
  return /T00:00:00(\.0+)?(Z|\+00(:00)?)$/.test(value) || value.length === 10 ? new Date(date.getUTCFullYear(), date.getUTCMonth(), date.getUTCDate()) : date;
}

export default function CalendarPage() {
  const { config, version, changed } = useCrm();
  const [month, setMonth] = useState(() => new Date(new Date().getFullYear(), new Date().getMonth(), 1));
  const [shown, setShown] = useState<Entry["kind"][]>(["meeting", "task", "close"]);
  const [mine, setMine] = useState(false);
  const [planning, setPlanning] = useState<Date | null>(null);
  // Weeks start on Monday.
  const first = new Date(month.getFullYear(), month.getMonth(), 1 - ((month.getDay() + 6) % 7));
  const days = Array.from({ length: 42 }, (_, i) => new Date(first.getFullYear(), first.getMonth(), first.getDate() + i));
  const end = new Date(first.getFullYear(), first.getMonth(), first.getDate() + 42);
  const { data, error, loading } = useAsyncData(async () => {
    const range = (field: string) => [{ field, operator: "after", value: new Date(first.getTime() - 86_400_000).toISOString() }, { field, operator: "before", value: new Date(end.getTime() + 86_400_000).toISOString() }];
    const [meetings, tasks, deals] = await Promise.all([
      crm.timeline("/rest/crm/activities", { kinds: "MEETING,CALL", from: first.toISOString(), to: end.toISOString(), ascending: true, limit: 200 }),
      crm.query("task", { filter: { op: "and", conditions: [...range("dueAt"), { field: "status", operator: "notIn", value: ["DONE"] }, ...(mine ? [{ field: "assigneeId", operator: "eq", value: "me" }] : [])] }, columns: ["dueAt"], sort: [{ field: "dueAt" }], limit: 200 }),
      crm.query("opportunity", { filter: { op: "and", conditions: [...range("closeDate"), { field: "stageKind", operator: "in", value: ["OPEN"] }, ...(mine ? [{ field: "ownerId", operator: "eq", value: "me" }] : [])] }, columns: ["closeDate"], sort: [{ field: "closeDate" }], limit: 200 }),
    ]);
    const time = (value: string) => (day(value).getTime() === new Date(value).getTime() ? new Date(value).toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" }) : "");
    const entries: Entry[] = [
      ...meetings.items.map((m): Entry => ({ id: m.id, kind: "meeting", title: m.title ?? (m.kind === "CALL" ? "Call" : "Meeting"), at: new Date(m.occurredAt), time: time(m.occurredAt), href: m.targets[0] ? recordHref(m.targets[0].object, m.targets[0].id) : "/activities" })),
      ...tasks.records.map((t): Entry => ({ id: t.id, kind: "task", title: t.title, at: day(String(t.dueAt)), time: time(String(t.dueAt)), href: recordHref("task", t.id) })),
      ...deals.records.map((d): Entry => ({ id: d.id, kind: "close", title: d.title, at: day(String(d.closeDate)), time: "", href: recordHref("opportunity", d.id) })),
    ];
    return { entries: entries.sort((a, b) => a.at.getTime() - b.at.getTime()), cut: Boolean(meetings.nextCursor) || tasks.total > 200 || deals.total > 200 };
  }, [month.getTime(), mine, version]);
  const entries = data?.entries.filter((e) => shown.includes(e.kind)) ?? [];
  const step = (by: number) => setMonth(new Date(month.getFullYear(), month.getMonth() + by, 1));
  const today = key(new Date());
  const on = (d: Date) => entries.filter((e) => key(e.at) === key(d));
  const entry = (e: Entry) => <Link key={e.kind + e.id} className={`cal-entry ${e.kind}`} href={e.href} title={`${e.title}${e.time ? `, ${e.time}` : ""}`}>{e.time ? <span>{e.time}</span> : null} {e.title}</Link>;
  return (
    <>
      <PageHeader title="Calendar" description="Meetings, calls, task deadlines and expected close dates recorded in Squid-CRM."
        actions={config.can.update ? <Button size="sm" variant="primary" onClick={() => setPlanning(new Date())}><Icon name="plus" size={15} /> Plan a meeting</Button> : undefined} />
      <div className="card">
        <div className="list-toolbar">
          <IconButton icon="chevron-left" label="Previous month" onClick={() => step(-1)} />
          <h2 aria-live="polite">{month.toLocaleDateString(undefined, { month: "long", year: "numeric" })}</h2>
          <IconButton icon="chevron-right" label="Next month" onClick={() => step(1)} />
          <Button size="sm" onClick={() => setMonth(new Date(new Date().getFullYear(), new Date().getMonth(), 1))}>Today</Button>
          <span className="spacer" />
          {(Object.keys(KINDS) as Entry["kind"][]).map((k) => <button key={k} type="button" aria-pressed={shown.includes(k)} className={`chip cal-key ${k}${shown.includes(k) ? " active" : ""}`} onClick={() => setShown(shown.includes(k) ? shown.filter((s) => s !== k) : [...shown, k])}>{KINDS[k]}</button>)}
          <label className="check-label"><input type="checkbox" checked={mine} onChange={(e) => setMine(e.target.checked)} /> My tasks and deals only</label>
        </div>
        {error ? <div className="list-panel"><Alert tone="error">{error}</Alert></div> : null}
        {data?.cut ? <div className="list-panel"><Alert tone="warning">This month has more entries than fit here; only the first 200 of each kind are shown.</Alert></div> : null}
        <div className="calendar" aria-busy={loading}>
          {days.slice(0, 7).map((d) => <div key={d.getDay()} className="cal-head">{d.toLocaleDateString(undefined, { weekday: "short" })}</div>)}
          {days.map((d) => (
            <div key={key(d)} className={`cal-day${d.getMonth() !== month.getMonth() ? " other" : ""}${key(d) === today ? " today" : ""}${on(d).length ? "" : " empty"}`}>
              <button type="button" className="cal-date" disabled={!config.can.update} aria-label={`Plan a meeting on ${d.toLocaleDateString()}`} onClick={() => setPlanning(new Date(d.getFullYear(), d.getMonth(), d.getDate(), 9))}><span className="cal-weekday">{d.toLocaleDateString(undefined, { weekday: "short" })} </span>{d.getDate()}</button>
              {on(d).slice(0, 4).map(entry)}
              {on(d).length > 4 ? <details><summary className="small">{on(d).length - 4} more</summary>{on(d).slice(4).map(entry)}</details> : null}
            </div>
          ))}
        </div>
      </div>
      {planning ? <Plan at={planning} onClose={() => setPlanning(null)} onDone={() => { setPlanning(null); changed(); }} /> : null}
    </>
  );
}

function Plan({ at, onClose, onDone }: { at: Date; onClose: () => void; onDone: () => void }) {
  const [target, setTarget] = useState<RecordRef>({ object: "person", id: "" });
  return (
    <Modal open wide onClose={onClose} title="Plan a meeting" description={`${formatWhen(at.toISOString())}. Invitations are not sent.`}>
      <div className="stack">
        <div className="form-grid">
          <div className="field"><label className="label" htmlFor="meeting-type">With</label><select id="meeting-type" className="select" value={target.object} onChange={(e) => setTarget({ object: e.target.value, id: "" })}><option value="person">Person</option><option value="company">Company</option><option value="opportunity">Opportunity</option></select></div>
          <div className="field"><label className="label" htmlFor="meeting-record">Record</label><RecordPicker key={target.object} id="meeting-record" object={target.object} value={target.id} onChange={(id) => setTarget({ ...target, id })} /></div>
        </div>
        {target.id ? <ActivityForm kind="MEETING" targets={[target]} at={at.toISOString()} onDone={onDone} onCancel={onClose} /> : <p className="muted small">Choose who or what the meeting is about.</p>}
      </div>
    </Modal>
  );
}
