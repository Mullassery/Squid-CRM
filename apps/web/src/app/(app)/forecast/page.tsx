"use client";

import Link from "next/link";
import { crm, formatTotals, listHref, type Total } from "@/lib/crm";
import { useAsyncData } from "@/hooks/useAsyncData";
import { MoneyByMonth, useReportFilters, type MonthTotal } from "@/components/report-filters";
import { Alert, EmptyState, LoadingBlock, PageHeader } from "@/components/ui";

interface Forecast { months: MonthTotal[]; withoutDate: Total[]; overdue: number; withoutAmount: number }
interface Owners { owners: { ownerId: string | null; name: string | null; open: number; openTotals: Total[] }[] }

export default function ForecastPage() {
  const { filter, controls } = useReportFilters("future", "twelve");
  const { data, error } = useAsyncData(() => Promise.all([crm.report<Forecast>("forecast", filter), crm.report<Owners>("owners", { pipelineId: filter.pipelineId, ownerId: filter.ownerId })]), [JSON.stringify(filter)]);
  const [forecast, owners] = data ?? [];
  const open = { field: "stageKind", operator: "in", value: ["OPEN"] };
  const totals = new Map<string, Total>();
  for (const m of forecast?.months ?? []) {
    const t = totals.get(m.currencyCode ?? "") ?? { currencyCode: m.currencyCode, amountMicros: 0, weightedMicros: 0 };
    totals.set(m.currencyCode ?? "", { ...t, amountMicros: t.amountMicros + m.amountMicros, weightedMicros: t.weightedMicros + m.weightedMicros });
  }
  return (
    <>
      <PageHeader title="Forecast" description="Open deals by expected close month. Weighted amounts are multiplied by the probability of the stage." />
      {controls}
      {error ? <Alert tone="error">{error}</Alert> : !forecast || !owners ? <LoadingBlock /> : (
        <div className="stack">
          <dl className="highlights">
            <div><dt>Expected in this period</dt><dd>{formatTotals([...totals.values()])}</dd></div>
            <div><dt>Weighted</dt><dd>{formatTotals([...totals.values()], "weightedMicros")}</dd></div>
            <div><dt>Without a close date</dt><dd>{formatTotals(forecast.withoutDate)}</dd></div>
            <div><dt>Past their close date</dt><dd><Link className="text-link" href={listHref("opportunity", { op: "and", conditions: [open, { field: "closeDate", operator: "before", value: new Date().toISOString() }] })}>{forecast.overdue}</Link></dd></div>
            <div><dt>Without an amount</dt><dd><Link className="text-link" href={listHref("opportunity", { op: "and", conditions: [open, { field: "amount", operator: "isEmpty" }] })}>{forecast.withoutAmount}</Link></dd></div>
          </dl>
          <section className="card card-body">{forecast.months.length ? <MoneyByMonth months={forecast.months} name="Total" weighted /> : <EmptyState icon="forecast" title="Nothing expected in this period" description="Open deals with an amount and a close date appear here." />}</section>
          <section className="card">
            <div className="card-header"><h2>Open deals by owner</h2></div>
            <div className="table-wrap"><table className="table"><thead><tr><th>Owner</th><th>Open deals</th><th>Total</th><th>Weighted</th></tr></thead>
              <tbody>{owners.owners.filter((o) => o.open).map((o) => <tr key={o.ownerId ?? "none"}><td>{o.name ?? "No owner"}</td><td className="numeric">{o.open}</td><td className="numeric">{formatTotals(o.openTotals)}</td><td className="numeric">{formatTotals(o.openTotals, "weightedMicros")}</td></tr>)}</tbody></table></div>
          </section>
        </div>
      )}
    </>
  );
}
