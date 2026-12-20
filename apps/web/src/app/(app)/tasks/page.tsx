"use client";

import { useState } from "react";
import Link from "next/link";
import { crm, displayValue, formatWhen, recordHref, type Filter, type Row } from "@/lib/crm";
import { useAsyncData } from "@/hooks/useAsyncData";
import { useCrm, useFields } from "@/hooks/useCrm";
import { FieldValue, useMemberOptions } from "@/components/fields";
import { RecordDialog } from "@/components/record-dialog";
import { RecordSummary } from "@/components/record-summary";
import { Alert, Button, EmptyState, LoadingBlock, PageHeader } from "@/components/ui";
import { Icon } from "@/components/icons";

const QUEUES: { key: string; label: string; filter: Filter }[] = [
  { key: "overdue", label: "Overdue", filter: { field: "overdue", operator: "eq", value: true } },
  { key: "today", label: "Today", filter: { op: "and", conditions: [{ field: "dueAt", operator: "period", value: "today" }, { field: "overdue", operator: "eq", value: false }] } },
  // Tasks from tomorrow on; the date is filled in when the page loads them.
  { key: "upcoming", label: "Upcoming", filter: { field: "dueAt", operator: "isNotEmpty" } },
  { key: "undated", label: "No due date", filter: { field: "dueAt", operator: "isEmpty" } },
];

export default function TasksPage() {
  const { config, attempt, version, changed } = useCrm();
  const members = useMemberOptions();
  const { data: fields } = useFields("task");
  const [who, setWho] = useState("me");
  const [done, setDone] = useState(false);
  const [creating, setCreating] = useState(false);
  const [preview, setPreview] = useState<Row | null>(null);
  const { data, error, loading, reload } = useAsyncData(async () => {
    const mine: Filter[] = who ? [{ field: "assigneeId", operator: "eq", value: who }] : [];
    const load = (filter: Filter[], sort: string, descending = false) =>
      crm.query("task", { filter: { op: "and", conditions: [...mine, ...filter] }, columns: ["dueAt", "priority", "assigneeId", "status"], sort: [{ field: sort, descending }], limit: 100 });
    if (done) return [{ key: "done", label: "Done", ...(await load([{ field: "status", operator: "in", value: ["DONE"] }], "updatedAt", true)) }];
    const open: Filter = { field: "status", operator: "notIn", value: ["DONE"] };
    const now = new Date();
    const tomorrow = new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1).toISOString();
    return Promise.all(QUEUES.map(async (q) => ({
      key: q.key, label: q.label,
      ...(await load([open, q.key === "upcoming" ? { field: "dueAt", operator: "after", value: tomorrow } : q.filter], q.key === "undated" ? "createdAt" : "dueAt")),
    })));
  }, [who, done, version]);
  const set = async (task: Row, status: string) => {
    if (await attempt(() => crm.update("task", task.id, { status }), status === "DONE" ? "Task completed." : "Task reopened.")) { reload(); changed(); }
  };
  const total = data?.reduce((n, q) => n + q.total, 0) ?? 0;
  const priority = fields?.find((f) => f.key === "priority");
  const assignee = fields?.find((f) => f.key === "assigneeId");
  return (
    <>
      <PageHeader title="Tasks" description="What is due, for you or anyone in the workspace."
        actions={<><Link className="btn btn-secondary btn-sm" href="/objects/tasks">All tasks as a list</Link>
          {config.can.update ? <Button size="sm" variant="primary" onClick={() => setCreating(true)}><Icon name="plus" size={15} /> New task</Button> : null}</>} />
      <div className="list-toolbar card">
        <select className="select narrow" aria-label="Assignee" value={who} onChange={(e) => setWho(e.target.value)}>
          <option value="me">My tasks</option><option value="">Everyone</option>{members.map((m) => <option key={m.value} value={m.value}>{m.label}</option>)}
        </select>
        <label className="check-label"><input type="checkbox" checked={done} onChange={(e) => setDone(e.target.checked)} /> Show completed</label>
      </div>
      {error ? <Alert tone="error">{error}</Alert> : null}
      {!data && loading ? <LoadingBlock /> : null}
      {data && !total ? <EmptyState icon="check" title={done ? "Nothing completed yet" : "No open tasks"} description={done ? undefined : "Everything is done."} /> : null}
      <div className="stack">
        {data?.filter((q) => q.total).map((queue) => (
          <section key={queue.key} className="card" aria-label={queue.label}>
            <div className="card-header"><h2 className={queue.key === "overdue" ? "overdue" : undefined}>{queue.label} <span className="badge">{queue.total}</span></h2></div>
            <ul className="task-list">
              {queue.records.map((task) => (
                <li key={task.id}>
                  <input type="checkbox" checked={done} disabled={!config.can.update} aria-label={`${done ? "Reopen" : "Complete"} ${task.title}`} onChange={() => void set(task, done ? "TODO" : "DONE")} />
                  <Link className="cell-title" href={recordHref("task", task.id)}>{task.title}</Link>
                  <span className="spacer" />
                  {priority && task.priority ? <FieldValue field={priority} value={task.priority} /> : null}
                  <span className="muted small">{assignee && task.assigneeId ? displayValue(assignee, task.assigneeId, queue.labels) : "Nobody"}</span>
                  <span className={`small ${queue.key === "overdue" ? "overdue" : "muted"}`}>{task.dueAt ? formatWhen(task.dueAt) : ""}</span>
                  <button type="button" className="icon-btn" aria-label={`Preview ${task.title}`} onClick={() => setPreview(task)}><Icon name="panel" size={15} /></button>
                </li>
              ))}
            </ul>
            {queue.total > queue.records.length ? <div className="card-body"><Link className="text-link" href="/objects/tasks">{queue.total - queue.records.length} more in the list</Link></div> : null}
          </section>
        ))}
      </div>
      <RecordDialog object="task" open={creating} stay onClose={() => setCreating(false)} />
      {preview ? <RecordSummary object="task" id={preview.id} title={preview.title} onClose={() => setPreview(null)} /> : null}
    </>
  );
}
