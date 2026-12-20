"use client";

import { Suspense, useEffect, useState, type DragEvent } from "react";
import Link from "next/link";
import { useSearchParams } from "next/navigation";
import { api, formatApiError } from "@/lib/api";
import {
  crm, formatMoney, formatTotals, formatWhen, missingFields, recordHref, relativeTime,
  type BoardCard, type BoardStage, type Pipeline,
} from "@/lib/crm";
import { useAsyncData } from "@/hooks/useAsyncData";
import { useCrm } from "@/hooks/useCrm";
import { useMemberOptions } from "@/components/fields";
import { RecordDialog } from "@/components/record-dialog";
import { RecordSummary } from "@/components/record-summary";
import { StageDialog } from "@/components/stage-dialog";
import { Alert, Button, EmptyState, IconButton, LoadingBlock, PageHeader } from "@/components/ui";
import { Icon } from "@/components/icons";

interface Move {
  card: BoardCard;
  stage: BoardStage;
  beforeId?: string;
}

function Board({ pipelines, initial }: { pipelines: Pipeline[]; initial: string }) {
  const { config, notify, version } = useCrm();
  const members = useMemberOptions();
  const [pipelineId, setPipelineId] = useState(initial);
  const [owner, setOwner] = useState("");
  const [search, setSearch] = useState("");
  const [wanted, setWanted] = useState("");
  const [limit, setLimit] = useState(50);
  const [dragged, setDragged] = useState<BoardCard | null>(null);
  const [over, setOver] = useState<{ stage: string; before?: string } | null>(null);
  const [blocked, setBlocked] = useState<(Move & { fields: string[] }) | null>(null);
  const [preview, setPreview] = useState<BoardCard | null>(null);
  const [creating, setCreating] = useState<string | null>(null);
  useEffect(() => {
    const timer = setTimeout(() => setWanted(search), 250);
    return () => clearTimeout(timer);
  }, [search]);
  const { data, error, loading, setData, reload } = useAsyncData(
    () => api.get<{ stages: BoardStage[] }>(`/rest/crm/pipelines/${pipelineId}/board`, { ownerId: owner, search: wanted, limit }),
    [pipelineId, owner, wanted, limit, version],
  );

  async function move({ card, stage, beforeId }: Move) {
    const before = data;
    if (!before || beforeId === card.id) return;
    // Shown at once and put back if the server refuses; totals come from the reload.
    setData({
      stages: before.stages.map((s) => {
        const cards = s.cards.filter((c) => c.id !== card.id);
        if (s.id !== stage.id) return { ...s, cards };
        const at = beforeId ? cards.findIndex((c) => c.id === beforeId) : cards.length;
        return { ...s, cards: [...cards.slice(0, at), card, ...cards.slice(at)] };
      }),
    });
    try {
      const result = await crm.move(card.id, { stageId: stage.id, beforeId });
      if (result.stageChanged) notify(`${card.title} moved to ${stage.name}.`);
      reload();
    } catch (cause) {
      setData(before);
      const missing = missingFields(cause);
      if (missing) setBlocked({ card, stage, beforeId, fields: missing.map((m) => m.key) });
      else notify(formatApiError(cause), "error");
    }
  }
  const drop = (event: DragEvent, stage: BoardStage, beforeId?: string) => {
    event.preventDefault();
    event.stopPropagation();
    // From the event, not from state: a quick drop can come before the next render.
    const id = event.dataTransfer.getData("text/plain");
    const card = data?.stages.flatMap((s) => s.cards).find((c) => c.id === id);
    if (card) void move({ card, stage, beforeId });
    setDragged(null);
    setOver(null);
  };
  const open = data?.stages.filter((s) => s.kind === "OPEN") ?? [];
  const sum = (key: "amountMicros" | "weightedMicros") => {
    const totals = new Map<string, number>();
    for (const t of open.flatMap((s) => s.totals)) totals.set(t.currencyCode ?? "", (totals.get(t.currencyCode ?? "") ?? 0) + t[key]);
    return [...totals].map(([currencyCode, value]) => ({ currencyCode, amountMicros: value, weightedMicros: value }));
  };

  return (
    <>
      <PageHeader title="Pipelines" description={data ? `Open ${formatTotals(sum("amountMicros"))} · weighted ${formatTotals(sum("weightedMicros"))}` : "Deals by stage"}
        actions={
          <>
            {config.can.configure ? <Link className="btn btn-secondary btn-sm" href="/settings/pipelines"><Icon name="settings" size={15} /> Stages</Link> : null}
            {config.can.update ? <Button size="sm" variant="primary" onClick={() => setCreating("")}><Icon name="plus" size={15} /> New opportunity</Button> : null}
          </>
        } />
      <div className="list-toolbar card">
        <select className="select narrow" aria-label="Pipeline" value={pipelineId} onChange={(e) => { setPipelineId(e.target.value); window.history.replaceState(null, "", `/pipelines?pipeline=${e.target.value}`); }}>
          {pipelines.map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}
        </select>
        <select className="select narrow" aria-label="Owner" value={owner} onChange={(e) => setOwner(e.target.value)}>
          <option value="">Every owner</option><option value="me">My deals</option>
          {members.map((m) => <option key={m.value} value={m.value}>{m.label}</option>)}
        </select>
        <div className="searchbox small"><input type="search" aria-label="Search deals" placeholder="Search deals or companies" value={search} onChange={(e) => setSearch(e.target.value)} /></div>
      </div>
      {error ? <Alert tone="error">{error}</Alert> : null}
      {!data && loading ? <LoadingBlock label="Loading board…" /> : null}
      <div className="board" aria-busy={loading}>
        {data?.stages.map((stage) => (
          <section key={stage.id} aria-label={stage.name} className={`board-column ${stage.kind.toLowerCase()}${over?.stage === stage.id ? " over" : ""}`}
            onDragOver={(e) => { e.preventDefault(); setOver({ stage: stage.id }); }} onDrop={(e) => drop(e, stage)}>
            <header>
              <div className="split-header"><h2>{stage.name}</h2><span className="badge">{stage.count}</span><span className="muted small">{stage.probability}%</span></div>
              <div className="small muted">{formatTotals(stage.totals)}{stage.kind === "OPEN" && stage.totals.length ? ` · weighted ${formatTotals(stage.totals, "weightedMicros")}` : ""}</div>
            </header>
            <ol>
              {stage.cards.map((card) => (
                <li key={card.id} draggable={config.can.update} data-deal={card.id}
                  className={`deal${dragged?.id === card.id ? " dragging" : ""}${over?.before === card.id ? " before" : ""}`}
                  onDragStart={(e) => { e.dataTransfer.effectAllowed = "move"; e.dataTransfer.setData("text/plain", card.id); setDragged(card); }}
                  onDragEnd={() => { setDragged(null); setOver(null); }}
                  onDragOver={(e) => { e.preventDefault(); e.stopPropagation(); setOver({ stage: stage.id, before: card.id }); }}
                  onDrop={(e) => drop(e, stage, card.id)}>
                  <div className="deal-head"><Link className="cell-title" href={recordHref("opportunity", card.id)} draggable={false}>{card.title}</Link>
                    <IconButton icon="panel" label={`Preview ${card.title}`} onClick={() => setPreview(card)} /></div>
                  {card.companyName ? <div className="muted small">{card.companyName}</div> : null}
                  <div className="deal-figures"><strong>{formatMoney(card.amount)}</strong>
                    {card.closeDate ? <span className={`small ${stage.kind === "OPEN" && new Date(card.closeDate).getTime() < Date.now() - 86_400_000 ? "overdue" : "muted"}`}>{formatWhen(card.closeDate, false)}</span> : null}</div>
                  <div className="deal-foot muted small"><span>{card.ownerName?.split("@")[0] ?? "No owner"}</span><span title="Time in this stage">{relativeTime(card.stageEnteredAt)}</span></div>
                  {card.overdueTasks ? <div className="small overdue">{card.overdueTasks} overdue task{card.overdueTasks === 1 ? "" : "s"}</div> : null}
                  {config.can.update ? (
                    // Dragging needs a mouse; this does not.
                    <select className="select move-select" aria-label={`Move ${card.title} to`} value={stage.id} onChange={(e) => { const next = data.stages.find((s) => s.id === e.target.value); if (next) void move({ card, stage: next }); }}>
                      {data.stages.map((s) => <option key={s.id} value={s.id}>{s.name}</option>)}
                    </select>
                  ) : null}
                </li>
              ))}
              {!stage.cards.length ? <li className="board-empty muted small">No deals</li> : null}
            </ol>
            {stage.count > stage.cards.length ? <Button size="sm" variant="ghost" onClick={() => setLimit(Math.min(500, limit + 100))}>Show more of {stage.count}</Button> : null}
            {config.can.update && stage.kind === "OPEN" ? <Button size="sm" variant="ghost" onClick={() => setCreating(stage.id)}><Icon name="plus" size={14} /> Add deal</Button> : null}
          </section>
        ))}
      </div>
      {blocked ? <StageDialog deal={blocked.card} stage={blocked.stage} beforeId={blocked.beforeId} fields={blocked.fields} onClose={() => setBlocked(null)} onDone={() => { notify(`${blocked.card.title} moved to ${blocked.stage.name}.`); setBlocked(null); reload(); }} /> : null}
      {preview ? <RecordSummary object="opportunity" id={preview.id} title={preview.title} onClose={() => setPreview(null)} /> : null}
      {creating !== null ? <RecordDialog object="opportunity" open stay stageId={creating || open[0]?.id} onClose={() => setCreating(null)} /> : null}
    </>
  );
}

function Pipelines() {
  const wanted = useSearchParams().get("pipeline");
  const { data, error } = useAsyncData(() => crm.pipelines(), []);
  if (error) return <EmptyState icon="alert" title="Pipelines could not be loaded" description={error} />;
  if (!data) return <LoadingBlock />;
  const initial = data.find((p) => p.id === wanted) ?? data[0];
  return initial ? <Board pipelines={data} initial={initial.id} /> : <EmptyState title="No pipeline yet" />;
}

export default function PipelinesPage() {
  return <Suspense fallback={<LoadingBlock />}><Pipelines /></Suspense>;
}
