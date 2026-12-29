"use client";

import { useState } from "react";
import { crm, relativeTime, type LeadForm } from "@/lib/crm";
import { humanize, omit } from "@/lib/format";
import type { JsonObject } from "@/lib/types";
import { useAsyncData } from "@/hooks/useAsyncData";
import { useCrm, useFields } from "@/hooks/useCrm";
import { Alert, Badge, Button, ConfirmDialog, CopyButton, EmptyState, IconButton, LoadingBlock, Modal, PageHeader } from "@/components/ui";

/** Purposes nobody may be made to agree to for an answer. */
const MARKETING = /marketing|advertising|sale|personal/;

const BLANK: LeadForm = {
  name: "", title: "Contact us", intro: "", successMessage: "Thank you. We will be in touch.", leadSource: "Website", enabled: true,
  fields: [{ key: "firstName", label: "Name", required: true }, { key: "email", label: "Email", required: true }, { key: "description", label: "How can we help?", required: false }],
  consentText: "", consentRequired: false, consentPurposes: [], privacyUrl: "",
};

export default function FormsPage() {
  const { config, attempt } = useCrm();
  const can = config.can.automate && config.leads;
  const { data, error, reload } = useAsyncData(async () => (can ? crm.forms() : null), [can]);
  const [editing, setEditing] = useState<LeadForm | null>(null);
  const [removing, setRemoving] = useState<LeadForm | null>(null);
  const [sharing, setSharing] = useState<LeadForm | null>(null);
  const run = async (action: () => Promise<unknown>, done: string) => {
    const ok = await attempt(async () => { await action(); return true; }, done);
    if (ok) reload();
    return Boolean(ok);
  };
  if (!can) return <><PageHeader title="Web forms" /><Alert>{config.leads ? "Your role does not include managing web forms." : "This workspace has no leads."}</Alert></>;
  if (error) return <Alert tone="error">{error}</Alert>;
  if (!data) return <LoadingBlock />;
  const address = sharing ? `${window.location.origin}/f/${sharing.id}` : "";
  return (
    <>
      <PageHeader title="Web forms" description="Pages where visitors leave their details. Each answer becomes a lead, or is added to the lead that has the same email address."
        actions={<Button size="sm" variant="primary" onClick={() => setEditing(BLANK)}>New form</Button>} />
      <section className="card">
        {data.forms.length ? (
          <div className="table-wrap"><table className="table">
            <thead><tr><th>Form</th><th>Answers</th><th>Last answer</th><th aria-label="Actions" /></tr></thead>
            <tbody>{data.forms.map((form) => (
              <tr key={form.id}>
                <td><span className="cell-title">{form.name}</span>{form.enabled ? null : <> <Badge>Off</Badge></>}{form.privacyUrl ? null : <> <Badge tone="warning">No privacy notice</Badge></>}</td>
                <td className="numeric">{form.submissions ?? 0}</td><td>{relativeTime(form.lastSubmissionAt)}</td>
                <td><div className="inline-actions end">
                  <Button size="sm" onClick={() => setSharing(form)}>Share</Button>
                  <IconButton icon="edit" label={`Edit ${form.name}`} onClick={() => setEditing(form)} />
                  <IconButton icon="trash" label={`Delete ${form.name}`} onClick={() => setRemoving(form)} />
                </div></td>
              </tr>
            ))}</tbody>
          </table></div>
        ) : <EmptyState icon="file" title="No forms yet" description="Create one and link to it, or put it on your website." />}
      </section>
      {editing ? <FormEditor form={editing} fields={data.fields} purposes={data.purposes} onClose={() => setEditing(null)} onSave={async (form) => {
        const input = omit(form, "id", "submissions", "lastSubmissionAt", "createdAt", "updatedAt");
        const body = { ...input, intro: input.intro || null, consentText: input.consentText || null, privacyUrl: input.privacyUrl || null, leadSource: input.leadSource || null } as unknown as JsonObject;
        if (await run(() => crm.saveForm(body, form.id), "Form saved.")) setEditing(null);
      }} /> : null}
      {sharing ? (
        <Modal open onClose={() => setSharing(null)} title={`Share ${sharing.name}`}>
          <div className="stack">
            <div><div className="label">Link</div><div className="code-block">{address}</div><CopyButton value={address} label="Copy link" /></div>
            <div><div className="label">On your website</div><div className="code-block">{embed(address, sharing.title)}</div><CopyButton value={embed(address, sharing.title)} label="Copy code" /></div>
          </div>
        </Modal>
      ) : null}
      <ConfirmDialog open={Boolean(removing)} title={`Delete ${removing?.name ?? ""}?`} description="Its page stops working. Leads and what they agreed to stay." onClose={() => setRemoving(null)}
        onConfirm={() => void run(() => crm.deleteForm(removing?.id ?? ""), "Form deleted.").then(() => setRemoving(null))} />
    </>
  );
}

const embed = (address: string, title: string) => `<iframe src="${address}" title="${title.replace(/&/g, "&amp;").replace(/"/g, "&quot;")}" style="width:100%;height:640px;border:0"></iframe>`;

