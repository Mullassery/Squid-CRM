"use client";

import { useState } from "react";
import { crm, type Group, type ScoreRule } from "@/lib/crm";
import { useAsyncData } from "@/hooks/useAsyncData";
import { useCrm, useFields } from "@/hooks/useCrm";
import { asGroup, FilterBuilder, finished } from "@/components/filter-builder";
import { Alert, Button, EmptyState, IconButton, LoadingBlock, PageHeader } from "@/components/ui";

type Draft = { name: string; points: number; filter: Group };

export default function LeadScoringPage() {
  const { config } = useCrm();
  const can = config.can.automate && config.leads;
  const { data, error } = useAsyncData(async () => (can ? crm.leadScoring() : null), [can]);
  const { data: fields } = useFields("lead");
  if (!can) return <><PageHeader title="Lead scoring" /><Alert>{config.leads ? "Your role does not include managing automation." : "This workspace has no leads."}</Alert></>;
  if (error) return <Alert tone="error">{error}</Alert>;
  if (!data || !fields) return <LoadingBlock />;
  // A score cannot depend on itself.
  return <Editor initial={data} fields={fields.filter((f) => f.key !== "score")} />;
}

function Editor({ initial, fields }: { initial: ScoreRule[]; fields: Parameters<typeof FilterBuilder>[0]["fields"] }) {
  const { attempt, notify } = useCrm();
  const [rules, setRules] = useState<Draft[]>(initial.map((r) => ({ ...r, filter: asGroup(r.filter) })));
  const [busy, setBusy] = useState(false);
  const change = (index: number, next: Partial<Draft>) => setRules(rules.map((r, i) => (i === index ? { ...r, ...next } : r)));
  const unfinished = rules.some((r) => !r.name.trim() || !finished(r.filter));
  return (
    <>
      <PageHeader title="Lead scoring" description="Every rule a lead matches adds its points. The total stays between 0 and 100 and is shown on the lead with its reasons." />
      <form className="stack" onSubmit={(e) => {
        e.preventDefault();
        setBusy(true);
        void attempt(() => crm.setLeadScoring(rules.map((r) => ({ name: r.name.trim(), points: r.points, filter: finished(r.filter) as Group }))))
          .then((saved) => saved && notify(`Saved. ${saved.changed} lead${saved.changed === 1 ? "" : "s"} changed.`)).finally(() => setBusy(false));
      }}>
        <Alert>Scoring people is profiling. Tell them about it in your privacy notice, and avoid fields that reveal health, beliefs, origin or similar. Leads whose processing is restricted are not scored.</Alert>
        {rules.map((rule, i) => (
          <section key={i} className="card card-body stack" aria-label={rule.name || `Rule ${i + 1}`}>
            <div className="composer-row">
              <label className="compact-field">Reason shown on the lead <input className="input" required maxLength={120} value={rule.name} onChange={(e) => change(i, { name: e.target.value })} /></label>
              <label className="compact-field">Points <input type="number" min="-100" max="100" required className="input" value={Number.isNaN(rule.points) ? "" : rule.points} onChange={(e) => change(i, { points: e.target.valueAsNumber })} /></label>
              <IconButton type="button" icon="trash" label={`Remove ${rule.name || `rule ${i + 1}`}`} onClick={() => setRules(rules.filter((_, j) => j !== i))} />
            </div>
            <FilterBuilder filter={rule.filter} fields={fields} onChange={(filter) => change(i, { filter })} />
          </section>
        ))}
        {rules.length ? null : <section className="card"><EmptyState icon="target" title="Leads are not scored" description="Add a rule such as “Spoke to us this week: 30 points”." /></section>}
        <div className="inline-actions">
          <Button type="button" onClick={() => setRules([...rules, { name: "", points: 10, filter: { op: "and", conditions: [{ field: "email", operator: "isNotEmpty" }] } }])}>Add rule</Button>
          <Button type="submit" variant="primary" disabled={busy || unfinished}>Save and score all leads</Button>
        </div>
      </form>
    </>
  );
}
