"use client";

import Link from "next/link";
import { useEffect } from "react";
import { crm, formatWhen, recordHref, type TimelineItem } from "@/lib/crm";
import { useAsyncData } from "@/hooks/useAsyncData";
import { useCrm } from "@/hooks/useCrm";
import { useMenu } from "./app-shell";
import { Icon } from "./icons";

const DAY = 86_400_000;

/** What needs attention now: my overdue and due tasks, and meetings today. */
export function Notifications() {
  const { config, version } = useCrm();
  const { open, setOpen, box } = useMenu();
  const { data, error, reload } = useAsyncData(async () => {
    if (!config.can.read || !config.memberId) return null;
    const [tasks, meetings] = await Promise.all([
      crm.query("task", {
        filter: { op: "and", conditions: [
          { field: "assigneeId", operator: "eq", value: "me" }, { field: "status", operator: "notIn", value: ["DONE"] },
          { op: "or", conditions: [{ field: "overdue", operator: "eq", value: true }, { field: "dueAt", operator: "period", value: "today" }] },
        ] },
        sort: [{ field: "dueAt" }], columns: ["dueAt"], limit: 20,
      }),
      crm.timeline("/rest/crm/activities", { kinds: "MEETING", from: new Date().toISOString(), to: new Date(Date.now() + DAY).toISOString(), ascending: true, limit: 10 }),
    ]);
    return { tasks: tasks.records, total: tasks.total, meetings: meetings.items };
  }, [config.memberId, config.can.read, version]);
  // Deadlines pass while the page is open.
  useEffect(() => {
    const timer = setInterval(reload, 300_000);
    return () => clearInterval(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const count = (data?.total ?? 0) + (data?.meetings.length ?? 0);
  const about = (meeting: TimelineItem) => meeting.targets[0];
  return (
    <div className="menu" ref={box}>
      <button type="button" className="icon-btn bell" aria-haspopup="true" aria-expanded={open} aria-label={`Notifications: ${count}`} onClick={() => { setOpen(!open); if (!open) reload(); }}>
        <Icon name="bell" size={18} />{count ? <span className="count">{count > 99 ? "99+" : count}</span> : null}
      </button>
      {open ? (
        <div className="menu-list wide" role="region" aria-label="Notifications">
          {error ? <div className="menu-note">{error}</div> : null}
          {data?.tasks.map((task) => {
            const due = String(task.dueAt);
            const late = new Date(due) < new Date();
            return <Link key={task.id} href={recordHref("task", task.id)} onClick={() => setOpen(false)}><Icon name="check" size={15} /><span>{task.title}<span className={`small block ${late ? "overdue" : "muted"}`}>{late ? "Overdue since" : "Due"} {formatWhen(due)}</span></span></Link>;
          })}
          {data?.meetings.map((m) => <Link key={m.id} href={about(m) ? recordHref(about(m).object, about(m).id) : "/calendar"} onClick={() => setOpen(false)}><Icon name="calendar" size={15} /><span>{m.title ?? "Meeting"}<span className="small block muted">{formatWhen(m.occurredAt)}</span></span></Link>)}
          {!count && !error ? <div className="menu-note">Nothing due today.</div> : null}
          <Link href="/tasks" onClick={() => setOpen(false)}>All my tasks</Link>
        </div>
      ) : null}
    </div>
  );
}
