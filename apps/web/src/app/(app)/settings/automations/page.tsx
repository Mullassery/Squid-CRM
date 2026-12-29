"use client";

import { useState } from "react";
import Link from "next/link";
import { countRules, crm, formatWhen, objectInfo, recordHref, relativeTime, type Automation, type CrmField, type Group, type RuleAction, type RuleTrigger } from "@/lib/crm";
import { omit } from "@/lib/format";
import type { JsonObject, JsonValue } from "@/lib/types";
import { useAsyncData } from "@/hooks/useAsyncData";
import { useCrm, useFields } from "@/hooks/useCrm";
import { FieldInput, useMemberOptions } from "@/components/fields";
import { asGroup, FieldSelect, FilterBuilder, finished } from "@/components/filter-builder";
import { Alert, Badge, Button, ConfirmDialog, EmptyState, IconButton, LoadingBlock, Modal, PageHeader } from "@/components/ui";

const TRIGGERS: Record<RuleTrigger["type"], string> = {
  created: "is created", updated: "is changed", stageChanged: "moves to a stage", activityLogged: "gets a call, email or meeting",
  responseOverdue: "is not answered in time", schedule: "matches, checked on a schedule",
};
const ACTIONS: Record<RuleAction["type"], string> = {
  assign: "Assign it", updateFields: "Set fields", createTask: "Create a task", moveStage: "Move to a stage", sendWebhook: "Send to a webhook",
};
const KINDS: [string, string][] = [["CALL", "Call"], ["MEETING", "Meeting"], ["EMAIL", "Email"], ["MESSAGE", "Message"], ["EVENT", "External event"]];
const RUN_TONES = { succeeded: "success", failed: "danger", pending: "accent", running: "accent" } as const;

interface Hook { id: string; host: string | null; description: string | null }
interface Draft { id?: string; name: string; object: string; trigger: RuleTrigger; filter: Group; actions: RuleAction[]; enabled: boolean; stopAfter: boolean }

const triggersFor = (object: string) =>
  (Object.keys(TRIGGERS) as RuleTrigger["type"][]).filter((t) => (t !== "stageChanged" || object === "opportunity") && (t !== "responseOverdue" || object === "lead"));
const actionsFor = (object: string) => (Object.keys(ACTIONS) as RuleAction["type"][]).filter((a) => a !== "moveStage" || object === "opportunity");

function newTrigger(type: RuleTrigger["type"]): RuleTrigger {
  if (type === "schedule") return { type, every: "day", at: "09:00", timeZone: Intl.DateTimeFormat().resolvedOptions().timeZone };
  if (type === "updated") return { type, fields: [] };
  if (type === "activityLogged") return { type, kinds: [] };
  return { type };
}
function newAction(type: RuleAction["type"]): RuleAction {
  switch (type) {
    case "assign": return { type, members: [], strategy: "roundRobin", reassign: false };
    case "updateFields": return { type, values: {} };
    case "createTask": return { type, title: "Follow up with {record}", dueInDays: 1 };
    case "moveStage": return { type, stageId: "" };
    case "sendWebhook": return { type, webhookId: "" };
  }
}

