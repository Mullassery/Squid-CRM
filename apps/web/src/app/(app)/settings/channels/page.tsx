"use client";

import { useState } from "react";
import { crm, relativeTime, type Channel, type ChannelPreset } from "@/lib/crm";
import { omit } from "@/lib/format";
import type { JsonObject } from "@/lib/types";
import { useAsyncData } from "@/hooks/useAsyncData";
import { useCrm } from "@/hooks/useCrm";
import { Alert, Badge, Button, ConfirmDialog, CopyButton, EmptyState, IconButton, LoadingBlock, Modal, PageHeader } from "@/components/ui";

const LABELS: Record<string, string> = {
  externalId: "Id of the call or message", direction: "Direction", from: "From number", to: "To number", startedAt: "Time",
  duration: "Duration, seconds", status: "Status", body: "Text", agentEmail: "Email of the colleague",
};
type Draft = Pick<Channel, "name" | "kind" | "mapping" | "createLeads" | "enabled"> & { id?: string };

export default function ChannelsPage() {
  const { config, attempt } = useCrm();
  const can = config.can.connect;
  const { data, error, reload } = useAsyncData(async () => (can ? crm.channels() : null), [can]);
  const [editing, setEditing] = useState<Draft | null>(null);
  const [token, setToken] = useState<{ id: string; token: string } | null>(null);
  const [removing, setRemoving] = useState<Channel | null>(null);
  const [rotating, setRotating] = useState<Channel | null>(null);
  if (!can) return <><PageHeader title="Calls and messages" /><Alert>Your role does not include managing connections.</Alert></>;
  if (error) return <Alert tone="error">{error}</Alert>;
  if (!data) return <LoadingBlock />;
  const address = token ? `${window.location.origin}/api/hooks/channels/${token.id}` : "";
  return (
    <>
      <PageHeader title="Calls and messages" description="Your phone or messaging provider reports calls and messages here. They appear on the timeline of whoever has the number."
        actions={<Button size="sm" variant="primary" onClick={() => setEditing({ name: "", kind: "CALL", mapping: {}, createLeads: false, enabled: true })}>New connection</Button>} />
      <Alert>Calls from Voxora-Studio and messages from PyOutreach need no connection here. Both sign in with an API key and name people by their id. Use a connection for any other phone or messaging provider.</Alert>
      <section className="card">
        {data.channels.length ? (
          <div className="table-wrap"><table className="table">
            <thead><tr><th>Connection</th><th>Received</th><th>Number unknown</th><th>Last report</th><th aria-label="Actions" /></tr></thead>
            <tbody>{data.channels.map((c) => (
              <tr key={c.id}>
                <td><span className="cell-title">{c.name}</span> <Badge>{c.kind === "CALL" ? "Calls" : "Messages"}</Badge>{c.enabled ? null : <> <Badge>Off</Badge></>}{c.lastError ? <div className="small overdue">{c.lastError}</div> : null}</td>
                <td className="numeric">{c.received}</td><td className="numeric">{c.unmatched}</td><td>{relativeTime(c.lastEventAt)}</td>
                <td><div className="inline-actions end">
                  <Button size="sm" onClick={() => setRotating(c)}>New token</Button>
                  <IconButton icon="edit" label={`Edit ${c.name}`} onClick={() => setEditing(c)} />
                  <IconButton icon="trash" label={`Delete ${c.name}`} onClick={() => setRemoving(c)} />
                </div></td>
              </tr>
            ))}</tbody>
          </table></div>
        ) : <EmptyState icon="phone" title="Nothing is connected" description="Works with every provider that can send a webhook, such as Twilio." />}
      </section>
      {editing ? <ChannelEditor draft={editing} presets={data.presets} fields={data.fields} onClose={() => setEditing(null)} onSave={async ({ id, name, kind, mapping, createLeads, enabled }) => {
        const saved = await attempt(() => crm.saveChannel({ name, kind, mapping, createLeads, enabled } as unknown as JsonObject, id), "Connection saved.");
        if (!saved) return;
        setEditing(null);
        reload();
        if (saved.token) setToken({ id: saved.channel.id, token: saved.token });
      }} /> : null}
      {token ? (
        <Modal open onClose={() => setToken(null)} title="Set up your provider">
          <div className="stack">
            <Alert tone="warning">The token is shown only now. Whoever has it can add calls and messages.</Alert>
            <div><div className="label">Webhook address</div><div className="code-block">{address}</div><CopyButton value={address} label="Copy address" /></div>
            <div><div className="label">Header X-Squid-Token</div><div className="code-block">{token.token}</div><CopyButton value={token.token} label="Copy token" /></div>
            <p className="muted small">If your provider cannot send a header, use <code>{address}?token=…</code> with the token at the end. Addresses often end up in logs, so prefer the header.</p>
          </div>
        </Modal>
      ) : null}
      <ConfirmDialog open={Boolean(rotating)} title={`New token for ${rotating?.name ?? ""}?`} confirmLabel="Create token" description="Reports with the old token are refused from then on." onClose={() => setRotating(null)}
        onConfirm={() => void attempt(() => crm.rotateChannel(rotating?.id ?? "")).then((next) => { if (next && rotating) setToken({ id: rotating.id, token: next.token }); setRotating(null); })} />
      <ConfirmDialog open={Boolean(removing)} title={`Delete ${removing?.name ?? ""}?`} description="Calls and messages already on timelines stay." onClose={() => setRemoving(null)}
        onConfirm={() => void attempt(async () => { await crm.deleteChannel(removing?.id ?? ""); return true; }, "Connection deleted.").then(() => { setRemoving(null); reload(); })} />
    </>
  );
}

