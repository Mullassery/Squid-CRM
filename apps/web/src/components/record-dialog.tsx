"use client";

import { useState, type FormEvent } from "react";
import { useRouter } from "next/navigation";
import { crm, createLinked, objectInfo, recordHref, type CrmField, type RecordRef } from "@/lib/crm";
import { formatApiError } from "@/lib/api";
import type { JsonObject } from "@/lib/types";
import { useCrm, useFields } from "@/hooks/useCrm";
import { useLookups } from "@/hooks/useLookups";
import { FieldInput } from "./fields";
import { Alert, Button, LoadingBlock, Modal, Spinner } from "./ui";

/** What a new record is asked for first; everything else is one click away. */
const FIRST: Record<string, string[]> = {
  lead: ["firstName", "lastName", "email", "phone", "companyName", "leadSource", "ownerId"],
  person: ["firstName", "lastName", "email", "phone", "companyId", "jobTitle"],
  company: ["name", "website", "industry", "accountOwnerId"],
  opportunity: ["name", "amount", "closeDate", "companyId", "pointOfContactId", "ownerId"],
  task: ["title", "dueAt", "priority", "assigneeId", "body"],
  note: ["title", "body"],
};
const REQUIRED = ["name", "title", "firstName"];

export function RecordForm({ object, initial = {}, target, stageId, onDone, onCancel }: {
  object: string;
  initial?: JsonObject;
  /** Record a new note or task is about. */
  target?: RecordRef;
  /** Stage a new deal starts in. */
  stageId?: string;
  onDone: (id: string, title: string) => void;
  onCancel: () => void;
}) {
  const { data: fields, error: loadError } = useFields(object);
  const { config, notify } = useCrm();
  const lookups = useLookups();
  const [values, setValues] = useState<JsonObject>(() => ({
    ...(object === "task" && config.memberId ? { assigneeId: config.memberId } : {}),
    ...(["lead", "opportunity"].includes(object) && config.memberId ? { ownerId: config.memberId } : {}),
    ...(object === "company" && config.memberId ? { accountOwnerId: config.memberId } : {}),
    ...initial,
  }));
  const [all, setAll] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  if (loadError) return <Alert tone="error">{loadError}</Alert>;
  if (!fields) return <LoadingBlock />;

  const editable = fields.filter((f) => f.editable && !f.group && !(object === "lead" && f.key === "status" && !all));
  const first = FIRST[object]?.map((key) => editable.find((f) => f.key === key)).filter((f): f is CrmField => Boolean(f)) ?? editable;
  const rest = editable.filter((f) => !first.includes(f));

  async function submit(event: FormEvent) {
    event.preventDefault();
    setBusy(true);
    setError(null);
    const given = Object.fromEntries(Object.entries(values).filter(([, v]) => v !== null && v !== "")) as JsonObject;
    try {
      const record = object === "note" || object === "task"
        ? await createLinked(object, given, target)
        : await crm.create(object, given);
      if (stageId) {
        // The record exists by now: sending the form again would create a second one.
        await crm.move(record.id, { stageId }).catch((cause: unknown) => notify(`Created in the first stage. ${formatApiError(cause)}`, "error"));
      }
      lookups.refresh();
      onDone(record.id, record.title);
    } catch (cause) {
      setError(formatApiError(cause));
      setBusy(false);
    }
  }

  return (
    <form onSubmit={(e) => void submit(e)}>
      {error ? <div className="form-error"><Alert tone="error">{error}</Alert></div> : null}
      <div className="form-grid">
        {(all ? [...first, ...rest] : first).map((field, i) => {
          const id = `new-${object}-${field.key}`;
          const required = field === first[0] && REQUIRED.includes(field.key);
          return (
            <div key={field.key} className={`field${["body", "description"].includes(field.key) || (i === 0 && field.key !== "firstName") ? " wide" : ""}`}>
              <label className="label" htmlFor={id}>{field.label}{required ? <span className="req">*</span> : null}</label>
              <FieldInput id={id} field={field} value={values[field.key]} autoFocus={i === 0}
                onChange={(value) => setValues((v) => ({ ...v, [field.key]: value }))} />
            </div>
          );
        })}
      </div>
      <div className="form-actions">
        {rest.length && !all ? <Button type="button" variant="ghost" onClick={() => setAll(true)}>Show all fields</Button> : null}
        <span style={{ flex: 1 }} />
        <Button type="button" onClick={onCancel}>Cancel</Button>
        <Button type="submit" variant="primary" disabled={busy || (REQUIRED.includes(first[0]?.key) && !String(values[first[0].key] ?? "").trim())}>
          {busy ? <Spinner /> : null} Create
        </Button>
      </div>
    </form>
  );
}

export function RecordDialog({ object, label, open, onClose, onCreated, stay, ...form }: {
  object: string;
  label?: string;
  open: boolean;
  onClose: () => void;
  onCreated?: (id: string) => void;
  /** Keep the page instead of opening the new record. */
  stay?: boolean;
  initial?: JsonObject;
  target?: RecordRef;
  stageId?: string;
}) {
  const router = useRouter();
  const { changed, notify } = useCrm();
  const name = label ?? objectInfo(object)?.label ?? object;
  return (
    <Modal open={open} onClose={onClose} title={`New ${name.toLowerCase()}`} description={form.target?.title ? `About ${form.target.title}` : undefined} wide>
      <RecordForm key={object} object={object} {...form} onCancel={onClose} onDone={(id, title) => {
        notify(`${title} created.`);
        changed();
        onClose();
        onCreated?.(id);
        if (!stay) router.push(recordHref(object, id));
      }} />
    </Modal>
  );
}
