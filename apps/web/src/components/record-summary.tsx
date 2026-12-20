"use client";

import { useState } from "react";
import Link from "next/link";
import { crm, objectInfo, recordHref } from "@/lib/crm";
import { useAsyncData } from "@/hooks/useAsyncData";
import { useCrm, useFields } from "@/hooks/useCrm";
import { Properties } from "./record-panels";
import { Timeline } from "./timeline";
import { Alert, Drawer, LoadingBlock } from "./ui";

/** A record next to the list it was found in. */
export function RecordSummary({ object, id, title, onClose }: { object: string; id: string; title: string; onClose: () => void }) {
  const { config, changed } = useCrm();
  const [tab, setTab] = useState<"details" | "timeline">("details");
  const { data: record, error, setData } = useAsyncData(() => crm.record(object, id), [object, id]);
  const { data: fields } = useFields(object);
  return (
    <Drawer title={record?.title ?? title} onClose={onClose} actions={<Link className="btn btn-primary btn-sm" href={recordHref(object, id)}>Open {objectInfo(object)?.label.toLowerCase() ?? "record"}</Link>}>
      <div className="tabs" role="tablist" aria-label="Preview">
        {(["details", "timeline"] as const).map((t) => <button key={t} type="button" role="tab" aria-selected={tab === t} className={`tab${tab === t ? " active" : ""}`} onClick={() => setTab(t)}>{t === "details" ? "Details" : "Timeline"}</button>)}
      </div>
      {error ? <Alert tone="error">{error}</Alert> : null}
      {tab === "timeline" ? <Timeline target={{ object, id }} /> : record && fields ? (
        <Properties record={record} fields={fields} readOnly={!config.can.update || Boolean(record.archivedAt) || record.fields.status === "CONVERTED"} onSaved={(next) => { setData(next); changed(); }} />
      ) : error ? null : <LoadingBlock />}
    </Drawer>
  );
}