function ChannelEditor({ draft: first, presets, fields, onClose, onSave }: { draft: Draft; presets: ChannelPreset[]; fields: string[]; onClose: () => void; onSave: (draft: Draft) => Promise<void> }) {
  const [draft, setDraft] = useState(first);
  const [busy, setBusy] = useState(false);
  const [provider, setProvider] = useState("");
  const change = (next: Partial<Draft>) => setDraft((d) => ({ ...d, ...next }));
  const map = (key: string, value: string) => {
    change({ mapping: value ? { ...draft.mapping, [key]: value } : omit(draft.mapping, key) });
  };
  const recording = presets.find((p) => p.name === provider)?.recordingUrl ?? "RecordingUrl";
  const keeps = "recordingUrl" in draft.mapping;
  return (
    <Modal open wide onClose={onClose} title={first.id ? `Edit ${first.name}` : "New connection"}>
      <form className="stack" onSubmit={(e) => { e.preventDefault(); setBusy(true); void onSave(draft).finally(() => setBusy(false)); }}>
        {first.id ? null : <label className="compact-field">Provider <select className="select" value={provider} onChange={(e) => {
          const preset = presets.find((p) => p.name === e.target.value);
          setProvider(e.target.value);
          if (preset) change({ kind: preset.kind, mapping: preset.mapping, name: draft.name || preset.name });
        }}><option value="">Another provider</option>{presets.map((p) => <option key={p.name} value={p.name}>{p.name}</option>)}</select></label>}
        <div className="composer-row">
          <label className="compact-field">Name <input className="input" required maxLength={120} value={draft.name} onChange={(e) => change({ name: e.target.value })} /></label>
          <label className="compact-field">Reports <select className="select" value={draft.kind} onChange={(e) => change({ kind: e.target.value as Draft["kind"] })}><option value="CALL">Calls</option><option value="MESSAGE">Messages</option></select></label>
        </div>
        <fieldset className="choices"><legend>Where the report has each value</legend>
          <p className="muted small">Name of the value, or a path such as <code>/call/from/number</code>.</p>
          <div className="form-grid">{fields.filter((f) => f !== "recordingUrl").map((key) => (
            <label key={key} className="compact-field">{LABELS[key] ?? key} <input className="input" required={["externalId", "from", "to"].includes(key)} value={draft.mapping[key] ?? ""} onChange={(e) => map(key, e.target.value.trim())} /></label>
          ))}</div>
        </fieldset>
        <fieldset className="choices"><legend>Privacy</legend>
          <label className="check-label"><input type="checkbox" checked={keeps} onChange={(e) => map("recordingUrl", e.target.checked ? recording : "")} /> Keep links to recordings</label>
          {keeps ? <>
            <label className="compact-field">Value with the link <input className="input" value={draft.mapping.recordingUrl} onChange={(e) => change({ mapping: { ...draft.mapping, recordingUrl: e.target.value } })} /></label>
            <p className="muted small">In many countries everybody on a call must know that it is recorded, or agree to it. The recording stays with your provider: erase it there too.</p>
          </> : null}
        </fieldset>
        <label className="check-label"><input type="checkbox" checked={draft.createLeads} onChange={(e) => change({ createLeads: e.target.checked })} /> Create a lead when an unknown number contacts us</label>
        <label className="check-label"><input type="checkbox" checked={draft.enabled} onChange={(e) => change({ enabled: e.target.checked })} /> On</label>
        <div className="form-actions"><Button type="button" onClick={onClose}>Cancel</Button><Button type="submit" variant="primary" disabled={busy || !draft.name.trim()}>Save connection</Button></div>
      </form>
    </Modal>
  );
}
