"use client";

import { useEffect, useState } from "react";
import Link from "next/link";
import { useRouter } from "next/navigation";
import {
  crm, displayValue, formatDuration, formatMoney, formatWhen, missingFields, recordHref, relativeTime,
  type CrmRecord, type Money, type Pipeline, type Stage,
} from "@/lib/crm";
import { useAsyncData } from "@/hooks/useAsyncData";
import { useCrm, useFields } from "@/hooks/useCrm";
import { AssistPanel } from "./assist";
import { ConvertDialog } from "./convert-dialog";
import { FieldInput } from "./fields";
import { FormConsents, LeadScore, ResponseDeadline } from "./lead-panels";
import { Associations, Properties, RecordTasks } from "./record-panels";
import { StageDialog } from "./stage-dialog";
import { Composer, Timeline } from "./timeline";
import { Alert, Avatar, Badge, Button, ConfirmDialog, EmptyState, IconButton, LoadingBlock } from "./ui";
import { Icon } from "./icons";
import type { JsonValue } from "@/lib/types";

/** Figures worth seeing first, per object. */
const HIGHLIGHTS: Record<string, string[]> = {
  lead: ["status", "score", "leadSource", "ownerId", "lastActivityAt"],
  person: ["lifecycleStage", "companyId", "emailsSent", "emailsOpened", "lastActivityAt"],
  company: ["accountOwnerId", "peopleCount", "openDealCount", "annualRevenue", "lastActivityAt"],
  opportunity: ["amount", "probability", "closeDate", "ownerId", "stageEnteredAt"],
  task: ["status", "priority", "dueAt", "assigneeId"],
};

