"use client";

import { useState } from "react";
import Link from "next/link";
import { api } from "@/lib/api";
import { formatWhen, listHref, objectInfo, recordHref, type Filter } from "@/lib/crm";
import { useAsyncData } from "@/hooks/useAsyncData";
import { useCrm } from "@/hooks/useCrm";
import { Alert, Badge, Button, EmptyState, LoadingBlock, Modal, PageHeader } from "@/components/ui";

interface Check { key: string; object: string; label: string; count: number; filter: Filter }
interface Twin { id: string; title: string; detail: string | null; createdAt: string; updatedAt: string }
interface Pair { reason: string; records: [Twin, Twin] }

export default function DataQualityPage() {
  const { data, error, reload } = useAsyncData(() => api.get<{ checks: Check[] }>("/rest/crm/data-quality"), []);
  const open = data?.checks.filter((c) => c.count) ?? [];
  return (
    <>
      <PageHeader title="Data quality" description="Gaps and duplicates that make lists, reports and outreach less reliable." />
      <div className="stack">
        <section className="card" aria-label="Checks">
          <div className="card-header"><h2>Checks</h2>{data ? <span className="muted small">{data.checks.length - open.length} of {data.checks.length} clear</span> : null}</div>
          {error ? <Alert tone="error">{error}</Alert> : !data ? <LoadingBlock /> : (
            <ul className="task-list">{[...data.checks].sort((a, b) => b.count - a.count).map((c) => (
              <li key={c.key}><Badge tone={c.count ? "warning" : "success"}>{c.count.toLocaleString()}</Badge><span>{c.label}</span><span className="spacer" />{c.count ? <Link className="text-link" href={listHref(c.object, c.filter)}>Review</Link> : <span className="muted small">Clear</span>}</li>
            ))}</ul>
          )}
        </section>
        <Duplicates object="person" onChanged={reload} />
        <Duplicates object="company" onChanged={reload} />
      </div>
    </>
  );
}

function Duplicates({ object, onChanged }: { object: "person" | "company"; onChanged: () => void }) {
  const { config, attempt } = useCrm();
  const { data, error, reload } = useAsyncData(() => api.get<{ pairs: Pair[] }>(`/rest/crm/duplicates/${object}`), [object]);
  const [merging, setMerging] = useState<Pair | null>(null);
  const [keep, setKeep] = useState("");
  const name = objectInfo(object)?.labelPlural.toLowerCase();
  const done = () => { setMerging(null); reload(); onChanged(); };
  return (
    <section className="card" aria-label={`Possible duplicate ${name}`}>
      <div className="card-header"><h2>Possible duplicate {name}</h2>{data ? <span className="badge">{data.pairs.length}{data.pairs.length === 100 ? "+" : ""}</span> : null}</div>
      {error ? <Alert tone="error">{error}</Alert> : !data ? <LoadingBlock /> : !data.pairs.length ? <EmptyState icon="check" title={`No duplicate ${name} found`} /> : (
        <ul className="task-list">{data.pairs.map((pair) => (
          <li key={pair.records.map((r) => r.id).join()}>
            <Badge tone="warning">{pair.reason}</Badge>
            <div className="twins">{pair.records.map((r) => <div key={r.id}><Link className="cell-title" href={recordHref(object, r.id)}>{r.title}</Link><div className="muted small">{r.detail ?? "—"} · created {formatWhen(r.createdAt, false)}</div></div>)}</div>
            <span className="spacer" />
            {config.can.update ? <Button size="sm" variant="ghost" onClick={() => void attempt(() => api.post(`/rest/crm/duplicates/${object}/dismiss`, { ids: pair.records.map((r) => r.id) }), "Marked as different.").then((ok) => ok && reload())}>Not a duplicate</Button> : null}
            {config.can.update && config.can.archive ? <Button size="sm" onClick={() => { setKeep(pair.records[0].id); setMerging(pair); }}>Merge</Button> : null}
          </li>
        ))}</ul>
      )}
      {merging ? (
        <Modal open onClose={() => setMerging(null)} title={`Merge ${name}`} description="The record you keep wins; what it lacks is filled in from the other, whose deals, tasks, notes and history move over. The other is archived."
          footer={<><Button onClick={() => setMerging(null)}>Cancel</Button><Button variant="primary" onClick={() => void attempt(() => api.post(`/rest/crm/duplicates/${object}/merge`, { keep, merge: merging.records.filter((r) => r.id !== keep).map((r) => r.id) }), "Merged.").then((ok) => ok && done())}>Merge</Button></>}>
          <fieldset className="choices"><legend>Keep</legend>{merging.records.map((r) => <label key={r.id}><input type="radio" name="keep" checked={keep === r.id} onChange={() => setKeep(r.id)} /> {r.title} <span className="muted small">{r.detail} · updated {formatWhen(r.updatedAt)}</span></label>)}</fieldset>
        </Modal>
      ) : null}
    </section>
  );
}