function FormEditor({ form, fields, purposes, onClose, onSave }: { form: LeadForm; fields: string[]; purposes: string[]; onClose: () => void; onSave: (form: LeadForm) => Promise<void> }) {
  const [draft, setDraft] = useState<LeadForm>(form);
  const [busy, setBusy] = useState(false);
  const { data: lead } = useFields("lead");
  const change = (next: Partial<LeadForm>) => setDraft((d) => ({ ...d, ...next }));
  const label = (key: string) => lead?.find((f) => f.key === key)?.label ?? humanize(key);
  const free = fields.filter((key) => !draft.fields.some((f) => f.key === key));
  const marketing = draft.consentPurposes.some((p) => MARKETING.test(p));
  return (
    <Modal open wide onClose={onClose} title={form.id ? `Edit ${form.name}` : "New form"}>
      <form className="stack" onSubmit={(e) => { e.preventDefault(); setBusy(true); void onSave(draft).finally(() => setBusy(false)); }}>
        <div className="composer-row">
          <label className="compact-field">Name, for you <input className="input" autoFocus required maxLength={120} value={draft.name} onChange={(e) => change({ name: e.target.value })} /></label>
          <label className="compact-field">Lead source <input className="input" value={draft.leadSource ?? ""} onChange={(e) => change({ leadSource: e.target.value })} /></label>
        </div>
        <label className="compact-field">Title <input className="input" required maxLength={200} value={draft.title} onChange={(e) => change({ title: e.target.value })} /></label>
        <label className="compact-field">Introduction <textarea className="textarea short" maxLength={2000} value={draft.intro ?? ""} onChange={(e) => change({ intro: e.target.value })} /></label>
        <fieldset className="choices"><legend>Questions</legend>
          {draft.fields.map((field, i) => (
            <div key={field.key} className="filter-rule">
              <span className="muted">{label(field.key)}</span>
              <input className="input" aria-label={`Label of ${label(field.key)}`} required maxLength={200} value={field.label} onChange={(e) => change({ fields: draft.fields.map((f, j) => (j === i ? { ...f, label: e.target.value } : f)) })} />
              <label className="check-label"><input type="checkbox" checked={field.required ?? false} onChange={(e) => change({ fields: draft.fields.map((f, j) => (j === i ? { ...f, required: e.target.checked } : f)) })} /> Required</label>
              <IconButton type="button" icon="close" label={`Remove ${label(field.key)}`} onClick={() => change({ fields: draft.fields.filter((_, j) => j !== i) })} />
            </div>
          ))}
          {free.length ? <select className="select" aria-label="Add a question" value="" onChange={(e) => change({ fields: [...draft.fields, { key: e.target.value, label: label(e.target.value), required: false }] })}>
            <option value="">Add a question…</option>{free.map((key) => <option key={key} value={key}>{label(key)}</option>)}</select> : null}
          <p className="muted small">Ask only for what you need to answer.</p>
        </fieldset>
        <fieldset className="choices"><legend>Privacy</legend>
          <label className="compact-field">Address of your privacy notice <input type="url" className="input" placeholder="https://" value={draft.privacyUrl ?? ""} onChange={(e) => change({ privacyUrl: e.target.value })} /></label>
          <label className="compact-field">Text of the consent box <textarea className="textarea short" maxLength={2000} placeholder="Optional, e.g. Send me news by email. I can stop at any time." value={draft.consentText ?? ""} onChange={(e) => change({ consentText: e.target.value, ...(e.target.value ? {} : { consentPurposes: [], consentRequired: false }) })} /></label>
          {draft.consentText ? <>
            <div className="muted small">What it covers</div>
            <div className="chip-row" role="group" aria-label="What it covers">{purposes.map((p) => {
              const on = draft.consentPurposes.includes(p);
              return <button key={p} type="button" aria-pressed={on} className={`chip${on ? " active" : ""}`} onClick={() => {
                const next = on ? draft.consentPurposes.filter((x) => x !== p) : [...draft.consentPurposes, p];
                change({ consentPurposes: next, consentRequired: draft.consentRequired && !next.some((x) => MARKETING.test(x)) });
              }}>{humanize(p)}</button>;
            })}</div>
            <label className="check-label"><input type="checkbox" disabled={marketing} checked={draft.consentRequired} onChange={(e) => change({ consentRequired: e.target.checked })} /> Must be ticked to send</label>
            {marketing ? <p className="muted small">Consent to marketing must be free, so it cannot be required.</p> : null}
          </> : null}
          <p className="muted small">The box starts empty. Its wording, the answer and the time are kept with the lead.</p>
        </fieldset>
        <label className="compact-field">Message after sending <input className="input" required maxLength={1000} value={draft.successMessage} onChange={(e) => change({ successMessage: e.target.value })} /></label>
        <label className="check-label"><input type="checkbox" checked={draft.enabled} onChange={(e) => change({ enabled: e.target.checked })} /> On</label>
        <div className="form-actions"><Button type="button" onClick={onClose}>Cancel</Button><Button type="submit" variant="primary" disabled={busy || !draft.fields.length}>Save form</Button></div>
      </form>
    </Modal>
  );
}
