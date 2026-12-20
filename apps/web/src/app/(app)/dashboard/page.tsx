"use client";

import { useEffect, useState } from "react";
import Link from "next/link";
import { crm, formatMoney, formatTotals, formatWhen, recordHref, type Money, type TimelineItem, type Total } from "@/lib/crm";
import { useAsyncData } from "@/hooks/useAsyncData";
import { useCrm } from "@/hooks/useCrm";
import { BarChart } from "@/components/charts";
import { TimelineEntry } from "@/components/timeline";
import { Alert, Badge, Button, EmptyState, IconButton, LoadingBlock, PageHeader } from "@/components/ui";

interface Dashboard {
  openDeals: number; openTotals: Total[]; wonThisMonth: number; wonTotals: Total[]; lostThisMonth: number; overdueCloseDates: number;
  closingThisMonth: { id: string; title: string; amount: Money | null; closeDate: string; stage: string }[];
  openTasks: number; overdueTasks: number; dueToday: number;
  nextTasks: { id: string; title: string; dueAt: string; priority: string | null }[];
  people: number; companies: number; newPeople: number;
  stages: { id: string; name: string; kind: string; count: number }[];
  leads: null | { new: number; open: number; converted: number; statuses: Record<string, number> };
  upcomingMeetings: TimelineItem[]; recentActivity: TimelineItem[];
}

const WIDGETS: Record<string, { title: string; wide?: boolean; leads?: boolean; render: (d: Dashboard) => React.ReactNode }> = {
  pipeline: { title: "Open pipeline", render: (d) => <Figure value={formatTotals(d.openTotals)} href="/pipelines">{d.openDeals} open deals · weighted {formatTotals(d.openTotals, "weightedMicros")}</Figure> },
  won: { title: "Won this month", render: (d) => <Figure value={formatTotals(d.wonTotals)} href="/reports">{d.wonThisMonth} won · {d.lostThisMonth} lost</Figure> },
  tasks: { title: "Tasks", render: (d) => <Figure value={String(d.openTasks)} href="/tasks" alert={d.overdueTasks > 0}>{d.overdueTasks} overdue · {d.dueToday} due today</Figure> },
  leads: { title: "Leads", leads: true, render: (d) => <Figure value={String(d.leads?.open ?? 0)} href="/objects/leads">{d.leads?.new ?? 0} new and {d.leads?.converted ?? 0} converted this month</Figure> },
  contacts: { title: "Contacts", render: (d) => <Figure value={d.people.toLocaleString()} href="/objects/people">{d.newPeople} new this month · {d.companies.toLocaleString()} companies</Figure> },
  stages: { title: "Deals by stage", wide: true, render: (d) => d.stages.some((s) => s.count) ? <BarChart caption="Deals by stage in the default pipeline" name="Deals" format={(n) => n.toLocaleString()} bars={d.stages.map((s) => ({ label: s.name, value: s.count }))} /> : <EmptyState icon="board" title="No deals yet" action={<Link className="btn btn-primary btn-sm" href="/objects/opportunities?new=1">New opportunity</Link>} /> },
  closing: { title: "Closing this month", wide: true, render: (d) => <List empty="No open deal is expected to close this month." items={d.closingThisMonth.map((x) => ({ id: x.id, href: recordHref("opportunity", x.id), title: x.title, detail: x.stage, end: `${formatMoney(x.amount)} · ${formatWhen(x.closeDate, false)}` }))} /> },
  next: { title: "Next tasks", wide: true, render: (d) => <List empty="No task has a due date." items={d.nextTasks.map((t) => ({ id: t.id, href: recordHref("task", t.id), title: t.title, detail: t.priority ? t.priority.toLowerCase() : "", end: formatWhen(t.dueAt), late: new Date(t.dueAt) < new Date() }))} /> },
  meetings: { title: "Upcoming meetings", wide: true, render: (d) => <List empty="No meetings planned." items={d.upcomingMeetings.map((m) => ({ id: m.id, href: m.targets[0] ? recordHref(m.targets[0].object, m.targets[0].id) : "/calendar", title: m.title ?? "Meeting", detail: m.targets.map((t) => t.title).filter(Boolean).join(", "), end: formatWhen(m.occurredAt) }))} /> },
  activity: { title: "Recent activity", wide: true, render: (d) => d.recentActivity.length ? <ol className="timeline">{d.recentActivity.slice(0, 8).map((i) => <TimelineEntry key={i.id + i.kind} item={i} />)}</ol> : <EmptyState icon="pulse" title="Nothing yet" description="Create a record or import a CSV file to begin." /> },
};
const DEFAULT = ["pipeline", "won", "tasks", "leads", "contacts", "stages", "next", "closing", "meetings", "activity"];

interface Layout { widgets: string[]; mine: boolean }

