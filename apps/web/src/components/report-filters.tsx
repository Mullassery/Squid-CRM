"use client";

import { useState } from "react";
import { crm, type Total } from "@/lib/crm";
import { useAsyncData } from "@/hooks/useAsyncData";
import { BarChart } from "./charts";
import { useMemberOptions } from "./fields";
import { formatMoney } from "@/lib/crm";

export type ReportFilter = { from?: string; to?: string; pipelineId?: string; ownerId?: string };

const start = (months: number) => { const d = new Date(); return new Date(d.getFullYear(), d.getMonth() + months, 1); };
const quarter = (offset: number) => { const d = new Date(); return new Date(d.getFullYear(), (Math.floor(d.getMonth() / 3) + offset) * 3, 1); };
const year = (offset: number) => new Date(new Date().getFullYear() + offset, 0, 1);
const PAST: Record<string, [string, () => [Date?, Date?]]> = {
  month: ["This month", () => [start(0), start(1)]],
  quarter: ["This quarter", () => [quarter(0), quarter(1)]],
  lastQuarter: ["Last quarter", () => [quarter(-1), quarter(0)]],
  year: ["This year", () => [year(0), year(1)]],
  twelve: ["Last 12 months", () => [start(-11), start(1)]],
  all: ["All time", () => []],
};
const FUTURE: Record<string, [string, () => [Date?, Date?]]> = {
  quarter: ["This quarter", () => [quarter(0), quarter(1)]],
  nextQuarter: ["Next quarter", () => [quarter(1), quarter(2)]],
  year: ["This year", () => [year(0), year(1)]],
  twelve: ["Next 12 months", () => [start(0), start(12)]],
  all: ["Every close date", () => []],
};

export function useReportFilters(direction: "past" | "future", initial: string) {
  const ranges = direction === "past" ? PAST : FUTURE;
  const members = useMemberOptions();
  const { data: pipelines } = useAsyncData(() => crm.pipelines(), []);
  const [range, setRange] = useState(initial);
  const [pipelineId, setPipeline] = useState("");
  const [ownerId, setOwner] = useState("");
  const [from, to] = ranges[range][1]();
  const filter: ReportFilter = { from: from?.toISOString(), to: to?.toISOString(), pipelineId: pipelineId || undefined, ownerId: ownerId || undefined };
  const controls = (
    <div className="list-toolbar card">
      <select className="select narrow" aria-label="Period" value={range} onChange={(e) => setRange(e.target.value)}>{Object.entries(ranges).map(([k, [label]]) => <option key={k} value={k}>{label}</option>)}</select>
      <select className="select narrow" aria-label="Pipeline" value={pipelineId} onChange={(e) => setPipeline(e.target.value)}><option value="">All pipelines</option>{pipelines?.map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}</select>
      <select className="select narrow" aria-label="Owner" value={ownerId} onChange={(e) => setOwner(e.target.value)}><option value="">Every owner</option><option value="me">Me</option>{members.map((m) => <option key={m.value} value={m.value}>{m.label}</option>)}</select>
    </div>
  );
  return { filter, controls };
}

export type MonthTotal = Total & { month: string };

/** One chart per currency: their amounts do not share a scale. */
export function MoneyByMonth({ months, name, weighted }: { months: MonthTotal[]; name: string; weighted?: boolean }) {
  return (
    <>
      {[...new Set(months.map((m) => m.currencyCode))].map((currencyCode) => (
        <div key={currencyCode ?? "none"}>
          <h3 className="muted">{currencyCode ?? "No currency"}</h3>
          <BarChart caption={`${name} per month in ${currencyCode}`} name={name} secondName={weighted ? "Weighted" : undefined}
            format={(v) => formatMoney({ amountMicros: v, currencyCode }, true)}
            bars={months.filter((m) => m.currencyCode === currencyCode).map((m) => ({
              label: new Date(`${m.month}-15T00:00:00`).toLocaleDateString(undefined, { month: "short", year: "numeric" }),
              value: m.amountMicros, ...(weighted ? { second: m.weightedMicros } : {}),
            }))} />
        </div>
      ))}
    </>
  );
}
