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
      <PageHeader title="Emails & messages" description="Emails logged by the team, and messages PyOutreach sent, such as WhatsApp, with their delivery, answers and unsubscribes." />
      <div className="tabs" role="tablist" aria-label="Show">
        <button type="button" role="tab" aria-selected={tab === "log"} className={`tab${tab === "log" ? " active" : ""}`} onClick={() => setTab("log")}>Messages</button>
        <button type="button" role="tab" aria-selected={tab === "contacts"} className={`tab${tab === "contacts" ? " active" : ""}`} onClick={() => setTab("contacts")}>By contact</button>
      </div>
      <div style={{ marginTop: 16 }}>{tab === "log" ? <Timeline kinds="EMAIL,MESSAGE" version={version} /> : <Contacts />}</div>
    </>
  );
}

const CHANNELS = {
  email: { label: "Email", sent: "emailsSent", engaged: "emailsOpened", last: "lastEmailedAt", answer: "lastEngagedAt", stopped: "emailUnsubscribed" },
  whatsapp: { label: "WhatsApp", sent: "whatsappSent", engaged: "whatsappEngaged", last: "lastWhatsappAt", answer: "lastWhatsappReplyAt", stopped: "whatsappUnsubscribed" },
};

function Contacts() {
  const [offset, setOffset] = useState(0);
  const [channel, setChannel] = useState<keyof typeof CHANNELS>("email");
  const c = CHANNELS[channel];
  const { data, error } = useAsyncData(() => crm.query("person", {
    filter: { field: c.sent, operator: "gt", value: 0 }, sort: [{ field: c.last, descending: true }],
    columns: ["email", c.sent, c.engaged, c.last, c.answer, c.stopped], limit: PAGE, offset,
  }), [offset, channel]);
  const choice = (
    <select className="select narrow" aria-label="Channel" value={channel} onChange={(e) => { setChannel(e.target.value as keyof typeof CHANNELS); setOffset(0); }}>
      {Object.entries(CHANNELS).map(([key, { label }]) => <option key={key} value={key}>{label}</option>)}
    </select>
  );
  if (error) return <Alert tone="error">{error}</Alert>;
  if (!data) return <LoadingBlock />;
  if (!data.total) return <>{choice}<EmptyState icon="mail" title={`No contact has been written to by ${c.label} yet`} description="Contacts appear here once PyOutreach reports messages. docs/pyoutreach-activity.md explains how to connect it." /></>;
  return (
    <div className="card">
      <div className="card-header"><h2>By contact</h2>{choice}</div>
      <div className="table-wrap"><table className="table">
        <thead><tr><th>Contact</th><th>Email</th><th>Messages</th><th>Engaged</th><th>Last message</th><th>{channel === "email" ? "Last engaged" : "Last answer"}</th><th>Status</th></tr></thead>
        <tbody>{data.records.map((p) => (
          <tr key={p.id}><td><Link className="cell-title" href={recordHref("person", p.id)}>{p.title}</Link></td><td>{String(p.email ?? "")}</td><td className="numeric">{String(p[c.sent])}</td><td className="numeric">{String(p[c.engaged])}</td>
            <td>{formatWhen(p[c.last])}</td><td>{formatWhen(p[c.answer])}</td><td>{p[c.stopped] ? <Badge tone="danger">Unsubscribed</Badge> : <Badge tone="success">Reachable</Badge>}</td></tr>
        ))}</tbody>
      </table></div>
      <div className="pagination"><span className="page-meta">{offset + 1}–{offset + data.records.length} of {data.total}</span>
        <div className="inline-actions"><button type="button" className="btn btn-secondary btn-sm" disabled={!offset} onClick={() => setOffset(offset - PAGE)}>Previous</button><button type="button" className="btn btn-secondary btn-sm" disabled={offset + PAGE >= data.total} onClick={() => setOffset(offset + PAGE)}>Next</button></div></div>
    </div>
  );
}
