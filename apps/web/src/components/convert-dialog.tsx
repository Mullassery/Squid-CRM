"use client";

import { useState } from "react";
import { crm, type CrmField, type CrmRecord } from "@/lib/crm";
import { formatApiError } from "@/lib/api";
import type { JsonObject, JsonValue } from "@/lib/types";
import { useAsyncData } from "@/hooks/useAsyncData";
import { useCrm } from "@/hooks/useCrm";
import { FieldInput, RecordPicker } from "./fields";
import { Alert, Button, LoadingBlock, Modal, Spinner } from "./ui";

const amountField: CrmField = { key: "amount", label: "Amount", kind: "money", custom: false, editable: true, filterOnly: false };
const dateField: CrmField = { key: "closeDate", label: "Close date", kind: "date", custom: false, editable: true, filterOnly: false };

/** Turn a lead into a person, a company and, if there is one, a deal. */
export function ConvertDialog({ record, onClose, onDone }: { record: CrmRecord; onClose: () => void; onDone: () => void }) {
  const { notify } = useCrm();
  const companyName = String(record.fields.companyName ?? "");
  const { data: matches, error: matchError } = useAsyncData(() => crm.leadMatches(record.id), [record.id]);
  const { data: pipelines } = useAsyncData(() => crm.pipelines(), []);
  const [person, setPerson] = useState<string | null>(null);
  const [company, setCompany] = useState<string | null>(null);
  const [pickedPerson, setPickedPerson] = useState("");
  const [pickedCompany, setPickedCompany] = useState("");
  const [withDeal, setWithDeal] = useState(true);
  const [dealName, setDealName] = useState(companyName ? `${companyName} deal` : `${record.title} deal`);
  const [amount, setAmount] = useState<JsonValue>(null);
  const [closeDate, setCloseDate] = useState<JsonValue>(null);
  const [stageId, setStageId] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // Somebody already known is the likelier answer.
  const personChoice = person ?? matches?.people[0]?.id ?? "new";
  const companyChoice = company ?? matches?.companies[0]?.id ?? (companyName ? "new" : "none");
  const stages = pipelines?.flatMap((p) => p.stages.filter((s) => s.kind === "OPEN").map((s) => ({ ...s, pipeline: p.name }))) ?? [];

  async function convert() {
    setBusy(true);
    setError(null);
    const input: JsonObject = {};
    if (personChoice === "other") input.personId = pickedPerson;
    else if (personChoice !== "new") input.personId = personChoice;
    if (companyChoice === "other") input.companyId = pickedCompany;
    else if (companyChoice === "none") input.withoutCompany = true;
    else if (companyChoice !== "new") input.companyId = companyChoice;
    if (withDeal) {
      input.opportunity = {
        name: dealName, ...(amount ? { amount } : {}),
        ...(closeDate ? { closeDate: `${String(closeDate).slice(0, 10)}T00:00:00Z` } : {}), ...(stageId ? { stageId } : {}),
      };
    }
    try {
      await crm.convertLead(record.id, input);
      notify(`${record.title} converted.`);
      onDone();
    } catch (cause) {
      setError(formatApiError(cause));
      setBusy(false);
    }
  }
  const incomplete = (personChoice === "other" && !pickedPerson) || (companyChoice === "other" && !pickedCompany) || (withDeal && !dealName.trim());
  return (
    <Modal open wide onClose={onClose} title="Convert lead" description="Notes, tasks and history carry over. The lead itself is kept, read-only."
      footer={<><Button onClick={onClose}>Cancel</Button><Button variant="primary" disabled={busy || !matches || incomplete} onClick={() => void convert()}>{busy ? <Spinner /> : null} Convert</Button></>}>
      {matchError ? <Alert tone="error">{matchError}</Alert> : !matches ? <LoadingBlock label="Looking for existing records…" /> : (
        <div className="stack">
          {error ? <Alert tone="error">{error}</Alert> : null}
          <fieldset className="choices">
            <legend>Person</legend>
            {matches.people.map((p) => <label key={p.id}><input type="radio" name="person" checked={personChoice === p.id} onChange={() => setPerson(p.id)} /> {p.title} <span className="muted small">{p.detail} · same email</span></label>)}
            <label><input type="radio" name="person" checked={personChoice === "new"} onChange={() => setPerson("new")} /> Create {record.title}</label>
            <label><input type="radio" name="person" checked={personChoice === "other"} onChange={() => setPerson("other")} /> Choose another person</label>
            {personChoice === "other" ? <RecordPicker object="person" value={pickedPerson} onChange={setPickedPerson} placeholder="Find a person" /> : null}
          </fieldset>
          <fieldset className="choices">
            <legend>Company</legend>
            {matches.companies.map((c) => <label key={c.id}><input type="radio" name="company" checked={companyChoice === c.id} onChange={() => setCompany(c.id)} /> {c.title} <span className="muted small">{c.detail ?? "existing company"}</span></label>)}
            {companyName ? <label><input type="radio" name="company" checked={companyChoice === "new"} onChange={() => setCompany("new")} /> Create {companyName}</label> : null}
            <label><input type="radio" name="company" checked={companyChoice === "other"} onChange={() => setCompany("other")} /> Choose another company</label>
            <label><input type="radio" name="company" checked={companyChoice === "none"} onChange={() => setCompany("none")} /> No company</label>
            {companyChoice === "other" ? <RecordPicker object="company" value={pickedCompany} onChange={setPickedCompany} placeholder="Find a company" /> : null}
          </fieldset>
          <fieldset className="choices">
            <legend>Deal</legend>
            <label><input type="checkbox" checked={withDeal} onChange={(e) => setWithDeal(e.target.checked)} /> Create an opportunity</label>
            {withDeal ? (
              <div className="form-grid">
                <div className="field wide"><label className="label" htmlFor="deal-name">Name</label><input id="deal-name" className="input" value={dealName} onChange={(e) => setDealName(e.target.value)} /></div>
                <div className="field"><label className="label" htmlFor="deal-amount">Amount</label><FieldInput id="deal-amount" field={amountField} value={amount} onChange={setAmount} /></div>
                <div className="field"><label className="label" htmlFor="deal-close">Close date</label><FieldInput id="deal-close" field={dateField} value={closeDate} onChange={setCloseDate} /></div>
                <div className="field"><label className="label" htmlFor="deal-stage">Stage</label>
                  <select id="deal-stage" className="select" value={stageId} onChange={(e) => setStageId(e.target.value)}>
                    <option value="">First stage</option>
                    {stages.map((s) => <option key={s.id} value={s.id}>{(pipelines?.length ?? 0) > 1 ? `${s.pipeline}: ` : ""}{s.name}</option>)}
                  </select></div>
              </div>
            ) : null}
          </fieldset>
        </div>
      )}
    </Modal>
  );
}