export default function AutomationsPage() {
  const { config, attempt, customObjects } = useCrm();
  const can = config.can.automate;
  const { data, error, reload } = useAsyncData(async () => (can ? crm.automations() : null), [can]);
  const [draft, setDraft] = useState<Draft | null>(null);
  const [removing, setRemoving] = useState<Automation | null>(null);
  const [watching, setWatching] = useState<Automation | null>(null);
  const run = async (action: () => Promise<unknown>, done: string) => {
    const ok = await attempt(async () => { await action(); return true; }, done);
    if (ok) reload();
    return Boolean(ok);
  };
  const objects: [string, string][] = [
    ...(config.leads ? ["lead"] : []).concat(["person", "company", "opportunity"]).map((o): [string, string] => [o, objectInfo(o)?.label ?? o]),
    ...customObjects.map((o): [string, string] => [o.nameSingular, o.labelSingular]),
  ];
  const label = (object: string) => objects.find(([o]) => o === object)?.[1] ?? object;
  if (!can) return <><PageHeader title="Automations" /><Alert>Your role does not include managing automation.</Alert></>;
  if (error) return <Alert tone="error">{error}</Alert>;
  if (!data) return <LoadingBlock />;
  const { rules, webhooks } = data;
  const move = (index: number, by: number) => {
    const ids = rules.map((r) => r.id);
    [ids[index], ids[index + by]] = [ids[index + by], ids[index]];
    void run(() => crm.orderAutomations(ids), "Rules reordered.");
  };
  const blank = (): Draft => ({ name: "", object: objects[0][0], trigger: { type: "created" }, filter: { op: "and", conditions: [] }, actions: [newAction("assign")], enabled: true, stopAfter: false });
  return (
    <>
      <PageHeader title="Automations" description="Rules that work on records by themselves, in this order. Messages to customers are sent by PyOutreach, not from here."
        actions={<Button variant="primary" size="sm" onClick={() => setDraft(blank())}>New rule</Button>} />
      <section className="card">
        {rules.length ? (
          <div className="table-wrap"><table className="table">
            <thead><tr><th>Rule</th><th>When</th><th>Then</th><th>Last run</th><th aria-label="Actions" /></tr></thead>
            <tbody>{rules.map((rule, i) => (
              <tr key={rule.id}>
                <td><span className="cell-title">{rule.name}</span>{rule.enabled ? null : <> <Badge>Off</Badge></>}</td>
                <td>{label(rule.object)} {TRIGGERS[rule.trigger.type]}{rule.filter ? <div className="muted small">{countRules(rule.filter)} condition{countRules(rule.filter) === 1 ? "" : "s"}</div> : null}</td>
                <td>{rule.actions.map((a) => ACTIONS[a.type]).join(", ")}</td>
                <td><button type="button" className="text-link" onClick={() => setWatching(rule)}>{rule.lastRunAt ? relativeTime(rule.lastRunAt) : "Never"}</button>
                  {rule.failed ? <div className="small"><Badge tone="danger">{rule.failed} failed</Badge></div> : null}</td>
                <td><div className="inline-actions end">
                  <Button size="sm" variant="ghost" disabled={i === 0} aria-label={`Move ${rule.name} up`} onClick={() => move(i, -1)}>↑</Button>
                  <Button size="sm" variant="ghost" disabled={i === rules.length - 1} aria-label={`Move ${rule.name} down`} onClick={() => move(i, 1)}>↓</Button>
                  <IconButton icon="edit" label={`Edit ${rule.name}`} onClick={() => setDraft({ ...rule, filter: asGroup(rule.filter) })} />
                  <IconButton icon="trash" label={`Delete ${rule.name}`} onClick={() => setRemoving(rule)} />
                </div></td>
              </tr>
            ))}</tbody>
          </table></div>
        ) : <EmptyState icon="spark" title="No rules yet" description="Share new leads out, set a deadline for the first answer, or create a follow-up when a deal moves." />}
      </section>
      {draft ? <RuleEditor draft={draft} objects={objects} webhooks={webhooks} onClose={() => setDraft(null)} onSave={async (rule) => {
        const { id, ...input } = rule;
        const body = { ...input, filter: finished(input.filter) ?? null } as unknown as JsonObject;
        if (await run(() => crm.saveAutomation(body, id), "Rule saved.")) setDraft(null);
      }} /> : null}
      {watching ? <Runs rule={watching} onClose={() => setWatching(null)} /> : null}
      <ConfirmDialog open={Boolean(removing)} title={`Delete ${removing?.name ?? ""}?`} description="What the rule already did stays." onClose={() => setRemoving(null)}
        onConfirm={() => void run(() => crm.deleteAutomation(removing?.id ?? ""), "Rule deleted.").then(() => setRemoving(null))} />
    </>
  );
}

