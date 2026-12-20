"use client";

import { useState } from "react";
import Link from "next/link";
import { crm, formatWhen, recordHref } from "@/lib/crm";
import { useAsyncData } from "@/hooks/useAsyncData";
import { useCrm } from "@/hooks/useCrm";
import { Timeline } from "@/components/timeline";
import { Alert, Badge, EmptyState, LoadingBlock, PageHeader } from "@/components/ui";

const PAGE = 50;

export default function CommunicationsPage() {
  const { version } = useCrm();
  const [tab, setTab] = useState<"log" | "contacts">("log");
  return (
    <>
      <PageHeader title="Emails & messages" description="Emails logged by the team, and messages PyOutreach sent with their delivery, opens, clicks and unsubscribes." />
      <div className="tabs" role="tablist" aria-label="Show">
        <button type="button" role="tab" aria-selected={tab === "log"} className={`tab${tab === "log" ? " active" : ""}`} onClick={() => setTab("log")}>Messages</button>
        <button type="button" role="tab" aria-selected={tab === "contacts"} className={`tab${tab === "contacts" ? " active" : ""}`} onClick={() => setTab("contacts")}>By contact</button>
      </div>
      <div style={{ marginTop: 16 }}>{tab === "log" ? <Timeline kinds="EMAIL,MESSAGE" version={version} /> : <Contacts />}</div>
    </>
  );
}

function Contacts() {
  const [offset, setOffset] = useState(0);
  const { data, error } = useAsyncData(() => crm.query("person", {
    filter: { field: "emailsSent", operator: "gt", value: 0 }, sort: [{ field: "lastEmailedAt", descending: true }],
    columns: ["email", "emailsSent", "emailsOpened", "lastEmailedAt", "lastEngagedAt", "unsubscribed"], limit: PAGE, offset,
  }), [offset]);
  if (error) return <Alert tone="error">{error}</Alert>;
  if (!data) return <LoadingBlock />;
  if (!data.total) return <EmptyState icon="mail" title="No contact has been emailed yet" description="Contacts appear here once PyOutreach reports messages. docs/pyoutreach-activity.md explains how to connect it." />;
  return (
    <div className="card">
      <div className="table-wrap"><table className="table">
        <thead><tr><th>Contact</th><th>Email</th><th>Messages</th><th>Opened</th><th>Last message</th><th>Last engaged</th><th>Status</th></tr></thead>
        <tbody>{data.records.map((p) => (
          <tr key={p.id}><td><Link className="cell-title" href={recordHref("person", p.id)}>{p.title}</Link></td><td>{String(p.email ?? "")}</td><td className="numeric">{String(p.emailsSent)}</td><td className="numeric">{String(p.emailsOpened)}</td>
            <td>{formatWhen(p.lastEmailedAt)}</td><td>{formatWhen(p.lastEngagedAt)}</td><td>{p.unsubscribed ? <Badge tone="danger">Unsubscribed</Badge> : <Badge tone="success">Reachable</Badge>}</td></tr>
        ))}</tbody>
      </table></div>
      <div className="pagination"><span className="page-meta">{offset + 1}–{offset + data.records.length} of {data.total}</span>
        <div className="inline-actions"><button type="button" className="btn btn-secondary btn-sm" disabled={!offset} onClick={() => setOffset(offset - PAGE)}>Previous</button><button type="button" className="btn btn-secondary btn-sm" disabled={offset + PAGE >= data.total} onClick={() => setOffset(offset + PAGE)}>Next</button></div></div>
    </div>
  );
}
