"use client";

import { crm, formatDuration, formatTotals, type Total } from "@/lib/crm";
import { humanize } from "@/lib/format";
import { useAsyncData } from "@/hooks/useAsyncData";
import { useCrm } from "@/hooks/useCrm";
import { BarChart } from "@/components/charts";
import { MoneyByMonth, useReportFilters, type MonthTotal, type ReportFilter } from "@/components/report-filters";
import { Alert, EmptyState, LoadingBlock, PageHeader } from "@/components/ui";

function Report<T>({ name, title, note, filter, children }: { name: string; title: string; note: string; filter: ReportFilter; children: (data: T) => React.ReactNode }) {
  const { data, error } = useAsyncData(() => crm.report<T>(name, filter), [name, JSON.stringify(filter)]);
  return (
    <section className="card" aria-label={title}>
      <div className="card-header"><div><h2>{title}</h2><p className="muted small">{note}</p></div></div>
      <div className="card-body">{error ? <Alert tone="error">{error}</Alert> : data ? children(data) : <LoadingBlock />}</div>
    </section>
  );
}

const percent = (part: number, whole: number) => (whole ? `${Math.round((part / whole) * 100)}%` : "—");
const count = (n: number) => n.toLocaleString();

export default function ReportsPage() {
  const { config } = useCrm();
  const { filter, controls } = useReportFilters("past", "year");
  return (
    <>
      <PageHeader title="Reports" description="Counted live from the records in this workspace. Amounts in different currencies are never added together." />
      {controls}
      <div className="report-grid">
        <Report<{ created: number; won: number; lost: number; stages: { id: string; name: string; reached: number }[] }> name="funnel" title="Funnel" note="Deals created in the period and the stages they reached. Without a pipeline chosen, the default one." filter={filter}>
          {(d) => d.created ? <><BarChart caption="Deals that reached each stage" name="Deals" format={count} bars={d.stages.map((s) => ({ label: s.name, value: s.reached }))} />
            <p className="muted small">{d.created} created · {d.won} won ({percent(d.won, d.created)}) · {d.lost} lost · win rate of closed deals {percent(d.won, d.won + d.lost)}</p></> : <EmptyState icon="target" title="No deals in this period" />}
        </Report>
        <Report<{ months: MonthTotal[]; withoutAmount: number; withoutDate: number }> name="revenue" title="Won revenue" note="By the month a deal was won." filter={filter}>
          {(d) => <>{d.months.length ? <MoneyByMonth months={d.months} name="Won" /> : <EmptyState icon="chart" title="Nothing won in this period" />}
            {d.withoutAmount || d.withoutDate ? <p className="muted small">Not included: {[d.withoutAmount ? `${d.withoutAmount} won without an amount` : "", d.withoutDate ? `${d.withoutDate} won before dates were recorded` : ""].filter(Boolean).join(", ")}.</p> : null}</>}
        </Report>
        <Report<{ stages: { id: string; name: string; averageSeconds: number | null; moves: number }[] }> name="stages" title="Time in stage" note="Average time before a deal left each stage." filter={filter}>
          {(d) => d.stages.some((s) => s.moves) ? <BarChart caption="Average time in each stage" name="Average" format={formatDuration} bars={d.stages.map((s) => ({ label: s.name, value: s.averageSeconds ?? 0 }))} /> : <EmptyState icon="jobs" title="No deal has changed stage yet" />}
        </Report>
        {config.leads ? (
          <Report<{ statuses: { status: string; count: number }[]; sources: { source: string | null; count: number; converted: number; won: number }[] }> name="leads" title="Leads by source" note="Leads created in the period, how many converted and led to a won deal." filter={filter}>
            {(d) => d.sources.length ? <BarChart caption="Leads by source" name="Leads" secondName="Converted" format={count} bars={d.sources.map((s) => ({ label: s.source ?? "Unknown", value: s.count, second: s.converted }))} /> : <EmptyState icon="spark" title="No leads in this period" />}
          </Report>
        ) : null}
        <Report<{ owners: { ownerId: string | null; name: string | null; open: number; won: number; lost: number; wonTotals: Total[] }[] }> name="owners" title="Results by owner" note="Deals closed in the period, and those open now." filter={filter}>
          {(d) => d.owners.length ? <div className="table-wrap"><table className="table"><thead><tr><th>Owner</th><th>Won</th><th>Lost</th><th>Win rate</th><th>Won amount</th><th>Open</th></tr></thead>
            <tbody>{d.owners.map((o) => <tr key={o.ownerId ?? "none"}><td>{o.name ?? "No owner"}</td><td className="numeric">{o.won}</td><td className="numeric">{o.lost}</td><td className="numeric">{percent(o.won, o.won + o.lost)}</td><td className="numeric">{formatTotals(o.wonTotals)}</td><td className="numeric">{o.open}</td></tr>)}</tbody></table></div> : <EmptyState icon="users" title="No deals yet" />}
        </Report>
        <Report<{ members: { name: string; kind: string; count: number }[] }> name="activities" title="Activity by member" note="Calls, meetings, emails, events and completed tasks." filter={filter}>
          {(d) => {
            const kinds = [...new Set(d.members.map((m) => m.kind))];
            const names = [...new Set(d.members.map((m) => m.name))];
            return names.length ? <div className="table-wrap"><table className="table"><thead><tr><th>Member</th>{kinds.map((k) => <th key={k}>{humanize(k.toLowerCase())}</th>)}</tr></thead>
              <tbody>{names.map((n) => <tr key={n}><td>{n}</td>{kinds.map((k) => <td key={k} className="numeric">{d.members.find((m) => m.name === n && m.kind === k)?.count ?? 0}</td>)}</tr>)}</tbody></table></div> : <EmptyState icon="pulse" title="Nothing logged in this period" />;
          }}
        </Report>
      </div>
    </>
  );
}