function RuleEditor({ draft, objects, webhooks, onClose, onSave }: { draft: Draft; objects: [string, string][]; webhooks: Hook[]; onClose: () => void; onSave: (rule: Draft) => Promise<void> }) {
  const [rule, setRule] = useState({ ...draft, stopAfter: draft.stopAfter ?? false });
  const [busy, setBusy] = useState(false);
  const { data: fields } = useFields(rule.object);
  const { data: pipelines } = useAsyncData(() => crm.pipelines(), []);
  const change = (next: Partial<Draft>) => setRule((r) => ({ ...r, ...next }));
  const { trigger } = rule;
  const editable = (fields ?? []).filter((f) => !f.group && f.editable);
  const stages = (value: string, onChange: (id: string) => void, empty: string) => (
    <select className="select" aria-label="Stage" value={value} onChange={(e) => onChange(e.target.value)}>
      <option value="">{empty}</option>
      {pipelines?.map((p) => <optgroup key={p.id} label={p.name}>{p.stages.map((s) => <option key={s.id} value={s.id}>{s.name}</option>)}</optgroup>)}
    </select>
  );
  return (
    <Modal open wide onClose={onClose} title={draft.id ? `Edit ${draft.name}` : "New rule"}>
      <form className="stack" onSubmit={(e) => { e.preventDefault(); setBusy(true); void onSave({ ...rule, name: rule.name.trim() }).finally(() => setBusy(false)); }}>
        <label className="compact-field">Name <input className="input" autoFocus required maxLength={120} value={rule.name} onChange={(e) => change({ name: e.target.value })} /></label>
        <fieldset className="choices"><legend>When</legend>
          <div className="composer-row">
            <label className="compact-field">A record of <select className="select" value={rule.object} onChange={(e) => change({ object: e.target.value, trigger: { type: "created" }, filter: { op: "and", conditions: [] }, actions: [newAction("assign")] })}>
              {objects.map(([o, l]) => <option key={o} value={o}>{l}</option>)}</select></label>
            <label className="compact-field">Event <select className="select" value={trigger.type} onChange={(e) => change({ trigger: newTrigger(e.target.value as RuleTrigger["type"]) })}>
              {triggersFor(rule.object).map((t) => <option key={t} value={t}>{TRIGGERS[t]}</option>)}</select></label>
          </div>
          {trigger.type === "updated" ? (
            <div><div className="muted small">Only when one of these changes. None: any change.</div>
              <Toggles options={(fields ?? []).filter((f) => !f.group && !f.filterOnly && (f.editable || ["score", "status"].includes(f.key))).map((f) => [f.key, f.label])} value={trigger.fields ?? []} onChange={(next) => change({ trigger: { type: "updated", fields: next } })} label="Fields" /></div>
          ) : null}
          {trigger.type === "stageChanged" ? stages(trigger.stageId ?? "", (id) => change({ trigger: { type: "stageChanged", stageId: id || null } }), "Any stage") : null}
          {trigger.type === "activityLogged" ? <Toggles options={KINDS} value={trigger.kinds ?? []} onChange={(kinds) => change({ trigger: { type: "activityLogged", kinds } })} label="Kinds of activity" /> : null}
          {trigger.type === "schedule" ? (
            <div className="composer-row">
              <label className="compact-field">Every <select className="select" value={trigger.every} onChange={(e) => change({ trigger: e.target.value === "hour" ? { ...trigger, every: "hour", at: null } : { ...trigger, every: "day", at: "09:00" } })}><option value="day">day</option><option value="hour">hour</option></select></label>
              {trigger.every === "day" ? <label className="compact-field">At <input type="time" required className="input" value={trigger.at ?? ""} onChange={(e) => change({ trigger: { ...trigger, at: e.target.value } })} /></label> : null}
              <label className="compact-field">Take a record again after, days <input type="number" min="1" max="365" className="input" placeholder="Never" value={trigger.repeatAfterDays ?? ""} onChange={(e) => change({ trigger: { ...trigger, repeatAfterDays: e.target.value ? Number(e.target.value) : null } })} /></label>
            </div>
          ) : null}
        </fieldset>
        <fieldset className="choices"><legend>And it matches</legend>
          {fields ? <FilterBuilder filter={rule.filter} fields={fields} onChange={(filter) => change({ filter })} /> : <LoadingBlock />}
        </fieldset>
        <fieldset className="choices"><legend>Then, in this order</legend>
          {rule.actions.map((action, i) => (
            <div key={i} className="filter-group nested">
              <div className="filter-op">
                <select className="select" aria-label={`Action ${i + 1}`} value={action.type} onChange={(e) => change({ actions: rule.actions.map((a, j) => (j === i ? newAction(e.target.value as RuleAction["type"]) : a)) })}>
                  {actionsFor(rule.object).map((a) => <option key={a} value={a}>{ACTIONS[a]}</option>)}</select>
                <span className="spacer" />
                {rule.actions.length > 1 ? <IconButton type="button" icon="close" label={`Remove action ${i + 1}`} onClick={() => change({ actions: rule.actions.filter((_, j) => j !== i) })} /> : null}
              </div>
              <ActionFields action={action} object={rule.object} fields={editable} webhooks={webhooks} stages={stages} onChange={(next) => change({ actions: rule.actions.map((a, j) => (j === i ? next : a)) })} />
            </div>
          ))}
          {rule.actions.length < 10 ? <div><Button type="button" size="sm" variant="ghost" onClick={() => change({ actions: [...rule.actions, newAction("createTask")] })}>Add action</Button></div> : null}
        </fieldset>
        <label className="check-label"><input type="checkbox" checked={rule.enabled} onChange={(e) => change({ enabled: e.target.checked })} /> On</label>
        <label className="check-label"><input type="checkbox" checked={rule.stopAfter} onChange={(e) => change({ stopAfter: e.target.checked })} /> Skip the rules below it for the same event</label>
        <div className="form-actions"><Button type="button" onClick={onClose}>Cancel</Button><Button type="submit" variant="primary" disabled={busy || !rule.name.trim()}>Save rule</Button></div>
      </form>
    </Modal>
  );
}