export default function DashboardPage() {
  const { config, attempt, version } = useCrm();
  const stored = useAsyncData(() => crm.preference<Layout>("dashboard"), []);
  const [layout, setLayout] = useState<Layout | null>(null);
  const [editing, setEditing] = useState(false);
  const [dragged, setDragged] = useState<string | null>(null);
  useEffect(() => {
    if (!stored.loading) setLayout((l) => l ?? (Array.isArray(stored.data?.widgets) ? stored.data : { widgets: DEFAULT, mine: false }));
  }, [stored.loading, stored.data]);
  const mine = layout?.mine ?? false;
  const { data, error } = useAsyncData(async () => (layout ? crm.dashboard<Dashboard>(mine) : null), [Boolean(layout), mine, version]);
  if (error) return <Alert tone="error">{error}</Alert>;
  if (!layout || !data) return <LoadingBlock label="Loading dashboard…" />;

  const available = Object.keys(WIDGETS).filter((k) => config.leads || !WIDGETS[k].leads);
  const widgets = layout.widgets.filter((k) => available.includes(k));
  const save = (next: Layout) => { setLayout(next); void attempt(() => crm.setPreference("dashboard", next)); };
  const place = (key: string, before: number) => {
    const rest = widgets.filter((w) => w !== key);
    const from = widgets.indexOf(key);
    const at = from >= 0 && from < before ? before - 1 : before;
    save({ ...layout, widgets: [...rest.slice(0, at), key, ...rest.slice(at)] });
  };
  return (
    <>
      <PageHeader title="Home" description={mine ? "Your deals, tasks and leads." : "The whole workspace."}
        actions={<>
          <div className="tabs" role="group" aria-label="Whose figures">
            {[false, true].map((m) => <button key={String(m)} type="button" aria-pressed={mine === m} className={`tab${mine === m ? " active" : ""}`} onClick={() => save({ ...layout, mine: m })}>{m ? "Mine" : "Everyone"}</button>)}
          </div>
          <Button size="sm" aria-pressed={editing} onClick={() => setEditing(!editing)}>{editing ? "Done" : "Customise"}</Button>
        </>} />
      {editing ? (
        <div className="card list-panel"><p className="small">Drag widgets, or use the arrows. The layout is saved for you as you go.</p>
          <div className="chip-row">{available.filter((k) => !widgets.includes(k)).map((k) => <button key={k} type="button" className="chip" onClick={() => place(k, widgets.length)}>+ {WIDGETS[k].title}</button>)}
            <Button size="sm" variant="ghost" onClick={() => save({ ...layout, widgets: DEFAULT })}>Restore the standard layout</Button></div></div>
      ) : null}
      <div className="widgets">
        {widgets.map((key, i) => (
          <section key={key} data-widget={key} aria-label={WIDGETS[key].title} draggable={editing} className={`card widget${WIDGETS[key].wide ? " wide" : ""}${editing ? " editing" : ""}${dragged === key ? " dragging" : ""}`}
            onDragStart={(e) => { e.dataTransfer.setData("text/plain", key); setDragged(key); }} onDragEnd={() => setDragged(null)} onDragOver={(e) => editing && e.preventDefault()}
            onDrop={(e) => {
              e.preventDefault();
              const from = e.dataTransfer.getData("text/plain");
              if (from !== key && available.includes(from)) place(from, i);
              setDragged(null);
            }}>
            <div className="widget-head"><h2>{WIDGETS[key].title}</h2>
              {editing ? <span className="inline-actions">
                <IconButton icon="chevron-left" label={`Move ${WIDGETS[key].title} earlier`} disabled={!i} onClick={() => place(key, i - 1)} />
                <IconButton icon="chevron-right" label={`Move ${WIDGETS[key].title} later`} disabled={i === widgets.length - 1} onClick={() => place(key, i + 2)} />
                <IconButton icon="close" label={`Remove ${WIDGETS[key].title}`} onClick={() => save({ ...layout, widgets: widgets.filter((w) => w !== key) })} />
              </span> : null}</div>
            {WIDGETS[key].render(data)}
          </section>
        ))}
      </div>
      {!widgets.length ? <EmptyState icon="dashboard" title="No widgets" action={<Button onClick={() => save({ ...layout, widgets: DEFAULT })}>Restore the standard layout</Button>} /> : null}
    </>
  );
}

function Figure({ value, href, alert, children }: { value: string; href: string; alert?: boolean; children: React.ReactNode }) {
  return <Link href={href} className="figure" draggable={false}><span className="stat-value">{value}</span><span className={alert ? "overdue small" : "muted small"}>{children}</span></Link>;
}

function List({ items, empty }: { items: { id: string; href: string; title: string; detail?: string; end: string; late?: boolean }[]; empty: string }) {
  if (!items.length) return <p className="muted small widget-empty">{empty}</p>;
  return <ul className="task-list compact">{items.map((i) => <li key={i.id}><Link className="cell-title" href={i.href} draggable={false}>{i.title}</Link>{i.detail ? <Badge>{i.detail}</Badge> : null}<span className="spacer" /><span className={`small ${i.late ? "overdue" : "muted"}`}>{i.end}</span></li>)}</ul>;
}
