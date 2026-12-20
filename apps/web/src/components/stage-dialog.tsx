"use client";

import { useState } from "react";
import { crm } from "@/lib/crm";
import { formatApiError } from "@/lib/api";
import type { JsonObject } from "@/lib/types";
import { useFields } from "@/hooks/useCrm";
import { FieldInput } from "./fields";
import { Alert, Button, LoadingBlock, Modal, Spinner } from "./ui";

/** Asks for what a stage requires before a deal may enter it. */
export function StageDialog({ deal, stage, beforeId, fields: keys, onClose, onDone }: {
  deal: { id: string; title: string }; stage: { id: string; name: string }; beforeId?: string; fields: string[]; onClose: () => void; onDone: () => void;
}) {
  const { data: fields } = useFields("opportunity");
  const [values, setValues] = useState<JsonObject>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  return (
    <Modal open onClose={onClose} title={`Move to ${stage.name}`} description={`${deal.title} needs ${keys.length === 1 ? "one more detail" : "a few more details"} for this stage.`}>
      {!fields ? <LoadingBlock /> : (
        <form className="stack" onSubmit={(e) => {
          e.preventDefault();
          setBusy(true);
          setError(null);
          crm.move(deal.id, { stageId: stage.id, beforeId, fields: values }).then(onDone, (cause) => { setError(formatApiError(cause)); setBusy(false); });
        }}>
          {error ? <Alert tone="error">{error}</Alert> : null}
          {fields.filter((f) => keys.includes(f.key)).map((field, i) => (
            <div className="field" key={field.key}>
              <label className="label" htmlFor={`stage-${field.key}`}>{field.label}</label>
              <FieldInput id={`stage-${field.key}`} field={field} autoFocus={i === 0} value={values[field.key]} onChange={(value) => setValues((v) => ({ ...v, [field.key]: value }))} />
            </div>
          ))}
          <div className="form-actions"><Button type="button" onClick={onClose}>Cancel</Button><Button type="submit" variant="primary" disabled={busy}>{busy ? <Spinner /> : null} Move deal</Button></div>
        </form>
      )}
    </Modal>
  );
}