function ActionFields({ action, object, fields, webhooks, stages, onChange }: {
  action: RuleAction; object: string; fields: CrmField[]; webhooks: Hook[]; onChange: (action: RuleAction) => void;
  stages: (value: string, onChange: (id: string) => void, empty: string) => React.ReactNode;
}) {
  const members = useMemberOptions();
  switch (action.type) {
    case "assign": return (
      <>
        <Toggles options={members.map((m) => [m.value, m.label])} value={action.members} onChange={(next) => onChange({ ...action, members: next })} label="Members" />
        <div className="composer-row">
          <label className="compact-field">Next is <select className="select" value={action.strategy} onChange={(e) => onChange({ ...action, strategy: e.target.value as "roundRobin" })}>
            <option value="roundRobin">whoever waited longest</option><option value="leastLoaded">whoever has the fewest open records</option></select></label>
          {object === "lead" ? <label className="compact-field">First answer due within, minutes <input type="number" min="1" className="input" placeholder="No deadline" value={action.respondWithinMinutes ?? ""} onChange={(e) => onChange({ ...action, respondWithinMinutes: e.target.value ? Number(e.target.value) : null })} /></label> : null}
        </div>
        <label className="check-label"><input type="checkbox" checked={action.reassign ?? false} onChange={(e) => onChange({ ...action, reassign: e.target.checked })} /> Also if somebody owns it already</label>
      </>
    );
    case "updateFields": {
      const entries = Object.entries(action.values);
      const free = fields.filter((f) => !(f.key in action.values));
      return (
        <>
          {entries.map(([key, value]) => {
            const field = fields.find((f) => f.key === key);
            return (
              <div key={key} className="filter-rule">
                <strong>{field?.label ?? key}</strong>
                {field ? <FieldInput field={field} value={value} onChange={(next: JsonValue) => onChange({ ...action, values: { ...action.values, [key]: next } })} /> : <span className="muted">no longer exists</span>}
                <IconButton type="button" icon="close" label={`Remove ${field?.label ?? key}`} onClick={() => onChange({ ...action, values: omit(action.values, key) })} />
              </div>
            );
          })}
          <FieldSelect label="Field to set" empty="Choose a field…" fields={free} value="" onChange={(key) => key && onChange({ ...action, values: { ...action.values, [key]: null } })} />
        </>
      );
    }
    case "createTask": return (
      <div className="composer-row">
        <label className="compact-field">Title <input className="input" required value={action.title} onChange={(e) => onChange({ ...action, title: e.target.value })} /></label>
        <label className="compact-field">Due in, days <input type="number" min="0" className="input" value={action.dueInDays ?? ""} onChange={(e) => onChange({ ...action, dueInDays: e.target.value === "" ? null : Number(e.target.value) })} /></label>
        <label className="compact-field">For <select className="select" value={action.assigneeId ?? ""} onChange={(e) => onChange({ ...action, assigneeId: e.target.value || null })}><option value="">The owner</option>{members.map((m) => <option key={m.value} value={m.value}>{m.label}</option>)}</select></label>
      </div>
    );
    case "moveStage": return <>{stages(action.stageId, (stageId) => onChange({ ...action, stageId }), "Choose a stage…")}</>;
    case "sendWebhook": return webhooks.length ? (
      <select className="select" aria-label="Webhook" required value={action.webhookId} onChange={(e) => onChange({ ...action, webhookId: e.target.value })}>
        <option value="">Choose a webhook…</option>{webhooks.map((w) => <option key={w.id} value={w.id}>{w.description || w.host || w.id}</option>)}</select>
    ) : <p className="muted small">There is no webhook yet. <Link className="text-link" href="/settings/webhooks">Add one</Link></p>;
  }
}

