"use client";

import { crm, formatWhen, relativeTime, type CrmRecord, type RecordRef } from "@/lib/crm";
import { humanize } from "@/lib/format";
import { useAsyncData } from "@/hooks/useAsyncData";
import { Alert, Badge } from "./ui";

/** When somebody has to answer a lead, while nobody has. */
export function ResponseDeadline({ record }: { record: CrmRecord }) {
  const { respondBy, firstResponseAt, responseOverdue, status } = record.fields;
  if (!respondBy || firstResponseAt || ["CONVERTED", "UNQUALIFIED"].includes(String(status))) return null;
  return responseOverdue
    ? <Alert tone="error">Nobody has answered this lead. An answer was due {relativeTime(String(respondBy))}.</Alert>
    : <Alert tone="warning">The first answer is due {relativeTime(String(respondBy))}. Log a call, email or message once you have been in touch.</Alert>;
}

export function LeadScore({ id, score, version }: { id: string; score: unknown; version: number }) {
  const { data } = useAsyncData(() => crm.leadScore(id), [id, version, score]);
  if (data?.score === null || data?.score === undefined) return null;
  return (
    <section className="side-section" aria-label="Score">
      <div className="side-head"><h3>Score <span className="badge">{data.score}</span></h3></div>
      {data.reasons.length ? <ul className="plain-list">{data.reasons.map((r) => (
        <li key={r.name} className="association"><span>{r.name}</span><span className="numeric">{r.points > 0 ? "+" : ""}{r.points}</span></li>
      ))}</ul> : <p className="muted small">No rule matches.</p>}
    </section>
  );
}

/** What somebody agreed to in web forms. */
export function FormConsents({ record, version }: { record: RecordRef; version: number }) {
  const { data } = useAsyncData(() => crm.formConsents(record.object, record.id), [record.object, record.id, version]);
  const asked = (data ?? []).filter((c) => c.text);
  if (!asked.length) return null;
  return (
    <section className="side-section" aria-label="Consent from web forms">
      <div className="side-head"><h3>Consent from web forms</h3></div>
      <ul className="plain-list">{asked.map((c) => (
        <li key={c.at + c.formId} className="association"><div>
          <Badge tone={c.given ? "success" : undefined}>{c.given ? "Agreed" : "Did not agree"}</Badge> {c.purposes.map(humanize).join(", ")}
          <div className="small">“{c.text}”</div>
          <div className="muted small">{c.formName ?? "Deleted form"} · {formatWhen(c.at)}</div>
        </div></li>
      ))}</ul>
      <p className="muted small">What was answered at the time. Later withdrawals are recorded in PyConsent.</p>
    </section>
  );
}