export function RecordWorkspace({ object, id, listHref, listLabel }: { object: string; id: string; listHref: string; listLabel: string }) {
  const router = useRouter();
  const { config, favorites, toggleFavorite, visited, forget, attempt, changed } = useCrm();
  const state = useAsyncData(() => crm.record(object, id), [object, id]);
  const { data: fields } = useFields(object);
  const [version, setVersion] = useState(0);
  const [confirm, setConfirm] = useState<"archive" | "delete" | null>(null);
  const [converting, setConverting] = useState(false);
  const [busy, setBusy] = useState(false);
  const [side, setSide] = useState<"details" | "timeline" | "related">("timeline");
  const record = state.data;
  const href = recordHref(object, id);
  const title = record?.title;
  useEffect(() => {
    if (title) visited({ href, label: title });
    // `visited` changes with every visit it records.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [href, title]);

  if (state.loading && !record) return <LoadingBlock label="Loading record…" />;
  if (!record || !fields) {
    return state.error ? (
      <EmptyState icon="search" title="Record not found" description={state.error} action={<Link className="btn btn-primary" href={listHref}>Back to {listLabel.toLowerCase()}</Link>} />
    ) : <LoadingBlock />;
  }
  const refresh = () => { state.reload(); setVersion((v) => v + 1); };
  const saved = (next: CrmRecord) => { state.setData(next); setVersion((v) => v + 1); };
  const converted = object === "lead" && record.fields.status === "CONVERTED";
  const archived = Boolean(record.archivedAt);
  const locked = !config.can.update || archived || converted;
  const ref = { object, id, title: record.title };
  const starred = favorites.some((f) => f.href === href);
  const highlights = (HIGHLIGHTS[object] ?? []).map((key) => fields.find((f) => f.key === key)).filter((f) => f !== undefined);
  const body = fields.find((f) => f.key === "body" && f.editable);
  const act = async (action: () => Promise<unknown>, done: string, then: () => void) => {
    setBusy(true);
    const ok = await attempt(async () => { await action(); return true; }, done);
    setBusy(false);
    setConfirm(null);
    if (ok) { changed(); then(); }
  };

  return (
    <div className="record-page">
      <div className="record-header">
        <Link className="btn btn-ghost btn-sm" href={listHref}><Icon name="chevron-left" size={15} /> {listLabel}</Link>
        <div className="record-title">
          <Avatar name={record.title} size="lg" />
          <div>
            <h1>{record.title}</h1>
            <p className="muted small">Created {relativeTime(String(record.fields.createdAt))}{record.fields.createdBy ? ` by ${String(record.fields.createdBy)}` : ""} · updated {relativeTime(String(record.fields.updatedAt))}</p>
          </div>
        </div>
        <div className="header-actions">
          <IconButton icon="star" label={starred ? "Remove from favourites" : "Add to favourites"} aria-pressed={starred} className={starred ? "starred" : undefined} onClick={() => toggleFavorite({ href, label: record.title })} />
          {object === "lead" && !locked ? <Button size="sm" variant="primary" onClick={() => setConverting(true)}><Icon name="spark" size={15} /> Convert lead</Button> : null}
          {!locked && object !== "lead" ? <Link className="btn btn-secondary btn-sm" href={`${href}/edit`}><Icon name="edit" size={15} /> Full form</Link> : null}
          {archived ? (
            config.can.update ? <Button size="sm" disabled={busy} onClick={() => void act(() => crm.restore(object, id), "Restored.", refresh)}><Icon name="refresh" size={15} /> Restore</Button> : null
          ) : config.can.archive ? <Button size="sm" onClick={() => setConfirm("archive")}>Archive</Button> : null}
          {archived && config.can.destroy ? <Button size="sm" variant="danger-soft" onClick={() => setConfirm("delete")}><Icon name="trash" size={15} /> Delete permanently</Button> : null}
        </div>
      </div>

      {archived ? <Alert tone="warning">This record was archived {formatWhen(record.archivedAt)}. Restore it to change it.</Alert> : null}
      {converted ? (
        <Alert tone="success">Converted {formatWhen(record.fields.convertedAt)}. The lead is kept as it was; work continues on{" "}
          {([["person", "convertedPersonId"], ["company", "convertedCompanyId"], ["opportunity", "convertedOpportunityId"]] as const).filter(([, key]) => record.fields[key]).map(([o, key], i) => (
            <span key={o}>{i ? ", " : ""}<Link className="text-link" href={recordHref(o, String(record.fields[key]))}>{record.labels[o]?.[String(record.fields[key])] ?? o}</Link></span>
          ))}.
        </Alert>
      ) : null}
      {object === "lead" && !archived ? <ResponseDeadline record={record} /> : null}
      {object === "opportunity" ? <StageBar record={record} locked={locked} version={version} onMoved={refresh} /> : null}

      {highlights.length ? (
        <dl className="highlights">
          {highlights.map((field) => (
            <div key={field.key}><dt>{field.label}</dt><dd>{field.key === "lastActivityAt" || field.key === "stageEnteredAt" ? relativeTime(record.fields[field.key] as string | null)
              : field.kind === "money" ? formatMoney(record.fields[field.key] as Money) : field.key === "probability" && record.fields[field.key] != null ? `${record.fields[field.key]}%`
              : displayValue(field, record.fields[field.key], record.labels) || "—"}</dd></div>
          ))}
          {record.fields.unsubscribed === true ? <div><dt>Email</dt><dd><Badge tone="danger">Unsubscribed</Badge></dd></div> : null}
        </dl>
      ) : null}

      <div className="tabs record-tabs" role="tablist" aria-label="Sections">
        {(["details", "timeline", "related"] as const).map((s) => <button key={s} type="button" role="tab" aria-selected={side === s} className={`tab${side === s ? " active" : ""}`} onClick={() => setSide(s)}>{s[0].toUpperCase() + s.slice(1)}</button>)}
      </div>
      <div className="record-grid" data-show={side}>
        <aside className="card card-body" data-part="details" aria-label="Properties">
          <h2>Properties</h2>
          <Properties record={record} fields={fields} readOnly={locked} onSaved={saved} />
        </aside>
        <div className="stack" data-part="timeline">
          {body ? <BodyEditor key={String(record.fields.updatedAt)} record={record} locked={locked} onSaved={saved} /> : null}
          {!body && config.can.update && !archived ? <Composer target={ref} onDone={refresh} /> : null}
          <Timeline target={ref} version={version} onChanged={refresh} />
        </div>
        <aside className="card card-body stack" data-part="related" aria-label="Related records">
          <AssistPanel key={id} target={ref} />
          {object === "lead" ? <LeadScore id={id} score={record.fields.score} version={version} /> : null}
          {["lead", "person"].includes(object) ? <FormConsents record={ref} version={version} /> : null}
          {!["task", "note"].includes(object) ? <RecordTasks record={ref} version={version} onChanged={refresh} /> : null}
          <Associations record={ref} version={version} onChanged={refresh} />
        </aside>
      </div>

      <ConfirmDialog open={confirm === "archive"} danger={false} title={`Archive ${record.title}?`} confirmLabel="Archive" busy={busy}
        description="It leaves lists, boards and reports. You can restore it from the archived records."
        onClose={() => setConfirm(null)} onConfirm={() => void act(() => crm.archive(object, id), "Archived.", () => { forget(href); router.push(listHref); })} />
      <ConfirmDialog open={confirm === "delete"} title={`Delete ${record.title} permanently?`} confirmLabel="Delete permanently" busy={busy}
        description="The record and its timeline are removed." onClose={() => setConfirm(null)}
        onConfirm={() => void act(() => crm.destroy(object, id), "Deleted.", () => { forget(href); router.push(listHref); })} />
      {converting ? <ConvertDialog record={record} onClose={() => setConverting(false)} onDone={() => { setConverting(false); refresh(); changed(); }} /> : null}
    </div>
  );
}

/** The text of a note or task. */
function BodyEditor({ record, locked, onSaved }: { record: CrmRecord; locked: boolean; onSaved: (record: CrmRecord) => void }) {
  const { attempt } = useCrm();
  const { data: fields } = useFields(record.object);
  const [value, setValue] = useState<JsonValue>((record.fields.body ?? "") as JsonValue);
  const field = fields?.find((f) => f.key === "body");
  if (!field) return null;
  const same = (value ?? "") === (record.fields.body ?? "");
  return (
    <form className="card card-body stack" onSubmit={(e) => {
      e.preventDefault();
      void attempt(() => crm.update(record.object, record.id, { body: value }), "Saved.").then((next) => next && onSaved({ ...next, object: record.object }));
    }}>
      <label className="label" htmlFor="record-body">{field.label}</label>
      {locked ? <p className="timeline-body">{String(record.fields.body ?? "") || "—"}</p> : <FieldInput id="record-body" field={field} value={value} onChange={setValue} />}
      {locked || same ? null : <div className="inline-actions"><Button size="sm" variant="primary" type="submit">Save</Button><Button size="sm" type="button" onClick={() => setValue((record.fields.body ?? "") as JsonValue)}>Discard</Button></div>}
    </form>
  );
}

function StageBar({ record, locked, version, onMoved }: { record: CrmRecord; locked: boolean; version: number; onMoved: () => void }) {
  const { attempt, notify } = useCrm();
  const { data: pipelines } = useAsyncData<Pipeline[]>(() => crm.pipelines(), []);
  const [history, setHistory] = useState(false);
  const [blocked, setBlocked] = useState<{ stage: Stage; fields: string[] } | null>(null);
  const pipeline = pipelines?.find((p) => p.id === record.fields.pipelineId);
  if (!pipeline) return null;
  const current = pipeline.stages.findIndex((s) => s.id === record.fields.stageId);
  async function move(stage: Stage) {
    try {
      await crm.move(record.id, { stageId: stage.id });
      notify(`Moved to ${stage.name}.`);
      onMoved();
    } catch (cause) {
      const missing = missingFields(cause);
      if (missing) setBlocked({ stage, fields: missing.map((m) => m.key) });
      else void attempt(() => Promise.reject(cause));
    }
  }
  return (
    <div className="card stage-card">
      <div className="stage-bar" role="group" aria-label={`Stage in ${pipeline.name}`}>
        {pipeline.stages.map((stage, i) => (
          <button key={stage.id} type="button" disabled={locked} aria-current={i === current ? "step" : undefined}
            className={`stage-step ${stage.kind.toLowerCase()}${i === current ? " current" : ""}${stage.kind === "OPEN" && pipeline.stages[current]?.kind !== "LOST" && i < current ? " past" : ""}`}
            onClick={() => i !== current && void move(stage)}>{stage.name}</button>
        ))}
      </div>
      <div className="inline-actions small">
        <select className="select narrow" aria-label="Pipeline" value={pipeline.id} disabled={locked} onChange={(e) => {
          const next = pipelines?.find((p) => p.id === e.target.value)?.stages[0];
          if (next) void move(next);
        }}>{pipelines?.map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}</select>
        <button type="button" className="text-link" aria-expanded={history} onClick={() => setHistory(!history)}>{history ? "Hide stage history" : "Stage history"}</button>
      </div>
      {history ? <StageHistory id={record.id} version={version} /> : null}
      {blocked ? <StageDialog deal={{ id: record.id, title: record.title }} stage={blocked.stage} fields={blocked.fields} onClose={() => setBlocked(null)} onDone={() => { setBlocked(null); onMoved(); }} /> : null}
    </div>
  );
}

function StageHistory({ id, version }: { id: string; version: number }) {
  const { data, error } = useAsyncData(() => crm.stageHistory(id), [id, version]);
  if (error) return <Alert tone="error">{error}</Alert>;
  if (!data) return <LoadingBlock />;
  return (
    <div className="table-wrap">
      <table className="table">
        <thead><tr><th>Stage</th><th>From</th><th>Time there</th><th>By</th><th>When</th></tr></thead>
        <tbody>{data.map((h) => <tr key={h.id}><td>{h.to}</td><td>{h.from ?? "—"}</td><td>{h.from ? formatDuration(h.secondsInPrevious) : "—"}</td><td>{h.actor?.name ?? "System"}</td><td>{formatWhen(h.changedAt)}</td></tr>)}</tbody>
      </table>
    </div>
  );
}