function Toggles({ options, value, onChange, label }: { options: [string, string][]; value: string[]; onChange: (value: string[]) => void; label: string }) {
  return (
    <div className="chip-row" role="group" aria-label={label}>
      {options.map(([key, text]) => {
        const on = value.includes(key);
        return <button key={key} type="button" aria-pressed={on} className={`chip${on ? " active" : ""}`} onClick={() => onChange(on ? value.filter((v) => v !== key) : [...value, key])}>{text}</button>;
      })}
    </div>
  );
}

function Runs({ rule, onClose }: { rule: Automation; onClose: () => void }) {
  const { data, error } = useAsyncData(() => crm.automationRuns(rule.id), [rule.id]);
  return (
    <Modal open wide onClose={onClose} title={`Runs of ${rule.name}`} description="The last 50. Finished runs are kept for 30 days.">
      {error ? <Alert tone="error">{error}</Alert> : !data ? <LoadingBlock /> : !data.length ? <EmptyState icon="pulse" title="It has not run yet" /> : (
        <div className="table-wrap"><table className="table">
          <thead><tr><th>Record</th><th>Result</th><th>When</th></tr></thead>
          <tbody>{data.map((run) => (
            <tr key={run.id}>
              <td>{run.recordTitle ? <Link className="text-link" href={recordHref(run.object, run.recordId)}>{run.recordTitle}</Link> : <span className="muted">Deleted record</span>}</td>
              <td><Badge tone={RUN_TONES[run.state as "failed"]}>{run.state}</Badge>{run.lastError ? <div className="small muted">{run.lastError}</div> : null}</td>
              <td>{formatWhen(run.createdAt)}</td>
            </tr>
          ))}</tbody>
        </table></div>
      )}
    </Modal>
  );
}
