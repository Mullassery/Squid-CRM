"use client";

import { useState } from "react";
import { api } from "@/lib/api";
import { crm, type Pipeline, type Stage } from "@/lib/crm";
import type { JsonObject } from "@/lib/types";
import { useAsyncData } from "@/hooks/useAsyncData";
import { useCrm } from "@/hooks/useCrm";
import { Alert, Badge, Button, ConfirmDialog, IconButton, LoadingBlock, Modal, PageHeader } from "@/components/ui";
import { Icon } from "@/components/icons";

/** Fields a stage can ask for. */
const REQUIRABLE: [string, string][] = [
  ["amount", "Amount"], ["closeDate", "Close date"], ["companyId", "Company"],
  ["pointOfContactId", "Point of contact"], ["ownerId", "Owner"], ["lostReason", "Lost reason"],
];
const KINDS = { OPEN: "Open", WON: "Won", LOST: "Lost" };

export default function PipelineSettingsPage() {
  const { config, attempt } = useCrm();
  const { data: pipelines, error, reload } = useAsyncData(() => crm.pipelines(), []);
  const [name, setName] = useState("");
  const [editing, setEditing] = useState<{ pipeline: Pipeline; stage?: Stage } | null>(null);
  const [removing, setRemoving] = useState<{ pipeline: Pipeline; stage: Stage } | null>(null);
  const [dropping, setDropping] = useState<Pipeline | null>(null);
  const [moveTo, setMoveTo] = useState("");
  const run = async (action: () => Promise<unknown>, done: string) => {
    const ok = await attempt(async () => { await action(); return true; }, done);
    if (ok) reload();
    return Boolean(ok);
  };
  if (error) return <Alert tone="error">{error}</Alert>;
  if (!pipelines) return <LoadingBlock />;
  const can = config.can.configure;
  return (
    <>
      <PageHeader title="Pipelines" description="Stages deals go through. The probability of a stage weights the forecast; required fields must be filled in before a deal may enter it." />
      {!can ? <Alert>Only members who may change the data model can edit pipelines.</Alert> : null}
      <div className="stack">
        {pipelines.map((pipeline) => (
          <section key={pipeline.id} className="card" aria-label={pipeline.name}>
            <div className="card-header">
              <h2>{pipeline.name} {pipeline.isDefault ? <Badge tone="accent">Default</Badge> : null}</h2>
              {can ? (
                <div className="inline-actions">
                  <Button size="sm" onClick={() => setEditing({ pipeline })}><Icon name="plus" size={14} /> Stage</Button>
                  {!pipeline.isDefault ? <Button size="sm" variant="ghost" onClick={() => void run(() => api.patch(`/rest/crm/pipelines/${pipeline.id}`, { isDefault: true }), "Default pipeline changed.")}>Make default</Button> : null}
                  {!pipeline.isDefault ? <Button size="sm" variant="danger-soft" onClick={() => setDropping(pipeline)}>Delete</Button> : null}
                </div>
              ) : null}
            </div>
            <div className="table-wrap"><table className="table">
              <thead><tr><th>Stage</th><th>Type</th><th>Probability</th><th>Required</th><th aria-label="Actions" /></tr></thead>
              <tbody>{pipeline.stages.map((stage, i) => (
                <tr key={stage.id}>
                  <td className="cell-title">{stage.name}</td><td>{KINDS[stage.kind]}</td><td className="numeric">{stage.probability}%</td>
                  <td>{stage.requiredFields.map((key) => REQUIRABLE.find(([k]) => k === key)?.[1] ?? key).join(", ") || <span className="faint">—</span>}</td>
                  <td>{can ? (
                    <div className="inline-actions end">
                      <Button size="sm" variant="ghost" disabled={i === 0} aria-label={`Move ${stage.name} up`} onClick={() => void run(() => api.patch(`/rest/crm/stages/${stage.id}`, { position: i - 1 }), "Stages reordered.")}>↑</Button>
                      <Button size="sm" variant="ghost" disabled={i === pipeline.stages.length - 1} aria-label={`Move ${stage.name} down`} onClick={() => void run(() => api.patch(`/rest/crm/stages/${stage.id}`, { position: i + 1 }), "Stages reordered.")}>↓</Button>
                      <IconButton icon="edit" label={`Edit ${stage.name}`} onClick={() => setEditing({ pipeline, stage })} />
                      <IconButton icon="trash" label={`Delete ${stage.name}`} disabled={pipeline.stages.length === 1} onClick={() => { setMoveTo(""); setRemoving({ pipeline, stage }); }} />
                    </div>
                  ) : null}</td>
                </tr>
              ))}</tbody>
            </table></div>
          </section>
        ))}
        {can ? (
          <form className="card card-body quick-add" onSubmit={(e) => { e.preventDefault(); void run(() => api.post("/rest/crm/pipelines", { name: name.trim() }), "Pipeline created.").then((ok) => ok && setName("")); }}>
            <input className="input" aria-label="Name of the new pipeline" placeholder="New pipeline, e.g. Renewals" value={name} onChange={(e) => setName(e.target.value)} />
            <Button type="submit" variant="primary" disabled={!name.trim()}>Create pipeline</Button>
          </form>
        ) : null}
      </div>
      {editing ? <StageForm {...editing} onClose={() => setEditing(null)} onSave={async (values) => {
        const ok = editing.stage
          ? await run(() => api.patch(`/rest/crm/stages/${editing.stage?.id}`, values), "Stage saved.")
          : await run(() => api.post(`/rest/crm/pipelines/${editing.pipeline.id}/stages`, values), "Stage added.");
        if (ok) setEditing(null);
      }} /> : null}
      {removing ? (
        <Modal open onClose={() => setRemoving(null)} title={`Delete ${removing.stage.name}?`} footer={<><Button onClick={() => setRemoving(null)}>Cancel</Button>
          <Button variant="danger" onClick={() => void run(() => api.delete(`/rest/crm/stages/${removing.stage.id}`, { moveTo }), "Stage deleted.").then((ok) => ok && setRemoving(null))}>Delete stage</Button></>}>
          <div className="field"><label className="label" htmlFor="move-to">Move its deals to</label>
            <select id="move-to" className="select" value={moveTo} onChange={(e) => setMoveTo(e.target.value)}><option value="">It has none</option>
              {removing.pipeline.stages.filter((s) => s.id !== removing.stage.id).map((s) => <option key={s.id} value={s.id}>{s.name}</option>)}</select></div>
        </Modal>
      ) : null}
      <ConfirmDialog open={Boolean(dropping)} title={`Delete ${dropping?.name ?? ""}?`} description="Only a pipeline without deals can be deleted." onClose={() => setDropping(null)}
        onConfirm={() => void run(() => api.delete(`/rest/crm/pipelines/${dropping?.id}`), "Pipeline deleted.").then(() => setDropping(null))} />
    </>
  );
}

function StageForm({ pipeline, stage, onClose, onSave }: { pipeline: Pipeline; stage?: Stage; onClose: () => void; onSave: (values: JsonObject) => Promise<void> }) {
  const [name, setName] = useState(stage?.name ?? "");
  const [kind, setKind] = useState<Stage["kind"]>(stage?.kind ?? "OPEN");
  const [probability, setProbability] = useState(String(stage?.probability ?? 50));
  const [required, setRequired] = useState<string[]>(stage?.requiredFields ?? []);
  return (
    <Modal open onClose={onClose} title={stage ? `Edit ${stage.name}` : `New stage in ${pipeline.name}`}>
      <form className="stack" onSubmit={(e) => { e.preventDefault(); void onSave({ name: name.trim(), kind, requiredFields: required, ...(kind === "OPEN" ? { probability: Number(probability) } : {}) }); }}>
        <div className="field"><label className="label" htmlFor="stage-name">Name</label><input id="stage-name" className="input" autoFocus value={name} onChange={(e) => setName(e.target.value)} /></div>
        <div className="form-grid">
          <div className="field"><label className="label" htmlFor="stage-kind">Type</label><select id="stage-kind" className="select" value={kind} onChange={(e) => setKind(e.target.value as Stage["kind"])}>{Object.entries(KINDS).map(([k, l]) => <option key={k} value={k}>{l}</option>)}</select></div>
          {kind === "OPEN" ? <div className="field"><label className="label" htmlFor="stage-probability">Probability, %</label><input id="stage-probability" type="number" min="0" max="100" required className="input" value={probability} onChange={(e) => setProbability(e.target.value)} /></div> : null}
        </div>
        <fieldset className="choices"><legend>Required to enter this stage</legend>
          {REQUIRABLE.map(([key, label]) => <label key={key}><input type="checkbox" checked={required.includes(key)} onChange={(e) => setRequired(e.target.checked ? [...required, key] : required.filter((r) => r !== key))} /> {label}</label>)}
        </fieldset>
        <div className="form-actions"><Button type="button" onClick={onClose}>Cancel</Button><Button type="submit" variant="primary" disabled={!name.trim()}>Save</Button></div>
      </form>
    </Modal>
  );
}
